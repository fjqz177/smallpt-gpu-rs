//! 右侧栏：渲染控制、路径追踪器、分辨率、显示与色调映射、统计、相机与高级选项。

use eframe::egui::{self, RichText, Ui};

use super::theme::*;
use super::widgets::{self, UiExt};
use crate::app::{Action, MAX_UI_DIMENSION, MIN_UI_DIMENSION, RESOLUTION_PRESETS, SmallptApp};
use crate::render::tonemap::ToneMap;
use crate::scene::TracingMode;

/// 画完整右侧栏，返回本帧触发的动作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("right_panel_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            render_controls(app, ui, &mut actions);
            ui.add_space(9.0);
            tracing_section(app, ui, &mut actions);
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

/// 三条路径追踪语义的切换区。之前 `tracer` 只能写在 `.scn` 头部；现在可以从界面上
/// 即时切换：设置 `scene.tracing_mode`，普通场景每次切入 smallpaint 绘画感还会同步用
/// CPU 低分辨率预采样重算并写回 `scene.smallpaint_compat_scale`，之后由统一的
/// `history.track` / `sync_after_ui` 负责上传与清空累积。这同时是体验 smallpaint
/// 绘画感 bug 的入口。
///
/// 这些按钮直接调用 `SmallptApp::set_tracing_mode`（「适配亮度」按钮调用
/// `fit_smallpaint_compat_scale`），是 UI 直接调用应用方法的显式例外，不经 `Action`。
fn tracing_section(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    widgets::section_title(ui, "路径追踪器");
    app.layout_rects.smallpaint_scene_button = None;
    app.layout_rects.smallpaint_context_button = None;
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - 2.0 * gap) / 3.0).max(56.0);
    app.layout_rects.tracing_mode_buttons.clear();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for mode in TracingMode::ALL {
            let short_label = match mode {
                TracingMode::ExplicitLights => "显式光采样",
                TracingMode::ClassicSmallpt => "原版 smallpt",
                TracingMode::SmallpaintPainterly => "smallpaint",
            };
            let available = app.scene.supports_tracing_mode(mode);
            let response = ui
                .add_enabled_ui(available, |ui| {
                    ui.add_sized(
                        [width, 27.0],
                        egui::Button::new(RichText::new(short_label).size(font::CAPTION))
                            .selected(app.scene.tracing_mode == mode),
                    )
                })
                .inner;
            let response = if available {
                response.on_hover_text(mode.description())
            } else {
                response.on_disabled_hover_text(
                    "原生 smallpaint 场景使用 0–255 材质与 0.0001 半径点光源，只适配 smallpaint 追踪器；要对比其他模式，请先载入普通 smallpt 场景。",
                )
            };
            app.layout_rects
                .tracing_mode_buttons
                .push((mode, response.rect));
            if response.clicked() {
                app.set_tracing_mode(mode);
            }
        }
    });
    if app.scene.smallpaint_native {
        widgets::hint(
            ui,
            "这是原版 smallpaint 的原生场景（0–255 材质 + 0.0001 半径点光源），只适配 smallpaint 追踪器，所以显式光采样与原版 smallpt 按钮被禁用：强行使用会让画面几乎全黑且极慢。要对比，请先选择普通 smallpt 场景。",
        );
    } else {
        widgets::hint(ui, app.scene.tracing_mode.description());
    }

    if app.scene.tracing_mode == TracingMode::SmallpaintPainterly || app.scene.smallpaint_native {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            let load_scene = ui
                .button("载入 smallpaint 原作场景")
                .on_hover_text("切到 10 球的原作场景：红色左墙、绿色右墙、蓝球、玻璃、镜面和 0.0001 半径的点光源");
            app.layout_rects.smallpaint_scene_button = Some(load_scene.rect);
            if load_scene.clicked() {
                actions.push(Action::LoadBuiltin("smallpaint"));
            }
            if app.scene.smallpaint_native {
                let display = ui
                    .button("原作显示（Gamma 1.0）")
                    .on_hover_text("smallpaint 不作色调映射，直接写 0–255；这里切到 Clamp + EV 0 + Gamma 1.0 以对齐它的观感");
                app.layout_rects.smallpaint_context_button = Some(display.rect);
                if display.clicked() {
                    app.settings.tone_map = ToneMap::Clamp;
                    app.settings.exposure_ev = 0.0;
                    app.settings.gamma = 1.0;
                }
            } else {
                let fit = ui
                    .button("适配亮度")
                    .on_hover_text("用当前场景的低分辨率 CPU 预采样重新估计亮度倍率；改过 Gamma/颜色或换种子后可再点一次");
                app.layout_rects.smallpaint_context_button = Some(fit.rect);
                if fit.clicked() {
                    app.fit_smallpaint_compat_scale();
                }
            }
        });
        if app.scene.smallpaint_native {
            widgets::hint(
                ui,
                "这是有意保留的采样 bug：两个 Halton 维度完全相关，半球样本不旋转也不归一化，还会让原版的球面求交出现假命中。不是无偏路径追踪。",
            );
        } else {
            widgets::hint(
                ui,
                "通用绘画感：保留相关 Halton、未旋转未归一化半球与假命中；普通 smallpt 场景改用朝向法线、真实巨型球求交和 1.0 漫反射倍率，并按当前场景适配亮度。",
            );
        }
    } else {
        widgets::hint(
            ui,
            "切换会改当前场景的追踪语义；普通场景切入 smallpaint 时还会同步重算亮度倍率。追踪语义或倍率变化都会从头采样，可用 Ctrl+Z 撤销。",
        );
    }
}

