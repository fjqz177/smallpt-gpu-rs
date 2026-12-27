//! 左侧栏：「场景」与对象页（按钮显示「球 N · 面 M」）两个页签。
//!
//! 把「换场景」和「改球体」分成两个页签，是为了在有限的侧栏高度里给
//! 球体列表和属性编辑器留出足够空间；在画面中点击球体时会自动切到对象页。

use eframe::egui::{self, RichText, Sense, TextEdit, Ui, Vec2};

use super::theme::*;
use super::widgets::{self, UiExt};
use crate::app::{Action, LeftTab, SceneSource, SmallptApp};
use crate::math::Vec3;
use crate::scene::Material;
use crate::scene::library::{BUILTIN_SCENES, find_builtin};

/// 画完整左侧栏，返回本帧触发的动作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) -> Vec<Action> {
    let mut actions = Vec::new();
    tabs(app, ui);
    ui.add_space(4.0);
    match app.left_tab {
        LeftTab::Scene => scene_tab(app, ui, &mut actions),
        LeftTab::Objects => objects_tab(app, ui, &mut actions),
    }
    actions
}

fn tabs(app: &mut SmallptApp, ui: &mut Ui) {
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - gap) / 2.0).max(60.0);
    let objects_label = format!(
        "球 {} · 面 {}",
        app.scene.spheres.len(),
        app.scene.quads.len()
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (tab, label) in [
            (LeftTab::Scene, "场景".to_owned()),
            (LeftTab::Objects, objects_label),
        ] {
            let selected = app.left_tab == tab;
            let button = egui::Button::new(RichText::new(label).size(font::BODY).strong())
                .selected(selected);
            let response = ui.add_sized([width, 30.0], button);
            if tab == LeftTab::Scene {
                app.layout_rects.scene_tab_button = Some(response.rect);
            }
            if response.clicked() {
                app.left_tab = tab;
            }
        }
    });
}

// ============================================================================
// 场景页签
// ============================================================================

