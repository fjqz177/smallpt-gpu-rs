//! 浮窗：快捷键帮助、关于、错误提示、CPU 参考对照与底部 Toast。

use std::cell::Cell;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Ui, Vec2,
};

use super::theme::*;
use super::widgets::{self, shortcut_row};
use crate::app::{SmallptApp, ToastTone};

/// 绘制所有当前打开的浮窗。
pub fn show(app: &mut SmallptApp, ctx: &egui::Context) {
    show_help(app, ctx);
    show_about(app, ctx);
    show_error(app, ctx);
    show_cpu_preview(app, ctx);
    show_toast(app, ctx);
}

fn show_help(app: &mut SmallptApp, ctx: &egui::Context) {
    if !app.help_open {
        return;
    }
    let mut open = true;
    let close_clicked = Cell::new(false);
    let window_height = (ctx.content_rect().height() - 100.0).clamp(360.0, 820.0);
    egui::Window::new("快捷键与操作")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([660.0, window_height])
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height((window_height - 120.0).max(220.0))
                .show(ui, |ui| {
                    help_contents(ui);
                    ui.add_space(6.0);
                    if ui.button("知道了").clicked() {
                        close_clicked.set(true);
                    }
                });
        });
    if !open || close_clicked.get() {
        app.help_open = false;
    }
}

fn help_contents(ui: &mut Ui) {
    ui.label(
        RichText::new("新的操作方式")
            .size(font::TITLE)
            .strong()
            .color(TEXT),
    );
    ui.add_space(2.0);
    widgets::hint(
        ui,
        "相机是一台自由相机：中键拖动只改朝向（环顾），WASD 沿视线飞行；Shift+中键平移、Ctrl+中键/滚轮推拉。只有 Alt+中键按在可见表面上时，才绕那个明确支点环绕。有浮窗时只处理关闭浮窗的按键（Esc、帮助的 F1/H、日志的 F12）；否则输入框聚焦时单键快捷键让路，Ctrl+S/O/Q 仍可用，Ctrl+Z/Y/B 也让路。",
    );
    ui.add_space(6.0);

    widgets::section_title(ui, "相机与鼠标");
    shortcut_row(
        ui,
        &["W", "A", "S", "D"],
        "沿视线飞行 / 水平侧移；按住 Shift 提速 3 倍",
    );
    shortcut_row(ui, &["Q", "E"], "下降 / 上升（沿世界 Y 轴）");
    shortcut_row(ui, &["方向键"], "原地环顾：← → 转向、↑ ↓ 抬头 / 低头");
    shortcut_row(
        ui,
        &["中键拖动"],
        "环顾：位置不动，向右拖视线右转、向上拖视线抬高",
    );
    shortcut_row(
        ui,
        &["Shift", "中键拖动"],
        "平移：相机在屏幕平面横移，整次拖动使用固定深度，画面 1:1 跟手",
    );
    shortcut_row(
        ui,
        &["Ctrl", "中键拖动"],
        "推拉：朝固定锚点靠近 / 后退，不改变镜头视野",
    );
    shortcut_row(
        ui,
        &["滚轮"],
        "推拉视图（不改 FOV）；Shift + 滚轮在屏幕平面内上下平移",
    );
    shortcut_row(
        ui,
        &["Alt", "中键按在物体表面"],
        "显式环绕：绕光标命中的支点转动整台相机；空处不开始并给出提示",
    );
    shortcut_row(
        ui,
        &["中键拖动中", "右键"],
        "取消本次环顾 / 平移 / 推拉 / 环绕，相机回到按下之前",
    );
    shortcut_row(
        ui,
        &["右键单击画面"],
        "打开视图上下文菜单（聚焦、恢复视角、采样控制等）",
    );
    shortcut_row(ui, &["Home"], "恢复场景的初始视角");
    widgets::hint(
        ui,
        "右侧「相机」面板显示位置、偏航、俯仰和实际垂直 FOV；“注视点”不再作为可编辑参数。滚轮推拉不改变视野，只有面板里的视野滑条才改镜头。",
    );
    ui.add_space(6.0);

    widgets::section_title(ui, "选择与编辑球体");
    shortcut_row(
        ui,
        &["左键单击画面"],
        "拾取并选中球体，自动切到左侧对象页（球 N · 面 M）",
    );
    shortcut_row(ui, &["[", "]"], "选择上一个 / 下一个球体");
    shortcut_row(ui, &["F"], "把相机聚焦到选中的球体");
    shortcut_row(ui, &["Shift", "方向键"], "在画面平面内微调选中球体的位置");
    shortcut_row(ui, &["Shift", "PgUp / PgDn"], "沿世界 Y 轴移动选中的球体");
    shortcut_row(
        ui,
        &["Ctrl+Z"],
        "撤销上一步（相邻两次修改间隔小于 450ms 的连续编辑合并为一步）",
    );
    shortcut_row(ui, &["Ctrl+Y"], "重做（也可以 Ctrl+Shift+Z）");
    shortcut_row(ui, &["Esc"], "关闭弹窗 → 退出专注模式 → 取消选择");
    ui.add_space(6.0);

    widgets::section_title(ui, "渲染");
    shortcut_row(ui, &["Space"], "暂停 / 继续渲染；已达标时则从头开始");
    shortcut_row(ui, &["R"], "清空累积，从样本 0 重新开始采样");
    shortcut_row(ui, &["C"], "用 CPU 参考实现渲染当前场景的小图（教学对照）");
    shortcut_row(ui, &["单步 +1 样本"], "暂停时在右侧点按，只追加一个新样本");
    shortcut_row(
        ui,
        &["目标采样数"],
        "设为 0 表示无限细化；达到目标会自动暂停",
    );
    ui.add_space(6.0);

    widgets::section_title(ui, "文件与视图");
    shortcut_row(ui, &["Ctrl+S"], "把当前显示画面保存成 PNG");
    shortcut_row(ui, &["Ctrl+O"], "打开磁盘上的 .scn 场景文件");
    shortcut_row(ui, &["Ctrl+B"], "切换专注模式（隐藏左右侧栏）");
    shortcut_row(ui, &["H / F1"], "打开 / 关闭本快捷键表");
    shortcut_row(
        ui,
        &["F12"],
        "打开 / 关闭「运行日志」窗口（帮助 → 运行日志…）",
    );
    shortcut_row(ui, &["Ctrl+Q"], "退出程序");
    ui.add_space(6.0);

    widgets::card(ui, |ui| {
        ui.label(
            RichText::new("与 C++ 原版的键位区别")
                .size(font::SMALL)
                .strong()
                .color(TEXT),
        );
        ui.add_space(2.0);
        widgets::hint(
            ui,
            "原版用 +/- 选球、数字键移球、PageUp/PageDown 移注视点、n/m/v/b 调多设备权重。Rust 版改成了：列表/画面点选 + [ ] 切换、Shift+方向键移球；每台设备的权重不再是手工参数——单 GPU 渐进渲染由自适应帧预算调度；色调映射与采样统计则放进了右侧面板。",
        );
    });
}

