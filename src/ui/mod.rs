//! 界面层：只负责「画」与收集操作，具体行为由 [`crate::app::SmallptApp`] 实现。
//!
//! # 界面结构
//!
//! ```text
//! ┌──────────────────────────────────────────────────────────────────────────┐
//! │ 顶栏 54 点：品牌 · 文件/场景/渲染/视图/帮助 · 撤销/重做 · 状态胶囊       │
//! ├────────────────────┬──────────────────────────────┬──────────────────────┤
//! │ 左栏 300 点        │ 中央视口（GPU 显示纹理）     │ 右栏 316 点          │
//! │ 场景 / 对象        │ 拾取 · 环顾 / 平移 / 推拉    │ 路径追踪器           │
//! │ 页签（球 N·面 M）  │ Alt 环绕 · WASD 飞行         │ 渲染控制 / 分辨率    │
//! │ 场景卡片           │ HUD · 支点 · 聚焦            │ 显示与色调映射       │
//! │ 列表 / 属性        │                              │ 相机 / 统计 / 高级   │
//! ├────────────────────┴──────────────────────────────┴──────────────────────┤
//! │ 底栏 26 点：GPU 型号 · 当前选中球体 · 操作提示（H 打开帮助）             │
//! └──────────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! 图中尺寸单位均为 egui 逻辑点（点），不是物理像素。
//!
//! 专注模式（`Ctrl+B`）隐藏左右侧栏，只保留顶栏、视口与底栏。
//!
//! 每帧的顺序：处理快捷键 → 画所有面板并收集 `Action` → 执行动作 →
//! `sync_after_ui` 同步 GPU → 浮窗/Toast → `render_step` 推进采样。

pub(crate) mod dialogs;
pub(crate) mod left_panel;
pub(crate) mod logs;
pub(crate) mod right_panel;
pub(crate) mod theme;
pub(crate) mod top_bar;
pub(crate) mod viewport;
pub(crate) mod widgets;

use eframe::egui::{self, Margin, RichText, Ui};

use crate::app::{Action, SmallptApp};
use theme::*;

/// 某个渲染状态（渲染中 / 已暂停 / 已完成）对应的强调色。
pub(crate) fn state_color(app: &SmallptApp) -> egui::Color32 {
    if app.is_complete() {
        GREEN
    } else if app.running {
        ACCENT
    } else {
        TEXT_MUTED
    }
}

/// 根界面：按顺序绘制各个面板并驱动本帧的状态同步与渲染推进。
pub fn draw(app: &mut SmallptApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();

    // 调整分辨率后换下来的旧贴图要晚一帧释放，避免本帧的绘制指令引用已删除的 TextureId。
    app.free_retired_textures();
    app.handle_shortcuts(&ctx);

    let mut actions: Vec<Action> = Vec::new();

    egui::Panel::top("smallpt_top_bar")
        .exact_size(54.0)
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(BG_PANEL)
                .inner_margin(Margin::symmetric(14, 0)),
        )
        .show(ui, |ui| {
            actions.extend(top_bar::show(app, ui));
        });

    egui::Panel::bottom("smallpt_status_bar")
        .exact_size(26.0)
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(BG_PANEL)
                .inner_margin(Margin::symmetric(14, 0)),
        )
        .show(ui, |ui| {
            status_bar(app, ui);
        });

    if !app.focus_mode {
        egui::Panel::left("smallpt_left_panel")
            .resizable(false)
            .exact_size(300.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                actions.extend(left_panel::show(app, ui));
            });

        let right_panel = egui::Panel::right("smallpt_right_panel")
            .resizable(false)
            .exact_size(316.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                actions.extend(right_panel::show(app, ui));
            });
        app.layout_rects.right_panel = Some(right_panel.response.rect);
    }

    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(BG_DEEP)
                .inner_margin(Margin::same(0)),
        )
        .show(ui, |ui| {
            actions.extend(viewport::show(app, ui));
        });

    for action in actions {
        app.apply_action(action, &ctx);
    }
    app.sync_after_ui(&ctx);
    app.poll_png_save(&ctx);

    logs::show(app, &ctx);
    dialogs::show(app, &ctx);
    app.render_step(&ctx);
}

/// 底栏：GPU 身份、当前选中的球体与鼠标操作提示。
fn status_bar(app: &SmallptApp, ui: &mut Ui) {
    ui.horizontal_centered(|ui| {
        ui.label(
            RichText::new("GPU")
                .size(font::CAPTION)
                .strong()
                .color(TEAL),
        );
        ui.label(
            RichText::new(format!("{}  ·  {}", app.adapter_name, app.backend_label))
                .size(font::CAPTION)
                .color(TEXT_MUTED),
        );
        ui.add_space(4.0);
        ui.label(RichText::new("│").size(font::CAPTION).color(BORDER_STRONG));
        ui.add_space(4.0);
        if let Some(index) = app.selected_sphere
            && let Some(sphere) = app.scene.spheres.get(index)
        {
            ui.label(
                RichText::new(format!(
                    "已选 #{index} {}  ·  球心 ({:.1}, {:.1}, {:.1})  ·  半径 {:.2}",
                    sphere.material.label(),
                    sphere.center.x,
                    sphere.center.y,
                    sphere.center.z,
                    sphere.radius
                ))
                .size(font::CAPTION)
                .color(ACCENT_BRIGHT),
            );
        } else {
            ui.label(
                RichText::new("未选择球体")
                    .size(font::CAPTION)
                    .color(TEXT_DIM),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(14.0);
            ui.label(
                RichText::new(
                    "中键 环顾  ·  Shift+中键 平移  ·  滚轮/Ctrl+中键 推拉  ·  WASD 飞行  ·  H 帮助",
                )
                .size(font::CAPTION)
                .color(TEXT_DIM),
            );
        });
    });
}
