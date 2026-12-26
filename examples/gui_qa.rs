//! 真实窗口自动验收：启动 eframe 窗口、按帧注入键盘/指针事件、截图到 `target/qa/`。
//!
//! 与早期版本不同，脚本**不再硬编码坐标**：
//! - 点击位置从上一帧的布局矩形推导（视口图片矩形、页签按钮、场景卡片），
//!   由 `SmallptApp::qa_layout` / `qa_sphere_screen_position` 提供。面板宽度、字号或
//!   窗口尺寸变化后不需要同步维护坐标；
//! - 每一步注入事件后都用 `SmallptApp::qa_snapshot` **断言状态**（选中了哪颗球、
//!   相机是否回到拖动前、弹窗开没开……），布局一变就立刻 panic，而不是靠人眼看 18 张 PNG。
//!
//! 运行：`cargo run --release --example gui_qa`，退出码非零即有断言失败。

use std::path::{Path, PathBuf};

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use smallpt_gpu_rs::app::SmallptApp;
use smallpt_gpu_rs::camera::Camera;
use smallpt_gpu_rs::scene::TracingMode;

/// 第几帧请求截图 → 文件名。
const SCREENSHOTS: &[(u32, &str)] = &[
    (90, "01_main.png"),
    (118, "02_help.png"),
    (150, "03_focus.png"),
    (182, "04_paused.png"),
    (207, "05_selected.png"),
    (228, "06_orbit.png"),
    (242, "06a_cancel.png"),
    (266, "06b_pan.png"),
    (290, "06c_zoom.png"),
    (320, "06d_wheel_zoom.png"),
    (356, "07_simple_scene.png"),
    (378, "08_cpu_reference.png"),
    (406, "09_log_window.png"),
    (432, "10_context_menu.png"),
    (510, "11_wheel_outside.png"),
    (638, "12_wheel_recovered.png"),
    (760, "13_smallpaint.png"),
    (870, "14_smallpaint_compat.png"),
];

const CLOSE_AT_FRAME: u32 = 885;

struct QaApp {
    inner: SmallptApp,
    frame: u32,
    out_dir: PathBuf,
    /// 点选的镜面球下标（从场景里找，不硬编码）。
    mirror_index: Option<usize>,
    /// 各导航步骤开始前的相机，用来断言「改了什么、没改什么」。
    orbit_start: Option<Camera>,
    /// 环绕结束、尚未取消时的相机；取消后必须回到这里。
    orbit_end: Option<Camera>,
    pan_start: Option<Camera>,
    zoom_start: Option<Camera>,
    wheel_start: Option<Camera>,
    /// 回到康奈尔盒后、缩远之前的相机；缩出再滚回来应恢复到这里。
    wheel_roundtrip_start: Option<Camera>,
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

/// 两个方向向量是否一致（平移会同时移动起点与注视点，差 1 ulp 也算一致）。
fn same_direction(a: smallpt_gpu_rs::math::Vec3, b: smallpt_gpu_rs::math::Vec3) -> bool {
    (a - b).length() < 1.0e-5
}

impl eframe::App for QaApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.frame += 1;
        let frame = self.frame;
        let events = &mut raw_input.events;

