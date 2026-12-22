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
    (238, "06_orbit.png"),
    (270, "07_simple_scene.png"),
    (294, "08_cpu_reference.png"),
];

const CLOSE_AT_FRAME: u32 = 308;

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
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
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

        // 右键水平拖动 60 个逻辑点，测试「绕注视点环绕」。
        let drag_start = Pos2::new(700.0, 470.0);
        if frame == 212 {
            events.push(Event::PointerMoved(drag_start));
        } else if frame == 213 {
            events.push(pointer_button(drag_start, PointerButton::Secondary, true));
        } else if (214..=222).contains(&frame) {
            let step = f32::from((frame - 213) as u16) * 6.0;
            events.push(Event::PointerMoved(Pos2::new(
                drag_start.x + step,
                drag_start.y,
            )));
        } else if frame == 223 {
            let end = Pos2::new(drag_start.x + 60.0, drag_start.y);
            events.push(pointer_button(end, PointerButton::Secondary, false));
        }

        // 点击左侧「场景」页签（约逻辑坐标 79, 79），回到场景库。
        let scene_tab = Pos2::new(79.0, 79.0);
        match frame {
            246 => events.push(Event::PointerMoved(scene_tab)),
            247 => events.push(pointer_button(scene_tab, PointerButton::Primary, true)),
            248 => events.push(pointer_button(scene_tab, PointerButton::Primary, false)),
            _ => {}
        }
        // 再点击场景网格第一行第二列的「三原色球」（按 1480×920 逻辑布局换算）。
        let simple_card = Pos2::new(221.0, 344.0);
        match frame {
            254 => events.push(Event::PointerMoved(simple_card)),
            255 => events.push(pointer_button(simple_card, PointerButton::Primary, true)),
            256 => events.push(pointer_button(simple_card, PointerButton::Primary, false)),
            _ => {}
        }
        // C：用 CPU 参考实现渲染当前场景的小图（教学对照弹窗）。
        tap(events, frame, 274, Key::C);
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
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let out_dir = PathBuf::from("target/qa");
    std::fs::create_dir_all(&out_dir)?;

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Smallpt GPU · QA 自动验收")
            .with_app_id("smallpt-gpu-rs-qa")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([1120.0, 720.0]),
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
