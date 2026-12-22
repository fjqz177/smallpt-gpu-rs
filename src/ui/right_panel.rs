//! 右侧栏：渲染控制、分辨率、色调映射、相机、统计与高级选项。

use eframe::egui::{self, RichText, Ui};

use super::theme::*;
use super::widgets::{self, UiExt};
use crate::app::{Action, MAX_UI_DIMENSION, MIN_UI_DIMENSION, RESOLUTION_PRESETS, SmallptApp};
use crate::render::tonemap::ToneMap;

/// 画完整右侧栏，返回本帧触发的动作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("right_panel_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            render_controls(app, ui, &mut actions);
            ui.add_space(9.0);
            resolution_section(app, ui);
            ui.add_space(9.0);
            display_section(app, ui);
            ui.add_space(9.0);
            statistics_section(app, ui);
            ui.add_space(9.0);
            camera_section(app, ui, &mut actions);
            ui.add_space(9.0);
            advanced_section(app, ui, &mut actions);
            ui.add_space(8.0);
        });
    actions
}

fn render_controls(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    widgets::section_title(ui, "渲染控制");

    let primary_label = if app.running {
        "暂停渲染"
    } else if app.is_complete() {
        "重新开始"
    } else {
        "继续渲染"
    };
    let full_width = ui.available_width();
    if widgets::primary_button(ui, primary_label, full_width).clicked() {
        actions.push(Action::ToggleRunning);
    }
    ui.add_space(3.0);

    let gap = ui.spacing().item_spacing.x;
    let half = ((ui.available_width() - gap) / 2.0).max(60.0);
    let can_step = !app.running && !app.is_complete();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let step_clicked = ui
            .add_enabled_ui(can_step, |ui| {
                ui.add_sized([half, 27.0], egui::Button::new("单步 +1 样本"))
            })
            .inner
            .on_hover_text("暂停时每点一次，累积 1 个新样本（空格继续）")
            .clicked();
        if step_clicked {
            actions.push(Action::StepSample);
        }
        if ui
            .add_sized([half, 27.0], egui::Button::new("重新采样 (R)"))
            .on_hover_text("清空累积，从样本 0 重新开始")
            .clicked()
        {
            actions.push(Action::ResetSamples);
        }
    });
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("目标采样数").size(12.5).color(TEXT_MUTED));
        ui.add(
            egui::DragValue::new(&mut app.target_samples)
                .speed(1.0)
                .range(0..=1_000_000)
                .suffix(" spp"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        for preset in [64_u32, 256, 1024, 0] {
            let label = if preset == 0 {
                "不限".to_owned()
            } else {
                preset.to_string()
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(label).size(11.5))
                        .selected(app.target_samples == preset),
                )
                .clicked()
            {
                app.target_samples = preset;
            }
        }
    });

    if app.target_samples > 0 {
        let ratio = (app.gpu.sample_count() as f32 / app.target_samples as f32).clamp(0.0, 1.0);
        let text = format!(
            "{} / {} spp",
            widgets::thousands(u64::from(app.gpu.sample_count())),
            widgets::thousands(u64::from(app.target_samples))
        );
        ui.add(
            egui::ProgressBar::new(ratio)
                .desired_width(ui.available_width())
                .fill(ACCENT)
                .text(text),
        );
    } else {
        widgets::hint(ui, "0 = 不设上限，持续细化；随时可以暂停或按 R 重采样。");
    }
}

fn resolution_section(app: &mut SmallptApp, ui: &mut Ui) {
    widgets::section_title(ui, "分辨率");
    let current_label = RESOLUTION_PRESETS
        .iter()
        .find(|&&(width, height, _)| width == app.settings.width && height == app.settings.height)
        .map(|preset| preset.2)
        .unwrap_or("自定义");

    egui::ComboBox::from_id_salt("resolution_preset")
        .width(ui.available_width())
        .selected_text(current_label)
        .show_ui(ui, |ui| {
            for &(width, height, label) in RESOLUTION_PRESETS {
                let selected = app.settings.width == width && app.settings.height == height;
                if ui.selectable_label(selected, label).clicked() {
                    app.settings.width = width;
                    app.settings.height = height;
                    ui.close();
                }
            }
        });

    ui.horizontal(|ui| {
        ui.label(RichText::new("宽").size(12.0).color(TEXT_MUTED));
        ui.add(
            egui::DragValue::new(&mut app.settings.width)
                .speed(1.0)
                .range(MIN_UI_DIMENSION..=MAX_UI_DIMENSION)
                .suffix(" px"),
        );
        ui.label(RichText::new("高").size(12.0).color(TEXT_MUTED));
        ui.add(
            egui::DragValue::new(&mut app.settings.height)
                .speed(1.0)
                .range(MIN_UI_DIMENSION..=MAX_UI_DIMENSION)
                .suffix(" px"),
        );
    });
    widgets::hint(ui, "修改分辨率会清空累积并重新开始采样。");
}

