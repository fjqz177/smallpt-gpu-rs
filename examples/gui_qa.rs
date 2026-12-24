//! 自动界面验收工具（开发用）：启动真实窗口，按脚本注入键盘事件并保存截图。
//!
//! 用法：`cargo run --release --example gui_qa`
//! 截图输出到 `target/qa/`。它不参与主程序，也不依赖桌面自动化授权。

use std::path::{Path, PathBuf};

use eframe::egui;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};
use smallpt_gpu_rs::app::SmallptApp;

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
];

const CLOSE_AT_FRAME: u32 = 440;

struct QaApp {
    inner: SmallptApp,
    frame: u32,
    out_dir: PathBuf,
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

impl eframe::App for QaApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.frame += 1;
        let frame = self.frame;
        let events = &mut raw_input.events;
        tap(events, frame, 100, egui::Key::H);
        tap(events, frame, 124, egui::Key::Escape);
        tap_with_modifiers(events, frame, 131, Key::B, Modifiers::COMMAND);
        tap_with_modifiers(events, frame, 156, Key::B, Modifiers::COMMAND);
        tap(events, frame, 163, egui::Key::Space);

        // 在画面里左键点击镜面球（由 960×720 画面等比缩放后换算出的逻辑坐标）。
        let mirror_pos = Pos2::new(590.0, 544.0);
        match frame {
            190 | 191 => events.push(Event::PointerMoved(mirror_pos)),
            192 => events.push(pointer_button(mirror_pos, PointerButton::Primary, true)),
            193 => events.push(pointer_button(mirror_pos, PointerButton::Primary, false)),
            _ => {}
        }

        // Blender 式导航：中键水平拖动 60 个逻辑点，测试「绕注视点环绕」。
        let drag_start = Pos2::new(700.0, 470.0);
        if frame == 212 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 213 {
            events.push(pointer_button(drag_start, PointerButton::Middle, true));
        } else if (214..=222).contains(&frame) {
            let step = f32::from((frame - 213) as u16) * 6.0;
            events.push(Event::PointerMoved(Pos2::new(
                drag_start.x + step,
                drag_start.y,
            )));
        } else if frame == 223 {
            let end = Pos2::new(drag_start.x + 60.0, drag_start.y);
            events.push(pointer_button(end, PointerButton::Middle, false));
        }

        // 中键拖动中按右键取消：应该回到 06_orbit 结束时的相机（06a 应与 06 像素一致）。
        if frame == 230 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 231 {
            events.push(pointer_button(drag_start, PointerButton::Middle, true));
        } else if (232..=236).contains(&frame) {
            let step = f32::from((frame - 231) as u16) * 6.0;
            events.push(Event::PointerMoved(Pos2::new(
                drag_start.x + step,
                drag_start.y,
            )));
        } else if frame == 237 {
            let end = Pos2::new(drag_start.x + 30.0, drag_start.y);
            events.push(pointer_button(end, PointerButton::Secondary, true));
        } else if frame == 238 {
            let end = Pos2::new(drag_start.x + 30.0, drag_start.y);
            events.push(pointer_button(end, PointerButton::Middle, false));
            events.push(pointer_button(end, PointerButton::Secondary, false));
        }

        // Shift + 中键拖动：平移相机。
        if frame == 246 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 247 {
            events.push(Event::ModifiersChanged(Modifiers::SHIFT));
            events.push(pointer_button_with_modifiers(
                drag_start,
                PointerButton::Middle,
                true,
                Modifiers::SHIFT,
            ));
        } else if (248..=256).contains(&frame) {
            let step = f32::from((frame - 247) as u16) * 6.0;
            events.push(Event::PointerMoved(Pos2::new(
                drag_start.x + step,
                drag_start.y,
            )));
        } else if frame == 257 {
            let end = Pos2::new(drag_start.x + 60.0, drag_start.y);
            events.push(pointer_button_with_modifiers(
                end,
                PointerButton::Middle,
                false,
                Modifiers::SHIFT,
            ));
            events.push(Event::ModifiersChanged(Modifiers::NONE));
        }

        // Ctrl + 中键向上拖动：以注视点为中心缩放（推近）。
        if frame == 270 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 271 {
            events.push(Event::ModifiersChanged(Modifiers::CTRL));
        } else if frame == 272 {
            events.push(pointer_button_with_modifiers(
                drag_start,
                PointerButton::Middle,
                true,
                Modifiers::CTRL,
            ));
        } else if (273..=280).contains(&frame) {
            let step = f32::from((frame - 272) as u16) * 5.0;
            events.push(Event::PointerMoved(Pos2::new(
                drag_start.x,
                drag_start.y - step,
            )));
        } else if frame == 281 {
            let end = Pos2::new(drag_start.x, drag_start.y - 45.0);
            events.push(pointer_button_with_modifiers(
                end,
                PointerButton::Middle,
                false,
                Modifiers::CTRL,
            ));
            events.push(Event::ModifiersChanged(Modifiers::NONE));
        }

        // 滚轮缩放：一格向上（Line +1），等 egui 的平滑滚动把缩放送完。
        if frame == 294 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 296 {
            events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            });
        }

        // 点击左侧「场景」页签（约逻辑坐标 79, 79），回到场景库。
        let scene_tab = Pos2::new(79.0, 79.0);
        match frame {
            328 => events.push(Event::PointerMoved(scene_tab)),
            329 => events.push(pointer_button(scene_tab, PointerButton::Primary, true)),
            330 => events.push(pointer_button(scene_tab, PointerButton::Primary, false)),
            _ => {}
        }
        // 再点击场景网格第一行第二列的「三原色球」（按 1480×920 逻辑布局换算）。
        let simple_card = Pos2::new(221.0, 344.0);
        match frame {
            336 => events.push(Event::PointerMoved(simple_card)),
            337 => events.push(pointer_button(simple_card, PointerButton::Primary, true)),
            338 => events.push(pointer_button(simple_card, PointerButton::Primary, false)),
            _ => {}
        }
        // C：用 CPU 参考实现渲染当前场景的小图（教学对照弹窗）。
        tap(events, frame, 360, Key::C);
        // 关闭 CPU 对照弹窗后，F12 打开运行日志窗口；再关闭并右键打开视图菜单。
        tap(events, frame, 384, Key::Escape);
        tap(events, frame, 390, Key::F12);
        tap(events, frame, 412, Key::Escape);
        if frame == 420 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 421 {
            events.push(pointer_button(drag_start, PointerButton::Secondary, true));
        } else if frame == 422 {
            events.push(pointer_button(drag_start, PointerButton::Secondary, false));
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
            // QA 的硬编码坐标和截图以 1480×920 逻辑窗口为基准；不同显示器上不要让
            // eframe 把它钳制到屏幕大小，否则坐标和截图都会随环境漂移。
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
            }))
        }),
    )
    .map_err(|error| anyhow::anyhow!("QA 窗口运行失败：{error}"))?;
    Ok(())
}
