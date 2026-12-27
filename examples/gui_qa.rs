//! 真实窗口自动验收：启动 eframe 窗口、按帧注入键盘/指针事件、截图到 `target/qa/`。
//!
//! 与早期版本不同，脚本**不再硬编码坐标**：
//! - 点击位置从上一帧的布局矩形推导（视口图片矩形、页签按钮、场景卡片），
//!   由 `SmallptApp::qa_layout` / `qa_sphere_screen_position` 提供。面板宽度、字号或
//!   窗口尺寸变化后不需要同步维护坐标；
//! - 在关键状态节点后使用 `SmallptApp::qa_snapshot` **断言状态**（选中了哪颗球、
//!   相机是否回到拖动前、弹窗开没开……），断言失败即 panic；其余步骤靠 20 张 PNG
//!   截图人工核对（不代表每个注入事件后都有状态断言）。
//!
//! 运行：`cargo run --release --example gui_qa`。断言失败、截图保存失败或等待回调超时
//! 都会返回非零退出码。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use smallpt_gpu_rs::app::{QaScreenshotTracker, SmallptApp};
use smallpt_gpu_rs::camera::Camera;
use smallpt_gpu_rs::scene::TracingMode;

/// 第几帧请求截图 → 文件名。
const SCREENSHOTS: &[(u32, &str)] = &[
    (90, "01_main.png"),
    (118, "02_help.png"),
    (150, "03_focus.png"),
    (182, "04_paused.png"),
    (207, "05_selected.png"),
    (228, "06_look.png"),
    (242, "06a_cancel.png"),
    (266, "06b_pan.png"),
    (290, "06c_dolly.png"),
    (320, "06d_wheel_dolly.png"),
    (356, "07_simple_scene.png"),
    (378, "08_cpu_reference.png"),
    (406, "09_log_window.png"),
    (432, "10_context_menu.png"),
    (510, "11_wheel_outside.png"),
    (638, "12_wheel_recovered.png"),
    (760, "13_smallpaint.png"),
    (797, "14_orbit.png"),
    (870, "15_smallpaint_compat.png"),
    (990, "16_camera_panel.png"),
];

const CLOSE_AT_FRAME: u32 = 1020;
/// 关闭帧到了之后，最多等待多久让全部截图回调返回。
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);

struct QaApp {
    inner: SmallptApp,
    frame: u32,
    out_dir: PathBuf,
    /// 点选的镜面球下标（从场景里找，不硬编码）。
    mirror_index: Option<usize>,
    /// 各导航步骤开始前的相机，用来断言「改了什么、没改什么」。
    look_start: Option<Camera>,
    /// 中键环顾结束后的相机；右键取消另一次拖动后必须回到这里。
    look_end: Option<Camera>,
    pan_start: Option<Camera>,
    dolly_start: Option<Camera>,
    wheel_start: Option<Camera>,
    /// 末尾 Alt+中键显式环绕：按下的相机、拖动中的支点。
    orbit_start: Option<Camera>,
    orbit_pivot: Option<smallpt_gpu_rs::math::Vec3>,
    /// 回到康奈尔盒后、缩远之前的相机；缩出再滚回来应恢复到这里。
    wheel_roundtrip_start: Option<Camera>,
    /// 末尾 Undo/Redo 步骤记录的相机快照。
    undo_before: Option<Camera>,
    undo_changed: Option<Camera>,
    /// 截图请求、回调完成与失败记录；主线程在窗口关闭后统一校验。
    screenshots: Arc<Mutex<QaScreenshotTracker>>,
    close_wait_started: Option<Instant>,
    screenshot_timeout_reported: bool,
}

fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// 在帧 `at` 按下、`at + 1` 松开。
fn tap(events: &mut Vec<egui::Event>, frame: u32, at: u32, key: egui::Key) {
    if frame == at {
        events.push(key_event(key, true));
    } else if frame == at + 1 {
        events.push(key_event(key, false));
    }
}

fn tap_with_modifiers(
    events: &mut Vec<egui::Event>,
    frame: u32,
    at: u32,
    key: Key,
    modifiers: Modifiers,
) {
    if frame == at || frame == at + 1 {
        events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: frame == at,
            repeat: false,
            modifiers,
        });
    }
}

fn pointer_button(pos: Pos2, button: PointerButton, pressed: bool) -> egui::Event {
    pointer_button_with_modifiers(pos, button, pressed, Modifiers::NONE)
}