fn render_controls(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    widgets::section_title(ui, "渲染控制");

    let full_width = ui.available_width();
    if widgets::primary_button(ui, app.toggle_running_label(), full_width).clicked() {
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
        ui.label(
            RichText::new("目标采样数")
                .size(font::SMALL)
                .color(TEXT_MUTED),
        );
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
                    egui::Button::new(RichText::new(label).size(font::CAPTION))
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
        ui.label(RichText::new("宽").size(font::SMALL).color(TEXT_MUTED));
        ui.add(
            egui::DragValue::new(&mut app.settings.width)
                .speed(1.0)
                .range(MIN_UI_DIMENSION..=MAX_UI_DIMENSION)
                .suffix(" px"),
        );
        ui.label(RichText::new("高").size(font::SMALL).color(TEXT_MUTED));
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
    let response = egui::CollapsingHeader::new(
        RichText::new("相机")
            .size(font::EMPHASIS)
            .strong()
            .color(TEXT),
    )
    .default_open(false)
    .show(ui, |ui| {
        let camera = &mut app.scene.camera;
        ui.label(RichText::new("位置").size(font::SMALL).color(TEXT_MUTED));
        ui.vec3_row(&mut camera.origin, 0.5, -100_000.0..=100_000.0, 2);
        widgets::hint(ui, "眼睛所在的世界坐标；只改变位置，不改变朝向和镜头。");

        ui.add_space(3.0);
        ui.label(RichText::new("朝向").size(font::SMALL).color(TEXT_MUTED));
        let mut yaw = camera.yaw_degrees();
        if ui
            .add(
                egui::Slider::new(&mut yaw, -180.0..=180.0)
                    .text("偏航")
                    .suffix("°")
                    .fixed_decimals(1),
            )
            .on_hover_text("0° 沿 -Z；正数向左转")
            .changed()
        {
            camera.set_yaw_degrees(yaw);
        }
        let mut pitch = camera.pitch_degrees();
        if ui
            .add(
                egui::Slider::new(
                    &mut pitch,
                    -crate::camera::MAX_PITCH_DEGREES..=crate::camera::MAX_PITCH_DEGREES,
                )
                .text("俯仰")
                .suffix("°")
                .fixed_decimals(1),
            )
            .on_hover_text("0° 水平；正数抬头，范围 ±89°")
            .changed()
        {
            camera.set_pitch_degrees(pitch);
        }
        widgets::hint(ui, "只改变看向哪里；相机没有常驻的“注视点”参数。");

        ui.add_space(3.0);
        let mut vertical_fov = camera.vertical_fov_degrees();
        ui.add(
            egui::Slider::new(
                &mut vertical_fov,
                crate::camera::MIN_VIEW_FOV_DEGREES..=crate::camera::MAX_VIEW_FOV_DEGREES,
            )
            .text("垂直视野")
            .suffix("°")
            .fixed_decimals(1),
        )
        .on_hover_text("当前画面真实的上下张角；内部仍按原版平面缩放渲染");
        if (vertical_fov - camera.vertical_fov_degrees()).abs() > 1.0e-4 {
            camera.set_vertical_fov_degrees(vertical_fov);
        }
        let aspect = app.settings.width as f32 / app.settings.height.max(1) as f32;
        ui.label(
            RichText::new(format!(
                "水平视野 {:.1}°（当前画幅 {:.2}:1，只读）",
                camera.horizontal_fov_degrees(aspect),
                aspect
            ))
            .size(font::CAPTION)
            .color(TEXT_MUTED),
        );
        widgets::hint(
            ui,
            "显示的是实际视场角；原版旧式 45° 平面缩放会显示为 42.9°，画面保持兼容。",
        );

        ui.add_space(4.0);
        ui.label(
            RichText::new("导航偏好")
                .size(font::SMALL)
                .color(TEXT_MUTED),
        );
        ui.add(
            egui::Slider::new(&mut app.navigation.mouse_sensitivity, 0.25..=3.0)
                .text("灵敏度")
                .suffix("×")
                .fixed_decimals(2),
        )
        .on_hover_text("鼠标环顾与 Alt+中键环绕的灵敏度倍率");
        ui.add(
            egui::Slider::new(&mut app.navigation.move_speed, 0.25..=4.0)
                .text("速度")
                .suffix("×")
                .fixed_decimals(2),
        )
        .on_hover_text("WASD/QE 的移动速度倍率");
        widgets::hint(
            ui,
            "灵敏度影响鼠标环顾与显式环绕，速度影响 WASD/QE；不写入场景，也不会清空采样。",
        );

        ui.horizontal(|ui| {
            if ui.button("恢复初始视角").clicked() {
                actions.push(Action::ResetView);
            }
            if ui.button("聚焦所选").clicked() {
                actions.push(Action::FocusSelected);
            }
        });
    });
    app.layout_rects.camera_section_header = Some(response.header_response.rect);
    app.layout_rects.camera_section_open = response.openness > 0.5;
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
    widgets::hint(
        ui,
        "吞吐 = 每像素样本数 × 像素总数 ÷ 实测批次耗时（含提交与同步等待，不含界面绘制与暂停时间）。",
    );
}

fn stat_row(ui: &mut Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).size(font::SMALL).color(TEXT_MUTED));
    ui.label(RichText::new(value).size(font::SMALL).color(TEXT));
    ui.end_row();
}

fn advanced_section(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    egui::CollapsingHeader::new(RichText::new("高级").size(font::EMPHASIS).strong().color(TEXT))
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("随机种子").size(font::SMALL).color(TEXT_MUTED));
                ui.add(egui::DragValue::new(&mut app.settings.seed).speed(1.0));
                if ui.button("换一个").clicked() {
                    actions.push(Action::RerollSeed);
                }
            });
            widgets::hint(
                ui,
                "同一种子 + 场景 + 分辨率 + 相同采样数与显示设置可复现同一张图；改种子会重新采样。",
            );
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
