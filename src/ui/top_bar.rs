//! 顶部栏：品牌标识、中文菜单、撤销/重做与实时渲染状态。

use eframe::egui::{self, Align2, CornerRadius, FontId, RichText, Sense, Ui, Vec2};

use super::state_color;
use super::theme::*;
use super::widgets::{pill, thousands};
use crate::app::{Action, SceneSource, SmallptApp};
use crate::scene::BUILTIN_SCENES;

/// 画顶部栏并返回本帧菜单触发的一批动作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) -> Vec<Action> {
    let mut actions = Vec::new();

    ui.horizontal_centered(|ui| {
        // ---------- 品牌区 ----------
        let (mark_rect, mark_response) =
            ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
        ui.painter()
            .rect_filled(mark_rect, CornerRadius::same(8), ACCENT);
        ui.painter().text(
            mark_rect.center(),
            Align2::CENTER_CENTER,
            "S",
            FontId::new(18.0, egui::FontFamily::Proportional),
            BG_DEEP,
        );
        mark_response.on_hover_text("Smallpt GPU · Rust 路径追踪实验室");

        ui.add_space(2.0);
        ui.label(RichText::new("Smallpt GPU").size(17.0).strong().color(TEXT));
        pill(ui, "RUST", ACCENT);
        ui.label(RichText::new("路径追踪实验室").size(12.0).color(TEXT_MUTED));
        ui.add_space(12.0);

        // ---------- 菜单栏 ----------
        egui::MenuBar::new().ui(ui, |ui| {
            file_menu(app, ui, &mut actions);
            scene_menu(app, ui, &mut actions);
            render_menu(app, ui, &mut actions);
            view_menu(app, ui, &mut actions);
            help_menu(ui, &mut actions);
        });

        // ---------- 右侧状态与撤销 ----------
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // 右对齐子布局会延伸到 Panel 右侧内边距之外，用一段留白把内容推回内容区。
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(14.0);
            let state_text = format!(
                "● {}  ·  {} spp",
                app.state_label(),
                thousands(u64::from(app.gpu.sample_count()))
            );
            pill(ui, &state_text, state_color(app));
            ui.add_space(8.0);
            if ui
                .add_enabled(app.history.can_redo(), egui::Button::new("重做"))
                .on_hover_text("重做上一步被撤销的编辑（Ctrl+Y）")
                .clicked()
            {
                actions.push(Action::Redo);
            }
            ui.add_space(6.0);
            if ui
                .add_enabled(app.history.can_undo(), egui::Button::new("撤销"))
                .on_hover_text("撤销上一步场景编辑（Ctrl+Z）")
                .clicked()
            {
                actions.push(Action::Undo);
            }
        });
    });

    actions
}

fn file_menu(app: &SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    let _ = app;
    ui.menu_button("文件", |ui| {
        if ui
            .add(egui::Button::new("打开 .scn 文件…").shortcut_text("Ctrl+O"))
            .clicked()
        {
            actions.push(Action::RequestOpenScene);
            ui.close();
        }
        if ui
            .add(egui::Button::new("保存 PNG…").shortcut_text("Ctrl+S"))
            .clicked()
        {
            actions.push(Action::RequestSavePng);
            ui.close();
        }
        ui.separator();
        if ui
            .add(egui::Button::new("退出").shortcut_text("Ctrl+Q"))
            .clicked()
        {
            actions.push(Action::Quit);
            ui.close();
        }
    });
}

fn scene_menu(app: &SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    ui.menu_button("场景", |ui| {
        let current = match &app.scene_source {
            SceneSource::Builtin(id) => Some(*id),
            SceneSource::File(_) => None,
        };
        for entry in &BUILTIN_SCENES {
            let selected = current == Some(entry.id);
            let marker = if selected { "●" } else { "○" };
            if ui
                .add(egui::Button::new(format!("{marker} {}", entry.title)).selected(selected))
                .clicked()
            {
                actions.push(Action::LoadBuiltin(entry.id));
                ui.close();
            }
        }
        ui.separator();
        if ui
            .add_enabled(
                app.is_modified(),
                egui::Button::new("还原场景（撤销全部修改）"),
            )
            .clicked()
        {
            actions.push(Action::RestoreScene);
            ui.close();
        }
        if ui
            .add_enabled(
                app.is_modified(),
                egui::Button::new("恢复初始视角").shortcut_text("Home"),
            )
            .clicked()
        {
            actions.push(Action::ResetView);
            ui.close();
        }
    });
}

fn render_menu(app: &SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    ui.menu_button("渲染", |ui| {
        let toggle_label = if app.running {
            "暂停渲染"
        } else if app.is_complete() {
            "重新开始"
        } else {
            "继续渲染"
        };
        if ui
            .add(egui::Button::new(toggle_label).shortcut_text("Space"))
            .clicked()
        {
            actions.push(Action::ToggleRunning);
            ui.close();
        }
        let can_step = !app.running && !app.is_complete();
        if ui
            .add_enabled(can_step, egui::Button::new("单步 +1 样本"))
            .clicked()
        {
            actions.push(Action::StepSample);
            ui.close();
        }
        if ui
            .add(egui::Button::new("重新开始采样").shortcut_text("R"))
            .clicked()
        {
            actions.push(Action::ResetSamples);
            ui.close();
        }
        ui.separator();
        if ui
            .add(egui::Button::new("CPU 参考对照（低分辨率快照）").shortcut_text("C"))
            .clicked()
        {
            actions.push(Action::OpenCpuPreview);
            ui.close();
        }
        if ui.button("换一组随机种子").clicked() {
            actions.push(Action::RerollSeed);
            ui.close();
        }
    });
}

fn view_menu(app: &SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    ui.menu_button("视图", |ui| {
        let label = if app.focus_mode {
            "● 专注模式（隐藏左右侧栏）"
        } else {
            "○ 专注模式（隐藏左右侧栏）"
        };
        if ui
            .add(egui::Button::new(label).shortcut_text("Ctrl+B"))
            .clicked()
        {
            actions.push(Action::ToggleFocusMode);
            ui.close();
        }
    });
}

fn help_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    ui.menu_button("帮助", |ui| {
        if ui
            .add(egui::Button::new("快捷键与操作").shortcut_text("H"))
            .clicked()
        {
            actions.push(Action::OpenHelp);
            ui.close();
        }
        if ui.button("关于 SmallptGPU · Rust").clicked() {
            actions.push(Action::OpenAbout);
            ui.close();
        }
        ui.separator();
        if ui
            .add(egui::Button::new("运行日志…").shortcut_text("F12"))
            .clicked()
        {
            actions.push(Action::OpenLog);
            ui.close();
        }
    });
}