fn pointer_button_with_modifiers(
    pos: Pos2,
    button: PointerButton,
    pressed: bool,
    modifiers: Modifiers,
) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}

fn wheel_event(delta_y: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, delta_y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }
}

/// 左键在 `pos` 点一下：`at` 移动过去，`at + 1` 按下，`at + 2` 松开。
fn click_at(events: &mut Vec<egui::Event>, frame: u32, at: u32, pos: Pos2) {
    match frame {
        f if f == at => events.push(Event::PointerMoved(pos)),
        f if f == at + 1 => events.push(pointer_button(pos, PointerButton::Primary, true)),
        f if f == at + 2 => events.push(pointer_button(pos, PointerButton::Primary, false)),
        _ => {}
    }
}

/// 从 `start` 用中键拖到 `end`：`at` 移动、`at + 1` 按下、中间线性插值、`at + steps + 2` 松开。
fn drag_with_middle(
    events: &mut Vec<egui::Event>,
    frame: u32,
    at: u32,
    start: Pos2,
    end: Pos2,
    steps: u32,
    modifiers: Modifiers,
) {
    if frame == at {
        if modifiers != Modifiers::NONE {
            events.push(Event::ModifiersChanged(modifiers));
        }
        events.push(Event::PointerMoved(start));
    } else if frame == at + 1 {
        events.push(pointer_button_with_modifiers(
            start,
            PointerButton::Middle,
            true,
            modifiers,
        ));
    } else if (at + 2..=at + 1 + steps).contains(&frame) {
        let t = (frame - at - 1) as f32 / steps as f32;
        events.push(Event::PointerMoved(start.lerp(end, t)));
    } else if frame == at + steps + 2 {
        events.push(pointer_button_with_modifiers(
            end,
            PointerButton::Middle,
            false,
            modifiers,
        ));
        if modifiers != Modifiers::NONE {
            events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
    }
}

fn check(condition: bool, frame: u32, what: &str) {
    if condition {
        eprintln!("[qa] ✓ 第 {frame} 帧：{what}");
    } else {
        panic!("[qa] 第 {frame} 帧断言失败：{what}");
    }
}

/// 两个方向向量是否一致（平移不应改变朝向；这里允许 1e-5 的浮点容差）。
fn same_direction(a: smallpt_gpu_rs::math::Vec3, b: smallpt_gpu_rs::math::Vec3) -> bool {
    (a - b).length() < 1.0e-5
}

fn same_pose(a: &Camera, b: &Camera) -> bool {
    same_direction(a.axes().forward, b.axes().forward)
        && (a.vertical_fov_degrees() - b.vertical_fov_degrees()).abs() < 1.0e-4
}

impl eframe::App for QaApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.frame += 1;
        let frame = self.frame;
        let events = &mut raw_input.events;

        // ---------- 断言上一步的结果 ----------
        let snapshot = self.inner.qa_snapshot();
        match frame {
            102 => {
                check(snapshot.help_open, frame, "按 H 应打开快捷键帮助");
                check(
                    (snapshot.vertical_fov_degrees - 42.879_78).abs() < 0.01,
                    frame,
                    "默认 45° 旧式平面缩放应显示为实际垂直视场 42.88°",
                );
            }
            126 => check(!snapshot.help_open, frame, "Esc 应关闭帮助"),
            133 => check(snapshot.focus_mode, frame, "Ctrl+B 应进入专注模式"),
            158 => check(!snapshot.focus_mode, frame, "再按 Ctrl+B 应退出专注模式"),
            165 => check(!snapshot.running, frame, "Space 应暂停渲染"),
            196 => check(
                snapshot.selected_sphere == self.mirror_index && self.mirror_index.is_some(),
                frame,
                "点击镜面球投影位置应选中那颗镜面球",
            ),
            212 => self.look_start = Some(snapshot.camera.clone()),
            218 => {
                let start = self.look_start.as_ref().expect("212 帧应已记录相机");
                check(
                    snapshot.active_gesture == Some("环顾中")
                        && snapshot.camera.origin == start.origin,
                    frame,
                    "中键拖动中应显示「环顾中」，且相机位置保持不动",
                );
            }
            226 => {
                let start = self.look_start.as_ref().expect("212 帧应已记录相机");
                check(
                    snapshot.camera != *start
                        && snapshot.camera.origin == start.origin
                        && !same_direction(snapshot.camera.axes().forward, start.axes().forward),
                    frame,
                    "松开中键后「环顾」只改朝向，位置不能移动",
                );
                self.look_end = Some(snapshot.camera.clone());
            }
            241 => {
                let end = self.look_end.as_ref().expect("226 帧应已记录环顾后的相机");
                check(
                    snapshot.camera == *end && snapshot.active_gesture.is_none(),
                    frame,
                    "中键拖动中按右键取消，应回到这次环顾开始前",
                );
            }
            246 => self.pan_start = Some(snapshot.camera.clone()),
            260 => {
                let start = self.pan_start.as_ref().expect("246 帧应已记录相机");
                let moved = snapshot.camera.origin != start.origin;
                let same_dir = same_direction(snapshot.camera.axes().forward, start.axes().forward);
                check(
                    moved && same_dir && same_pose(&snapshot.camera, start),
                    frame,
                    "Shift+中键平移应只移动位置、不改变朝向与视野",
                );
            }
            270 => self.dolly_start = Some(snapshot.camera.clone()),
            284 => {
                let start = self.dolly_start.as_ref().expect("270 帧应已记录相机");
                let moved = snapshot.camera.origin != start.origin;
                let same_dir = same_direction(snapshot.camera.axes().forward, start.axes().forward);
                check(
                    moved && same_dir && same_pose(&snapshot.camera, start),
                    frame,
                    "Ctrl+中键推拉应沿视线移动位置，不改朝向与 FOV",
                );
            }
            294 => self.wheel_start = Some(snapshot.camera.clone()),
            300 => {
                let start = self.wheel_start.as_ref().expect("294 帧应已记录相机");
                check(
                    snapshot.camera.origin != start.origin
                        && same_direction(snapshot.camera.axes().forward, start.axes().forward)
                        && same_pose(&snapshot.camera, start),
                    frame,
                    "滚轮应沿视线推拉，不改变朝向与 FOV",
                );
            }
            333 => check(
                snapshot.left_tab_is_scene,
                frame,
                "点击「场景」页签应切回场景库",
            ),
            341 => check(
                snapshot.scene_id == Some("simple") && snapshot.scene_title == "三原色球",
                frame,
                "点击「三原色球」卡片应切换场景",
            ),
            364 => check(snapshot.cpu_preview_open, frame, "按 C 应打开 CPU 参考快照"),
            386 => check(!snapshot.cpu_preview_open, frame, "Esc 应关闭 CPU 参考快照"),
            392 => check(snapshot.log_open, frame, "F12 应打开运行日志"),
            414 => check(!snapshot.log_open, frame, "Esc 应关闭运行日志"),
            426 => check(
                snapshot.context_menu_open,
                frame,
                "右键单击画面应打开视图上下文菜单",
            ),
            436 => check(
                !snapshot.context_menu_open,
                frame,
                "Esc 应关闭视图上下文菜单",
            ),
            446 => check(
                snapshot.scene_id == Some("cornell"),
                frame,
                "点击康奈尔盒卡片应回到滚轮回归场景",
            ),
            512 => {
                let start = self
                    .wheel_roundtrip_start
                    .as_ref()
                    .expect("458 帧应已记录缩远前的相机");
                let moved = (snapshot.camera.origin - start.origin).length();
                check(
                    moved > 100.0 && self.inner.qa_center_hit_index() == Some(3),
                    frame,
                    "三格向下滚轮应缩出 Cornell 盒外壳，中心射线改命中外侧前墙",
                );
            }
            640 => {
                let start = self
                    .wheel_roundtrip_start
                    .as_ref()
                    .expect("458 帧应已记录缩远前的相机");
                check(
                    snapshot.scene_id == Some("cornell")
                        && (snapshot.camera.origin - start.origin).length() < 0.05
                        && same_pose(&snapshot.camera, start)
                        && self.inner.qa_center_hit_index() == Some(2),
                    frame,
                    "三格向上滚轮应穿过前墙恢复缩远前的相机与室内后墙画面",
                );
            }
            648 => check(
                snapshot.tracing_mode == TracingMode::SmallpaintPainterly,
                frame,
                "点击右侧「smallpaint」应切到绘画感追踪器并重采样",
            ),
            654 => check(
                snapshot.scene_id == Some("smallpaint")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly,
                frame,
                "点击「载入 smallpaint 原作场景」应切到 10 球绘画感场景",
            ),
            662 => check(
                (snapshot.gamma - 1.0).abs() < 1.0e-6,
                frame,
                "点击「原作显示」应把 Gamma 设为 1.0（原作直接写 0–255）",
            ),
            672 => check(
                snapshot.scene_id == Some("smallpaint")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly
                    && snapshot.smallpaint_native
                    && (snapshot.gamma - 1.0).abs() < 1.0e-6,
                frame,
                "点击被禁用的「原版 smallpt」不得离开 smallpaint 原生场景的绘画感模式",
            ),
            764 => check(
                snapshot.scene_id == Some("smallpaint")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly
                    && (snapshot.gamma - 1.0).abs() < 1.0e-6,
                frame,
                "smallpaint 体验状态应保持到截图之后",
            ),
            774 => check(
                snapshot.scene_id == Some("cornell")
                    && snapshot.tracing_mode == TracingMode::ExplicitLights
                    && !snapshot.smallpaint_native,
                frame,
                "点击康奈尔盒卡片应回到普通 smallpt 场景与显式光采样语义",
            ),
            782 => check(
                snapshot.scene_id == Some("cornell")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly
                    && !snapshot.smallpaint_native
                    && (snapshot.smallpaint_compat_scale - 1.0).abs() > 1.0e-4,
                frame,
                "普通场景切到 smallpaint 应启用通用绘画感兼容模式并自动适配亮度倍率",
            ),
            786 => self.orbit_start = Some(snapshot.camera.clone()),
            796 => {
                let start = self.orbit_start.as_ref().expect("786 帧应已记录相机");
                check(
                    snapshot.active_gesture == Some("环绕支点中")
                        && snapshot.orbit_pivot.is_some()
                        && snapshot.camera.origin != start.origin,
                    frame,
                    "Alt+中键按在表面拖动应显示显式环绕支点并改变相机",
                );
                self.orbit_pivot = snapshot.orbit_pivot;
            }
            802 => {
                let start = self.orbit_start.as_ref().expect("786 帧应已记录相机");
                let pivot = self.orbit_pivot.expect("796 帧应已记录支点");
                let start_radius = (start.origin - pivot).length();
                let end_radius = (snapshot.camera.origin - pivot).length();
                check(
                    snapshot.active_gesture.is_none()
                        && snapshot.orbit_pivot.is_none()
                        && (end_radius - start_radius).abs() < 1.0e-2
                        && !same_direction(snapshot.camera.axes().forward, start.axes().forward),
                    frame,
                    "松开 Alt+中键后支点消失，环绕前后到支点的距离保持不变",
                );
            }
            874 => check(
                snapshot.scene_id == Some("cornell")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly
                    && !snapshot.smallpaint_native
                    && (snapshot.smallpaint_compat_scale - 1.0).abs() > 1.0e-4,
                frame,
                "通用绘画感兼容状态应保持到 15 号截图之后",
            ),
            886 => check(
                snapshot.scene_id == Some("cornell")
                    && snapshot.tracing_mode == TracingMode::ExplicitLights,
                frame,
                "点击「显式光采样」应把普通场景切回显式模式",
            ),
            955 => check(
                self.inner.qa_layout().camera_section_open,
                frame,
                "滚动右侧栏并点击「相机」标题应展开新相机面板",
            ),
            994 => self.undo_before = Some(snapshot.camera.clone()),
            997 => {
                let before = self
                    .undo_before
                    .as_ref()
                    .expect("994 帧应已记录移动前的相机");
                check(
                    snapshot.camera != *before,
                    frame,
                    "末尾按住 W 应改变相机，供 Undo/Redo 验收",
                );
                self.undo_changed = Some(snapshot.camera.clone());
            }
            1002 => {
                let before = self
                    .undo_before
                    .as_ref()
                    .expect("994 帧应已记录移动前的相机");
                check(
                    snapshot.camera == *before,
                    frame,
                    "Ctrl+Z 应撤销最后的键盘移动相机编辑",
                );
            }
            1006 => {
                let changed = self
                    .undo_changed
                    .as_ref()
                    .expect("997 帧应已记录移动后的相机");
                check(
                    snapshot.camera == *changed,
                    frame,
                    "Ctrl+Y 应重做被撤销的键盘移动相机编辑",
                );
            }
            _ => {}
        }

        // ---------- 布局矩形来自上一帧；第一帧还没画视口时什么都不做 ----------
        let layout = self.inner.qa_layout();
        let Some(viewport) = layout.viewport_image else {
            return;
        };
        // 导航拖动与右键菜单都从视口中心附近开始。
        let nav_start = viewport.center();

        tap(events, frame, 100, egui::Key::H);
        tap(events, frame, 124, egui::Key::Escape);
        tap_with_modifiers(events, frame, 131, Key::B, Modifiers::COMMAND);
        tap_with_modifiers(events, frame, 156, Key::B, Modifiers::COMMAND);
        tap(events, frame, 163, egui::Key::Space);

        // 左键点击镜面球：把球心投影到上一帧的图片矩形，点在球心投影位置。
        if let Some(index) = self.inner.qa_first_specular_sphere()
            && let Some(pos) = self.inner.qa_sphere_screen_position(index)
        {
            if frame == 190 {
                self.mirror_index = Some(index);
            }
            click_at(events, frame, 190, pos);
        }

        // 中键水平拖动 60 个逻辑点：原地环顾，位置不能动。
        let drag_end = nav_start + egui::vec2(60.0, 0.0);
        drag_with_middle(events, frame, 212, nav_start, drag_end, 9, Modifiers::NONE);

        // 中键拖动中按右键取消：相机应回到 06_look 结束时的状态。
        let cancel_end = nav_start + egui::vec2(30.0, 0.0);
        if frame == 230 {
            events.push(Event::PointerMoved(nav_start));
        } else if frame == 231 {
            events.push(pointer_button(nav_start, PointerButton::Middle, true));
        } else if (232..=236).contains(&frame) {
            let t = (frame - 231) as f32 / 6.0;
            events.push(Event::PointerMoved(nav_start.lerp(cancel_end, t)));
        } else if frame == 237 {
            events.push(pointer_button(cancel_end, PointerButton::Secondary, true));
        } else if frame == 238 {
            events.push(pointer_button(cancel_end, PointerButton::Middle, false));
            events.push(pointer_button(cancel_end, PointerButton::Secondary, false));
        }

        // Shift + 中键拖动：平移相机。
        drag_with_middle(
            events,
            frame,
            246,
            nav_start,
            nav_start + egui::vec2(60.0, 0.0),
            9,
            Modifiers::SHIFT,
        );

        // Ctrl + 中键向上拖动：朝中心锚点推近，不改 FOV。
        drag_with_middle(
            events,
            frame,
            270,
            nav_start,
            nav_start + egui::vec2(0.0, -45.0),
            8,
            Modifiers::CTRL,
        );

        // 滚轮推拉：一格向上（Line +1），等 egui 的平滑滚动把推拉送完。
        if frame == 294 {
            events.push(Event::PointerMoved(nav_start));
        } else if frame == 296 {
            events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            });
        }

        // 点击左栏「场景」页签，回到场景库；再点「三原色球」卡片。位置都来自上一帧的矩形。
        if let Some(tab) = layout.scene_tab_button {
            click_at(events, frame, 328, tab.center());
        }
        if let Some((_, card)) = layout.scene_cards.iter().find(|(id, _)| *id == "simple") {
            click_at(events, frame, 336, card.center());
        }

        // C：用 CPU 参考实现渲染当前场景的小图（教学对照弹窗）。
        tap(events, frame, 360, Key::C);
        // 关闭 CPU 对照弹窗后，F12 打开运行日志窗口；再关闭并右键打开视图菜单。
        tap(events, frame, 384, Key::Escape);
        tap(events, frame, 390, Key::F12);
        tap(events, frame, 412, Key::Escape);
        if frame == 420 {
            events.push(Event::PointerMoved(nav_start));
        } else if frame == 421 {
            events.push(pointer_button(nav_start, PointerButton::Secondary, true));
        } else if frame == 422 {
            events.push(pointer_button(nav_start, PointerButton::Secondary, false));
        }

        // 滚轮回归：关闭上下文菜单，重新载入康奈尔盒，向下滚三格直到越过黑色前墙，
        // 再向上滚三格。修复前第二段只会无限逼近前墙外表面；固定锚点应原路回到室内。
        tap(events, frame, 434, Key::Escape);
        if let Some((_, card)) = layout.scene_cards.iter().find(|(id, _)| *id == "cornell") {
            click_at(events, frame, 438, card.center());
        }
        if frame == 458 {
            self.wheel_roundtrip_start = Some(snapshot.camera.clone());
            events.push(Event::PointerMoved(nav_start));
        }
        for at in [460_u32, 464, 468] {
            if frame == at {
                events.push(wheel_event(-1.0));
            }
        }
        for at in [514_u32, 518, 522] {
            if frame == at {
                events.push(wheel_event(1.0));
            }
        }
        // 640 帧（最后一格滚轮在 522 帧，相隔 118 帧）等 egui 的 wheel 平滑完全送完，才能要求
        // 相机精确回到缩远前的位置；512 帧的断言只检查已经缩出外壳。

        // ---------- smallpaint 绘画感入口 ----------
        // 先在右侧「路径追踪器」点击 smallpaint，再点击出现的「载入 smallpaint 原作场景」
        // 与「原作显示（Gamma 1.0）」。所有点击位置仍来自上一帧布局矩形。
        if let Some((_, rect)) = layout
            .tracing_mode_buttons
            .iter()
            .find(|(mode, _)| *mode == TracingMode::SmallpaintPainterly)
        {
            click_at(events, frame, 644, rect.center());
        }
        if let Some(rect) = layout.smallpaint_scene_button {
            click_at(events, frame, 650, rect.center());
        }
        if let Some(rect) = layout.smallpaint_context_button {
            click_at(events, frame, 658, rect.center());
        }
        // 原生 smallpaint 场景切到经典 smallpt 会把 0–255 材质当成反照率并让路径走到
        // 1024 层上限，同时几乎撞不到 0.0001 半径点光源。按钮应禁用，点击后状态不变。
        if let Some((_, rect)) = layout
            .tracing_mode_buttons
            .iter()
            .find(|(mode, _)| *mode == TracingMode::ClassicSmallpt)
        {
            click_at(events, frame, 666, rect.center());
        }
        // ---------- smallpaint 通用绘画感（普通 smallpt 场景） ----------
        if let Some((_, card)) = layout.scene_cards.iter().find(|(id, _)| *id == "cornell") {
            click_at(events, frame, 768, card.center());
        }
        if let Some((_, rect)) = layout
            .tracing_mode_buttons
            .iter()
            .find(|(mode, _)| *mode == TracingMode::SmallpaintPainterly)
        {
            click_at(events, frame, 776, rect.center());
        }

        // ---------- Alt+中键显式环绕：按在康奈尔盒中心可视表面 ----------
        drag_with_middle(
            events,
            frame,
            792,
            nav_start,
            nav_start + egui::vec2(45.0, -12.0),
            6,
            Modifiers::ALT,
        );

        // ---------- 相机面板：滚动右侧栏并展开，截一张布局验收图 ----------
        // 先用 Home 恢复初始取景，相机面板展示的就是干净场景下的初始参数。
        tap(events, frame, 878, Key::Home);
        if let Some((_, rect)) = layout
            .tracing_mode_buttons
            .iter()
            .find(|(mode, _)| *mode == TracingMode::ExplicitLights)
        {
            click_at(events, frame, 882, rect.center());
        }
        if let Some(panel) = layout.right_panel {
            let scroll_pos = egui::pos2(panel.right() - 12.0, panel.top() + 160.0);
            if frame == 890 {
                events.push(Event::PointerMoved(scroll_pos));
            }
            for at in [894_u32, 898, 902, 906, 910, 914, 918, 922, 926, 930] {
                if frame == at {
                    events.push(wheel_event(-2.0));
                }
            }
        }
        if let Some(header) = layout.camera_section_header {
            click_at(events, frame, 948, header.center());
        }
        // 展开后相机内容会变长，再向下滚一点让整块面板进入视口。
        for at in [958_u32, 962, 966, 970, 974, 978] {
            if frame == at {
                events.push(wheel_event(-2.0));
            }
        }

        // ---------- 末尾 Undo/Redo：按住一帧 W 改动相机（无滚轮平滑尾巴），再撤销并重做 ----------
        tap(events, frame, 994, Key::W);
        tap_with_modifiers(events, frame, 1000, Key::Z, Modifiers::COMMAND);
        tap_with_modifiers(events, frame, 1004, Key::Y, Modifiers::COMMAND);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        <SmallptApp as eframe::App>::ui(&mut self.inner, ui, frame);

        let ctx = ui.ctx().clone();
        if let Some((_, name)) = SCREENSHOTS.iter().find(|(at, _)| *at == self.frame) {
            let path = self.out_dir.join(name);
            self.screenshots.lock().unwrap().record_request();
            let tracker = Arc::clone(&self.screenshots);
            ctx.request_screenshot(move |image| {
                let result = match save_screenshot(&image, &path) {
                    Ok(()) => {
                        eprintln!("[qa] 截图已保存：{}", path.display());
                        Ok(())
                    }
                    Err(error) => {
                        eprintln!("[qa] 截图保存失败：{error}");
                        Err(error)
                    }
                };
                tracker.lock().unwrap().record_result(result);
            });
        }
        if self.frame >= CLOSE_AT_FRAME {
            let (complete, completed, requested) = {
                let tracker = self.screenshots.lock().unwrap();
                (
                    tracker.is_complete(SCREENSHOTS.len()),
                    tracker.completed(),
                    tracker.requested(),
                )
            };
            let close = if complete || self.screenshot_timeout_reported {
                true
            } else {
                let started = *self.close_wait_started.get_or_insert_with(Instant::now);
                if started.elapsed() >= SCREENSHOT_TIMEOUT {
                    self.screenshot_timeout_reported = true;
                    let message = format!(
                        "等待截图回调超时：期望 {} 张，已请求 {requested} 张，完成 {completed} 张",
                        SCREENSHOTS.len()
                    );
                    eprintln!("[qa] {message}");
                    self.screenshots.lock().unwrap().record_failure(message);
                    true
                } else {
                    false
                }
            };
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        // QA 工具需要持续出帧（暂停状态下也一样），这样脚本帧号与截图请求才能继续推进。
        ctx.request_repaint();
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        <SmallptApp as eframe::App>::clear_color(&self.inner, visuals)
    }
}