        // ---------- 断言上一步的结果 ----------
        let snapshot = self.inner.qa_snapshot();
        match frame {
            102 => check(snapshot.help_open, frame, "按 H 应打开快捷键帮助"),
            126 => check(!snapshot.help_open, frame, "Esc 应关闭帮助"),
            133 => check(snapshot.focus_mode, frame, "Ctrl+B 应进入专注模式"),
            158 => check(!snapshot.focus_mode, frame, "再按 Ctrl+B 应退出专注模式"),
            165 => check(!snapshot.running, frame, "Space 应暂停渲染"),
            196 => check(
                snapshot.selected_sphere == self.mirror_index && self.mirror_index.is_some(),
                frame,
                "点击镜面球投影位置应选中那颗镜面球",
            ),
            212 => self.orbit_start = Some(snapshot.camera.clone()),
            226 => {
                let start = self.orbit_start.as_ref().expect("212 帧应已记录相机");
                check(
                    snapshot.camera != *start,
                    frame,
                    "中键水平拖动应环绕相机（暂停中也应补 1 个样本的预览）",
                );
                self.orbit_end = Some(snapshot.camera.clone());
            }
            241 => {
                let end = self.orbit_end.as_ref().expect("226 帧应已记录环绕后的相机");
                check(
                    snapshot.camera == *end,
                    frame,
                    "中键拖动中按右键取消，相机应回到拖动前",
                );
            }
            246 => self.pan_start = Some(snapshot.camera.clone()),
            260 => {
                let start = self.pan_start.as_ref().expect("246 帧应已记录相机");
                let moved = snapshot.camera.origin != start.origin;
                let same_dir = same_direction(snapshot.camera.axes().forward, start.axes().forward);
                check(
                    moved && same_dir,
                    frame,
                    "Shift+中键平移应只移动位置、不改变朝向",
                );
            }
            270 => self.zoom_start = Some(snapshot.camera.clone()),
            284 => {
                let start = self.zoom_start.as_ref().expect("270 帧应已记录相机");
                let moved = snapshot.camera.origin != start.origin;
                let same_dir = same_direction(snapshot.camera.axes().forward, start.axes().forward);
                // origin 与 target 一起平移，二者之差（方向锚点的相对位置）应保持不变。
                let anchor_offset = (snapshot.camera.target - snapshot.camera.origin)
                    - (start.target - start.origin);
                let kept_anchor = anchor_offset.length() < 1.0e-4;
                check(
                    moved && same_dir && kept_anchor,
                    frame,
                    "Ctrl+中键缩放应沿视线推近、朝向与锚点距离不变",
                );
            }
            294 => self.wheel_start = Some(snapshot.camera.clone()),
            300 => {
                let start = self.wheel_start.as_ref().expect("294 帧应已记录相机");
                check(
                    snapshot.camera.origin != start.origin
                        && same_direction(snapshot.camera.axes().forward, start.axes().forward),
                    frame,
                    "滚轮应沿视线缩放",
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
                        && (snapshot.camera.target - start.target).length() < 0.05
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
            874 => check(
                snapshot.scene_id == Some("cornell")
                    && snapshot.tracing_mode == TracingMode::SmallpaintPainterly
                    && !snapshot.smallpaint_native
                    && (snapshot.smallpaint_compat_scale - 1.0).abs() > 1.0e-4,
                frame,
                "通用绘画感兼容状态应保持到 14 号截图之后",
            ),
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

        // 左键点击镜面球：把球心投影到上一帧的图片矩形，点在球心正上方。
        if let Some(index) = self.inner.qa_first_specular_sphere()
            && let Some(pos) = self.inner.qa_sphere_screen_position(index)
        {
            if frame == 190 {
                self.mirror_index = Some(index);
            }
            click_at(events, frame, 190, pos);
        }

        // Blender 式导航：中键水平拖动 60 个逻辑点，测试「绕注视点环绕」。
        let drag_end = nav_start + egui::vec2(60.0, 0.0);
        drag_with_middle(events, frame, 212, nav_start, drag_end, 9, Modifiers::NONE);

        // 中键拖动中按右键取消：相机应回到 06_orbit 结束时的状态（06a 与 06 像素一致）。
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

        // Ctrl + 中键向上拖动：以注视点为中心缩放（推近）。
        drag_with_middle(
            events,
            frame,
            270,
            nav_start,
            nav_start + egui::vec2(0.0, -45.0),
            8,
            Modifiers::CTRL,
        );

        // 滚轮缩放：一格向上（Line +1），等 egui 的平滑滚动把缩放送完。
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
        // 640 帧（最后一格滚轮后约 1.2 秒）等 egui 的 wheel 平滑完全送完，才能要求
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
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        <SmallptApp as eframe::App>::ui(&mut self.inner, ui, frame);

        let ctx = ui.ctx().clone();
        if let Some((_, name)) = SCREENSHOTS.iter().find(|(at, _)| *at == self.frame) {
            let path = self.out_dir.join(name);
            ctx.request_screenshot(move |image| match save_screenshot(&image, &path) {
                Ok(()) => eprintln!("[qa] 截图已保存：{}", path.display()),
                Err(error) => eprintln!("[qa] 截图保存失败：{error}"),
            });
        }
        if self.frame == CLOSE_AT_FRAME - 1 {
            eprintln!(
                "[qa] 全部状态断言通过，{} 张截图已写入 target/qa/",
                SCREENSHOTS.len()
            );
        }
        if self.frame >= CLOSE_AT_FRAME {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
                orbit_start: None,
                orbit_end: None,
                pan_start: None,
                zoom_start: None,
                wheel_start: None,
                wheel_roundtrip_start: None,
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("QA 窗口运行失败：{error}"))?;
    Ok(())
}