fn scene_tab(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    // 场景从 6 个扩到 18 个（6 个 SmallptGPU + 9 个 extraScenes + smallpt 原版 + smallpaint + Quad 示例）后，卡片列表变长；用滚动区保证
    // 小窗口里也能看到底部说明。和 objects_tab 一样，外层滚动包住整页内容。
    egui::ScrollArea::vertical()
        .id_salt("scene_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| scene_tab_contents(app, ui, actions));
}

fn scene_tab_contents(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    widgets::section_title(ui, "当前场景");
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(&app.scene_title)
                .size(font::TITLE)
                .strong()
                .color(TEXT),
        );
        if app.is_modified() {
            widgets::pill(ui, "已修改", ACCENT);
        }
    });
    ui.label(
        RichText::new(&app.scene_blurb)
            .size(font::SMALL)
            .color(TEXT_MUTED),
    );
    if let SceneSource::Builtin(id) = &app.scene_source
        && let Some(entry) = find_builtin(id)
    {
        ui.add_space(3.0);
        let color = if entry.origin.is_beason() {
            ACCENT
        } else {
            BLUE
        };
        widgets::pill(ui, entry.origin.label(), color);
    }
    ui.add_space(5.0);
    scene_stats(app, ui);
    ui.add_space(9.0);

    widgets::section_title(ui, "切换内置场景");
    let gap = ui.spacing().item_spacing.x;
    let cell_width = ((ui.available_width() - gap) / 2.0).max(80.0);
    // 每帧重置：ScrollArea::show 会布局全部卡片（包括被裁剪的），这里记录全部已布局项，
    // 不保证只含视口内可见的卡片。
    app.layout_rects.scene_cards.clear();
    for chunk in BUILTIN_SCENES.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for entry in chunk {
                let selected = matches!(
                    &app.scene_source,
                    SceneSource::Builtin(id) if *id == entry.id
                );
                let button = egui::Button::new(RichText::new(entry.short_title).size(font::SMALL))
                    .selected(selected);
                // on_hover_ui 的闭包只在真的悬停时才排版；on_hover_text(format!(..))
                // 则每帧都先把字符串拼出来。
                let response = ui.add_sized([cell_width, 30.0], button).on_hover_ui(|ui| {
                    ui.set_max_width(320.0);
                    ui.label(RichText::new(entry.title).strong());
                    ui.label(
                        RichText::new(entry.origin.label())
                            .size(font::CAPTION)
                            .color(if entry.origin.is_beason() {
                                ACCENT
                            } else {
                                BLUE
                            }),
                    );
                    ui.label(RichText::new(entry.blurb).color(TEXT_MUTED));
                });
                app.layout_rects.scene_cards.push((entry.id, response.rect));
                if response.clicked() {
                    actions.push(Action::LoadBuiltin(entry.id));
                }
            }
        });
    }

    if let SceneSource::File(path) = &app.scene_source {
        ui.add_space(4.0);
        widgets::pill(ui, "外部 .scn 文件", BLUE);
        widgets::hint(ui, &path.display().to_string());
    }

    ui.add_space(9.0);
    if ui
        .add_sized(
            [ui.available_width(), 30.0],
            egui::Button::new("打开 .scn 文件…"),
        )
        .clicked()
    {
        actions.push(Action::RequestOpenScene);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let width = ((ui.available_width() - gap) / 2.0).max(60.0);
        let restore = ui
            .add_enabled_ui(app.is_modified(), |ui| {
                ui.add_sized([width, 27.0], egui::Button::new("还原场景"))
            })
            .inner
            .clicked();
        if restore {
            actions.push(Action::RestoreScene);
        }
        let reset_view = ui
            .add_enabled_ui(app.is_modified(), |ui| {
                ui.add_sized([width, 27.0], egui::Button::new("恢复初始视角"))
            })
            .inner
            .clicked();
        if reset_view {
            actions.push(Action::ResetView);
        }
    });

    ui.add_space(10.0);
    widgets::card(ui, |ui| {
        ui.label(
            RichText::new("关于这些场景")
                .size(font::SMALL)
                .strong()
                .color(TEXT),
        );
        ui.add_space(2.0);
        widgets::hint(
            ui,
            "来源分五组：6 个来自 David Bucciarelli 的 SmallptGPU v1.6 / SmallptGPU2 v2.0 分发包（Kevin 主页 Ports 栏链接的社区 OpenCL 移植，不是 Kevin 本人的声明）；9 个归入 Kevin Beason extraScenes 分组：8 个来自 extraScenes.txt 的声明（含 vista 的声明原版对照），另 1 个 vista 是按作者站点参考图重建的 22 球版；「smallpt 原版」才是 Kevin smallpt.cpp 自带的原始康奈尔盒；smallpaint 是 Károly Zsolnai-Fehér 的绘画感 bug 教学场景（MITNC-1.0）；最后的「平面康奈尔」是本项目用有限面积 Quad 拼出的原创示例。旧场景仍只有球体（墙、地板和天花板都是巨型球面）；Quad 目前只参与渲染，对象编辑器仍只支持球体。切换内置场景会重置编辑历史与采样。",
        );
    });
}

fn scene_stats(app: &SmallptApp, ui: &mut Ui) {
    let lights = app.scene.emissive_count();
    ui.horizontal(|ui| {
        widgets::pill(ui, &format!("{} 个球体", app.scene.spheres.len()), TEXT);
        if !app.scene.quads.is_empty() {
            widgets::pill(ui, &format!("{} 个 Quad", app.scene.quads.len()), BLUE);
        }
        widgets::pill(ui, &format!("{lights} 个光源"), ACCENT);
    });
    ui.horizontal(|ui| {
        widgets::pill(
            ui,
            app.scene.tracing_mode.label(),
            if app.scene.tracing_mode == crate::scene::TracingMode::SmallpaintPainterly {
                ACCENT
            } else {
                BLUE
            },
        );
    });
    ui.horizontal(|ui| {
        for material in Material::ALL {
            let spheres = app
                .scene
                .spheres
                .iter()
                .filter(|sphere| sphere.material == material)
                .count();
            let quads = app
                .scene
                .quads
                .iter()
                .filter(|quad| quad.material == material)
                .count();
            let count = spheres + quads;
            if count > 0 {
                widgets::pill(
                    ui,
                    &format!("{} {count}", material.label()),
                    material_color(material),
                );
            }
        }
    });
}