fn show_about(app: &mut SmallptApp, ctx: &egui::Context) {
    if !app.about_open {
        return;
    }
    let mut open = true;
    let close_clicked = Cell::new(false);
    egui::Window::new("关于 SmallptGPU · Rust")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([600.0, 540.0])
        .show(ctx, |ui| {
            ui.label(RichText::new("SmallptGPU · Rust").size(font::DISPLAY).strong().color(TEXT));
            ui.label(
                RichText::new("一个可以读懂的 GPU 路径追踪教学演示")
                    .size(font::BODY)
                    .color(ACCENT),
            );
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(5.0);

            ui.label(RichText::new("算法血统").size(font::BODY).strong().color(TEXT));
            widgets::hint(
                ui,
                "Kevin Beason 的 smallpt（2008）→ David Bucciarelli 的 SmallptGPU/SmallptGPU2（2009）→ 本仓库作者的 smallptGPU-Py → 本项目。内置场景按作者分组：Kevin 的 smallpt.cpp 原版、Kevin 的 extraScenes.txt、SmallptGPU 社区移植示例，以及 Károly Zsolnai-Fehér 的 smallpaint 绘画感场景（docs/scenes.md）。smallpaint 部分采用 MITNC-1.0，其余采用 MIT；署名见 LICENSES/ 与 README。",
            );
            ui.add_space(6.0);

            ui.label(RichText::new("这一版有什么").size(font::BODY).strong().color(TEXT));
            for line in [
                "• wgpu 30 + WGSL 计算着色器：不再需要 OpenCL SDK 或 GLUT；单个 exe 即可启动，不再弹出控制台窗口。",
                "• 与 GPU 同构的 CPU 参考实现：教学、自动测试与统计对照都用它；两者的随机数顺序严格一致。",
                "• 全新 egui 中文界面：场景卡片、球体编辑器、相机控制、色调映射、性能统计、PNG 导出、内置运行日志与快捷键帮助。",
                "• 保留原版算法：EPSILON 0.01、最多 7 次表面交互、45° 平面缩放、Gamma 2.2、玻璃折射率 1.5、DIFF 直接光采样。",
                "• 路径追踪器可切换：显式光采样 / 原版 smallpt / smallpaint 绘画感（有意复刻相关 Halton、未旋转未归一化半球采样等 bug，不是无偏渲染）。",
            ] {
                ui.label(RichText::new(line).size(font::SMALL).color(TEXT));
            }
            ui.add_space(6.0);

            ui.label(RichText::new("外部库").size(font::BODY).strong().color(TEXT));
            widgets::hint(
                ui,
                "eframe / egui（界面）· wgpu（计算）· bytemuck（GPU 数据布局）· image（PNG / HDR）· rfd（系统文件对话框）· anyhow / log / env_filter / jiff（错误与日志）· pollster（测试 / 示例）。",
            );
            ui.add_space(6.0);

            ui.label(
                RichText::new(format!(
                    "版本 {} · MIT License · smallpaint 部分 MITNC-1.0",
                    env!("CARGO_PKG_VERSION")
                ))
                    .size(font::SMALL)
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
            if ui.button("关闭").clicked() {
                close_clicked.set(true);
            }
        });
    if !open || close_clicked.get() {
        app.about_open = false;
    }
}

fn show_error(app: &mut SmallptApp, ctx: &egui::Context) {
    let Some(error) = app.error.clone() else {
        return;
    };
    let mut dismissed = false;
    egui::Window::new(error.title.as_str())
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(500.0)
        .show(ctx, |ui| {
            ui.label(RichText::new(&error.detail).size(font::BODY).color(TEXT));
            ui.add_space(8.0);
            if ui.button("知道了").clicked() {
                dismissed = true;
            }
        });
    if dismissed {
        app.error = None;
    }
}

fn show_toast(app: &mut SmallptApp, ctx: &egui::Context) {
    let Some(toast) = app.toast.as_ref() else {
        return;
    };
    let born = toast.born;
    let text = toast.text.clone();
    let tone = toast.tone;
    let age = born.elapsed();
    const TOAST_LIFETIME: Duration = Duration::from_secs(4);
    if age >= TOAST_LIFETIME {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(TOAST_LIFETIME - age);

    let color = match tone {
        ToastTone::Info => TEAL,
        ToastTone::Success => GREEN,
        ToastTone::Warn => ACCENT,
    };

    egui::Area::new(egui::Id::unique("smallpt_toast"))
        .anchor(Align2::CENTER_BOTTOM, [0.0, -42.0])
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(BG_CARD_HOVER)
                .stroke(Stroke::new(1.0, BORDER_STRONG))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.5, color);
                        ui.label(RichText::new(text).size(font::SMALL).color(TEXT));
                    });
                });
        });
}