fn display_section(app: &mut SmallptApp, ui: &mut Ui) {
    widgets::section_title(ui, "显示与色调映射");
    egui::ComboBox::from_id_salt("tonemap_combo")
        .width(ui.available_width())
        .selected_text(app.settings.tone_map.label())
        .show_ui(ui, |ui| {
            for tone_map in ToneMap::ALL {
                ui.selectable_value(&mut app.settings.tone_map, tone_map, tone_map.label());
            }
        });
    widgets::hint(ui, app.settings.tone_map.description());
    ui.add_space(2.0);
    ui.add(
        egui::Slider::new(&mut app.settings.exposure_ev, -4.0..=4.0)
            .text("曝光")
            .suffix(" EV")
            .fixed_decimals(2),
    );
    ui.add(
        egui::Slider::new(&mut app.settings.gamma, 1.0..=3.5)
            .text("Gamma")
            .fixed_decimals(2)
            .step_by(0.01),
    );
    widgets::hint(ui, "仅影响显示，即时生效，不会丢掉已经累积的样本。");
}

fn camera_section(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    egui::CollapsingHeader::new(RichText::new("相机").size(14.0).strong().color(TEXT))
        .default_open(false)
        .show(ui, |ui| {
            ui.label(RichText::new("位置").size(12.0).color(TEXT_MUTED));
            ui.vec3_row(&mut app.scene.camera.origin, 0.5, -100_000.0..=100_000.0, 2);
            ui.label(RichText::new("注视点").size(12.0).color(TEXT_MUTED));
            ui.vec3_row(&mut app.scene.camera.target, 0.5, -100_000.0..=100_000.0, 2);
            ui.add(
                egui::Slider::new(&mut app.scene.camera.fov_degrees, 15.0..=100.0)
                    .text("视野 FOV")
                    .suffix("°")
                    .fixed_decimals(1),
            );
            widgets::hint(ui, "原版默认 45°；数值越大，画面越广。");
            ui.horizontal(|ui| {
                if ui.button("恢复初始视角").clicked() {
                    actions.push(Action::ResetView);
                }
                if ui.button("聚焦所选").clicked() {
                    actions.push(Action::FocusSelected);
                }
            });
        });
}

fn statistics_section(app: &SmallptApp, ui: &mut Ui) {
    widgets::section_title(ui, "渲染统计");
    let samples = app.gpu.sample_count();
    let (width, height) = app.gpu.size();
    let pixels = u64::from(width) * u64::from(height);

    egui::Grid::new("stats_grid")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            stat_row(
                ui,
                "累计样本",
                &format!("{} spp", widgets::thousands(u64::from(samples))),
            );
            stat_row(ui, "累计耗时", &widgets::format_duration(app.render_time));
            stat_row(
                ui,
                "平均吞吐",
                &widgets::format_throughput(samples, pixels, app.render_time),
            );
            let last_batch = if app.last_batch_ms > 0.0 {
                format!(
                    "{} spp · {:.2} ms",
                    app.last_batch_samples, app.last_batch_ms
                )
            } else {
                "—".to_owned()
            };
            stat_row(ui, "上一批", &last_batch);
            stat_row(
                ui,
                "输出像素",
                &format!("{} × {} · {}", width, height, widgets::thousands(pixels)),
            );
        });
    widgets::hint(ui, "吞吐 = 每像素样本数 × 像素总数 ÷ GPU 渲染耗时。");
}

fn stat_row(ui: &mut Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).size(12.0).color(TEXT_MUTED));
    ui.label(RichText::new(value).size(12.0).color(TEXT));
    ui.end_row();
}

fn advanced_section(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    egui::CollapsingHeader::new(RichText::new("高级").size(14.0).strong().color(TEXT))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("随机种子").size(12.0).color(TEXT_MUTED));
                ui.add(egui::DragValue::new(&mut app.settings.seed).speed(1.0));
                if ui.button("换一个").clicked() {
                    actions.push(Action::RerollSeed);
                }
            });
            widgets::hint(ui, "同一种子 + 场景 + 分辨率可复现同一张图；改种子会重新采样。");
            ui.add(
                egui::Slider::new(&mut app.settings.frame_budget_ms, 4.0..=33.0)
                    .text("帧预算")
                    .suffix(" ms")
                    .fixed_decimals(1),
            );
            widgets::hint(
                ui,
                "自适应批处理让每帧的 GPU 时间贴近这个预算，在界面跟手与采样速度之间折中。",
            );
            ui.add_space(2.0);
            widgets::hint(
                ui,
                "GPU 管线：accumulate（路径追踪 + 累积）→ present（平均 + 色调映射），两者共用一份绑定资源。",
            );
        });
}