// ============================================================================
// 对象页签（按钮显示「球 N · 面 M」）
// ============================================================================

fn objects_tab(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    // 球体编辑器内容较多：外层滚动保证「微调步长」与快捷键提示在小窗口里也够得着；
    // 内层（球体列表）是独立的滚动区，滚轮会先滚列表，到头后再滚外层。
    egui::ScrollArea::vertical()
        .id_salt("objects_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| objects_tab_contents(app, ui, actions));
}

fn objects_tab_contents(app: &mut SmallptApp, ui: &mut Ui, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add(
            TextEdit::singleline(&mut app.sphere_filter)
                .hint_text("筛选：编号或材质，如 7、镜面")
                .desired_width(f32::INFINITY),
        );
        if !app.sphere_filter.is_empty() && ui.small_button("清除").clicked() {
            app.sphere_filter.clear();
        }
    });
    widgets::hint(
        ui,
        "在列表或画面中点击可选中球体；[ / ] 前后切换。Quad 暂不在列表中显示，也不可编辑。",
    );
    ui.add_space(3.0);

    let needle = app.sphere_filter.trim().to_lowercase();
    let filtered: Vec<usize> = app
        .scene
        .spheres
        .iter()
        .enumerate()
        .filter(|(index, sphere)| {
            needle.is_empty()
                || index.to_string().contains(&needle)
                || sphere.material.label().to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect();

    let selected_now = app.selected_sphere;
    let mut reveal = app.reveal_selected;
    let mut clicked_row: Option<usize> = None;
    {
        let spheres = &app.scene.spheres;
        let filtered_ref = &filtered;
        egui::ScrollArea::vertical()
            .id_salt("sphere_list")
            .max_height(160.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filtered_ref.is_empty() {
                    ui.label(
                        RichText::new("没有符合筛选条件的球体")
                            .size(font::SMALL)
                            .color(TEXT_MUTED),
                    );
                    return;
                }
                for &index in filtered_ref {
                    let sphere = &spheres[index];
                    let selected = selected_now == Some(index);
                    let dot_color = if sphere.is_emissive() {
                        ACCENT
                    } else {
                        material_color(sphere.material)
                    };
                    let response = ui
                        .horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 3.0, dot_color);
                            ui.selectable_label(
                                selected,
                                RichText::new(format!(
                                    "#{index}  {}  ·  r {:.2}",
                                    sphere.material.label(),
                                    sphere.radius
                                ))
                                .size(font::SMALL)
                                .color(if selected {
                                    ACCENT_BRIGHT
                                } else {
                                    TEXT
                                }),
                            )
                            .on_hover_ui(|ui| {
                                ui.set_max_width(320.0);
                                ui.label(format!(
                                    "球心 ({:.2}, {:.2}, {:.2}){}",
                                    sphere.center.x,
                                    sphere.center.y,
                                    sphere.center.z,
                                    if sphere.is_emissive() {
                                        "  ·  发光"
                                    } else {
                                        ""
                                    }
                                ));
                                ui.label(
                                    RichText::new(sphere.material.description()).color(TEXT_MUTED),
                                );
                            })
                        })
                        .inner;
                    if reveal && selected {
                        response.scroll_to_me(Some(egui::Align::Center));
                        reveal = false;
                    }
                    if response.clicked() {
                        clicked_row = Some(index);
                    }
                }
            });
    }
    if let Some(index) = clicked_row {
        app.selected_sphere = Some(index);
    }
    app.reveal_selected = false;

    ui.add_space(6.0);
    widgets::section_title(ui, "选中球体");
    let Some(index) = app.selected_sphere else {
        widgets::card(ui, |ui| {
            ui.label(
                RichText::new("还没有选中球体")
                    .size(font::BODY)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(2.0);
            widgets::hint(
                ui,
                "在列表里点一个球，或者直接在画面里左键点击球体——选中的球会在画面上出现一个琥珀色瞄准圈。",
            );
        });
        return;
    };
    if index >= app.scene.spheres.len() {
        app.selected_sphere = None;
        return;
    }
    let original_sphere = app.pristine.spheres.get(index).cloned();
    let sphere = &mut app.scene.spheres[index];

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("球体 #{index}"))
                .size(font::EMPHASIS)
                .strong()
                .color(TEXT),
        );
        widgets::pill(ui, sphere.material.label(), material_color(sphere.material));
        if sphere.is_emissive() {
            widgets::pill(ui, "光源", ACCENT);
        }
    });
    ui.add_space(2.0);

    // ---------- 材质 ----------
    ui.label(RichText::new("材质").size(font::SMALL).color(TEXT_MUTED));
    ui.horizontal(|ui| {
        for material in Material::ALL {
            let selected = sphere.material == material;
            if ui
                .add(
                    egui::Button::new(RichText::new(material.label()).size(font::SMALL))
                        .selected(selected),
                )
                .on_hover_text(material.description())
                .clicked()
            {
                sphere.material = material;
            }
        }
    });
    widgets::hint(ui, sphere.material.description());
    ui.add_space(5.0);

    // ---------- 半径与球心 ----------
    ui.horizontal(|ui| {
        ui.label(RichText::new("半径").size(font::SMALL).color(TEXT_MUTED));
        ui.add(
            egui::DragValue::new(&mut sphere.radius)
                .speed(0.1)
                .range(0.01..=100_000.0)
                .max_decimals(2),
        );
    });
    ui.label(RichText::new("球心").size(font::SMALL).color(TEXT_MUTED));
    ui.vec3_row(&mut sphere.center, 0.5, -100_000.0..=100_000.0, 2);
    ui.add_space(5.0);

    // ---------- 颜色 ----------
    ui.label(
        RichText::new("颜色（反照率 / 染色）")
            .size(font::SMALL)
            .color(TEXT_MUTED),
    );
    let mut rgb = sphere.color.to_array();
    ui.horizontal(|ui| {
        if ui.color_edit_button_rgb(&mut rgb).changed() {
            sphere.color = Vec3::from_array(rgb);
        }
        ui.label(
            RichText::new(format!(
                "R {:.2}   G {:.2}   B {:.2}",
                rgb[0], rgb[1], rgb[2]
            ))
            .size(font::CAPTION)
            .color(TEXT_MUTED),
        );
    });
    ui.add_space(5.0);

    // ---------- 自发光 ----------
    ui.label(
        RichText::new("自发光（0 = 不发光）")
            .size(font::SMALL)
            .color(TEXT_MUTED),
    );
    ui.vec3_row(&mut sphere.emission, 0.2, 0.0..=100.0, 2);
    let emissive = sphere.is_emissive();
    ui.horizontal(|ui| {
        if emissive {
            if ui.small_button("熄灭").clicked() {
                sphere.emission = Vec3::ZERO;
            }
            ui.label(
                RichText::new("这个球体同时是一盏灯")
                    .size(font::CAPTION)
                    .color(ACCENT),
            );
        } else if ui.small_button("设为白光 12").clicked() {
            sphere.emission = Vec3::splat(12.0);
        }
    });
    ui.add_space(5.0);
    ui.separator();
    ui.add_space(3.0);

    // ---------- 快捷操作与微调步长 ----------
    ui.horizontal(|ui| {
        if ui.button("聚焦选中 (F)").clicked() {
            actions.push(Action::FocusSelected);
        }
        let changed = original_sphere
            .as_ref()
            .is_some_and(|original| original != sphere);
        if ui
            .add_enabled(changed, egui::Button::new("恢复此球"))
            .on_hover_text("把这个球恢复成场景刚加载时的参数，不影响其他球体")
            .clicked()
            && let Some(original) = original_sphere
        {
            *sphere = original;
        }
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("微调步长")
                .size(font::SMALL)
                .color(TEXT_MUTED),
        );
        ui.add(
            egui::DragValue::new(&mut app.nudge_step)
                .speed(0.05)
                .range(0.05..=50.0)
                .max_decimals(2),
        );
    });
    widgets::hint(ui, "Shift + 方向键：在画面平面内移动所选球体");
    widgets::hint(ui, "Shift + PgUp / PgDn：沿世界 Y 轴上下移动");
}