fn save_screenshot(image: &egui::ColorImage, path: &Path) -> Result<(), String> {
    let [width, height] = image.resolution();
    let mut bytes = Vec::with_capacity(width * height * 4);
    for pixel in image.pixels() {
        bytes.extend_from_slice(&pixel.to_array());
    }
    let buffer = image::RgbaImage::from_raw(width as u32, height as u32, bytes)
        .ok_or_else(|| "ColorImage 转 RGBA 失败".to_owned())?;
    buffer
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|error| format!("写入 {} 失败：{error}", path.display()))
}

fn main() -> anyhow::Result<()> {
    smallpt_gpu_rs::logging::install();

    let out_dir = PathBuf::from("target/qa");
    std::fs::create_dir_all(&out_dir)?;
    let screenshots = Arc::new(Mutex::new(QaScreenshotTracker::default()));
    let app_screenshots = Arc::clone(&screenshots);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Smallpt GPU · QA 自动验收")
            .with_app_id("smallpt-gpu-rs-qa")
            .with_icon(smallpt_gpu_rs::branding::window_icon()?)
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([1120.0, 720.0])
            // 截图以 1480×920 逻辑窗口为基准；不同显示器上不要让 eframe 把它钳制到
            // 屏幕大小，否则截图会随环境漂移。点击坐标是动态算的，不受影响。
            .with_clamp_size_to_monitor_size(false),
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        system_font_fallback: true,
        ..Default::default()
    };

    eframe::run_native(
        "Smallpt GPU · QA 自动验收",
        native_options,
        Box::new(move |cc| {
            let inner = SmallptApp::new(cc)?;
            Ok(Box::new(QaApp {
                inner,
                frame: 0,
                out_dir,
                mirror_index: None,
                look_start: None,
                look_end: None,
                pan_start: None,
                dolly_start: None,
                wheel_start: None,
                orbit_start: None,
                orbit_pivot: None,
                wheel_roundtrip_start: None,
                undo_before: None,
                undo_changed: None,
                screenshots: app_screenshots,
                close_wait_started: None,
                screenshot_timeout_reported: false,
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("QA 窗口运行失败：{error}"))?;

    let tracker = screenshots.lock().unwrap();
    if let Some(error) = tracker.validation_error(SCREENSHOTS.len()) {
        return Err(anyhow::anyhow!(
            "QA 未通过（截图完成 {}/{}）：{error}",
            tracker.completed(),
            tracker.requested()
        ));
    }
    eprintln!(
        "[qa] 全部状态断言通过，{} 张截图已保存到 target/qa/",
        tracker.completed()
    );
    Ok(())
}