fn show_cpu_preview(app: &mut SmallptApp, ctx: &egui::Context) {
    if app.cpu_preview.is_none() {
        return;
    }
    let mut open = true;
    let mut close_clicked = false;
    egui::Window::new("CPU 参考对照 · 教学快照")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(560.0)
        .show(ctx, |ui| {
            let Some(preview) = app.cpu_preview.as_ref() else {
                return;
            };
            ui.label(RichText::new("同一套算法，换 CPU 来跑").size(font::TITLE).strong().color(TEXT));
            widgets::hint(
                ui,
                "这张小图由 CPU 参考实现逐像素渲染：与 GPU 版共用同一套随机数、采样顺序和三种材质。为了速度故意使用低分辨率与少量样本，所以噪声明显是正常的。它只用于教学对照；交互式渲染仍由 GPU 完成。",
            );
            ui.add_space(6.0);

            let target_width = 480.0_f32.max(preview.width as f32);
            let scale = (target_width / preview.width as f32).max(1.0);
            let size = Vec2::new(preview.width as f32 * scale, preview.height as f32 * scale);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect.expand(5.0), CornerRadius::same(8), BG_DEEP);
            ui.painter().image(
                preview.texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            ui.painter().rect_stroke(
                rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, BORDER_STRONG),
                egui::StrokeKind::Outside,
            );
            ui.add_space(5.0);
            ui.label(
                RichText::new(format!(
                    "CPU · {}×{} · {} spp · 用时 {:.2} 秒 · 种子 {}",
                    preview.width,
                    preview.height,
                    preview.samples,
                    preview.elapsed.as_secs_f64(),
                    app.settings.seed
                ))
                .size(font::SMALL)
                .color(TEXT_MUTED),
            );
            ui.add_space(4.0);
            if ui.button("关闭").clicked() {
                close_clicked = true;
            }
        });
    if !open || close_clicked {
        app.cpu_preview = None;
    }
}
