//! 中央视口：显示 GPU 渲染出的纹理，并承载鼠标交互（选球、环绕、平移、推拉）。
//!
//! 这里没有使用 `egui::Image` 控件，而是自己按「等比缩放、居中」算出图片矩形，
//! 再用 `Painter::image` 直接贴上去——这样鼠标坐标 ↔ 渲染像素坐标的换算完全可控，
//! 画面上的 HUD 小标签与选中球体的瞄准圈也可以画在同一个坐标空间里。

use eframe::egui::{
    self, Color32, CursorIcon, PointerButton, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2,
};

use super::theme::*;
use super::widgets::{self, paint_chip};
use crate::app::{Action, LeftTab, SmallptApp, ToastTone};
use crate::camera::Camera;
use crate::render::cpu::intersect_scene;
use crate::scene::Scene;

/// Blender 风格环绕：每个逻辑点的偏航/俯仰弧度。
const ORBIT_RADIANS_PER_POINT: f32 = 0.0075;
/// Ctrl + 中键拖拽缩放：每个逻辑点的指数缩放倍率。
const DRAG_ZOOM_PER_POINT: f32 = 0.008;
/// 滚轮缩放：每个逻辑点滚动量的指数缩放倍率（一个滚轮格约 40 点 → 约 18%）。
const WHEEL_ZOOM_PER_POINT: f32 = 0.005;

/// 把一次中键拖拽的屏幕位移映射为环绕方向。
///
/// egui 的 y 轴向下：`drag_delta.y < 0` 表示向上拖。向上拖应抬高视线（相机绕注视点
/// 向下走），所以俯仰与水平一样对屏幕位移取负；只翻转垂直分量，不改左右手感。
fn orbit_from_drag(camera: &mut Camera, drag_delta: Vec2) {
    camera.orbit(
        -drag_delta.x * ORBIT_RADIANS_PER_POINT,
        -drag_delta.y * ORBIT_RADIANS_PER_POINT,
    );
}

/// 一次中键导航的起始快照：右键取消时用它恢复整个相机。
#[derive(Clone)]
struct NavigationDrag {
    start_camera: Camera,
    cancelled: bool,
}

/// 一次连续滚轮 / 缩放手势使用的固定锚点。
///
/// `camera` 用来判断锚点是否仍对应当前视图：只要其他操作动过相机，下一次缩放
/// 就会从新的画面中心命中重新取锚点。`anchor` 本身始终留在世界空间里，不随
/// 「此刻最近命中的表面」改变。
#[derive(Clone, Debug)]
struct ViewportZoom {
    camera: Camera,
    anchor: crate::math::Vec3,
}

/// 以当前视图中心为锚点做一步缩放，并把锚点保存在 `state` 里供连续滚动复用。
///
/// 只在相机未变时复用锚点。这样缩出封闭房间后向内滚仍以房间内的原锚点为准，
/// 不会把前墙外表面误当成新的缩放中心；环绕、平移、键盘飞行或撤销改变相机后，
/// 下一次缩放会按新的视图中心重新取景深。
fn zoom_at_view_center(
    scene: &mut Scene,
    width: u32,
    height: u32,
    factor: f32,
    state: &mut Option<ViewportZoom>,
) -> bool {
    if !factor.is_finite() || factor <= 0.0 {
        return false;
    }
    let before = scene.camera.clone();
    let anchor = match state {
        Some(saved) if saved.camera == before => saved.anchor,
        _ => {
            let depth = view_focus_distance(scene, width, height);
            before.origin + before.axes().forward * depth
        }
    };
    scene.camera.zoom_about_anchor(factor, anchor);
    if scene.camera == before {
        return false;
    }
    *state = Some(ViewportZoom {
        camera: scene.camera.clone(),
        anchor,
    });
    true
}

/// 画中央视口并处理其上的鼠标操作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) -> Vec<Action> {
    let mut actions = Vec::new();
    let ctx = ui.ctx().clone();
    let area = ui.available_rect_before_wrap();
    let _background = ui.allocate_rect(area, Sense::hover());

    let (width, height) = app.gpu.size();
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, BG_DEEP);

    // ---------- 等比缩放、居中的图片矩形 ----------
    let padding = if app.focus_mode { 24.0 } else { 20.0 };
    let available = Vec2::new(
        (area.width() - padding * 2.0).max(32.0),
        (area.height() - padding * 2.0).max(32.0),
    );
    let scale = (available.x / width as f32).min(available.y / height as f32);
    let image_size = Vec2::new(
        (width as f32 * scale).floor().max(16.0),
        (height as f32 * scale).floor().max(16.0),
    );
    let image_rect = Rect::from_center_size(area.center(), image_size);
    // 记下这一帧的图片矩形：自动验收脚本靠它在下一帧把像素坐标换成点击位置。
    app.layout_rects.viewport_image = Some(image_rect);

    // 一层柔和的深色投影 + 图片本体 + 细边框。
    painter.rect_filled(
        image_rect.expand(10.0),
        egui::CornerRadius::same(14),
        Color32::from_rgba_unmultiplied(0, 0, 0, 110),
    );
    painter.image(
        app.texture_id,
        image_rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.rect_stroke(
        image_rect,
        egui::CornerRadius::ZERO,
        Stroke::new(1.0, BORDER_STRONG),
        StrokeKind::Outside,
    );

    // ---------- 鼠标交互：Blender 风格导航 ----------
    //
    // 中键拖动 = 环绕；Shift + 中键 = 平移；Ctrl + 中键 = 缩放；滚轮 = 缩放。
    // 中键拖拽过程中按右键可取消本次导航（回到开始拖拽前的相机），这是 Blender
    // 模态导航里很顺手的习惯。左键单击仍然是拾取球体，右键单击打开上下文菜单。
    let image_response = ui.interact(
        image_rect,
        ui.scope_id().with("render_viewport"),
        Sense::click_and_drag(),
    );
    let drag_delta = image_response.drag_delta();
    let drag_state_id = ui.scope_id().with("viewport_navigation_drag");
    let suppress_menu_id = ui.scope_id().with("viewport_suppress_context_menu");
    let zoom_state_id = ui.scope_id().with("viewport_zoom_anchor");
    let mut zoom_state = ui.data(|data| data.get_temp::<ViewportZoom>(zoom_state_id));
    let mut zoom_state_dirty = false;
    let middle_down = ui.input(|i| i.pointer.button_down(PointerButton::Middle));

    if image_response.drag_started_by(PointerButton::Middle) {
        ui.data_mut(|data| {
            data.insert_temp(
                drag_state_id,
                NavigationDrag {
                    start_camera: app.scene.camera.clone(),
                    cancelled: false,
                },
            );
        });
    }

    if image_response.dragged_by(PointerButton::Middle) {
        let mut drag = ui
            .data_mut(|data| data.get_temp::<NavigationDrag>(drag_state_id))
            .unwrap_or(NavigationDrag {
                start_camera: app.scene.camera.clone(),
                cancelled: false,
            });
        let cancel_requested = ui.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
        if cancel_requested {
            app.scene.camera = drag.start_camera.clone();
            drag.cancelled = true;
            ui.data_mut(|data| data.insert_temp(drag_state_id, drag));
            // 取消手势时按下的右键不能被松开时误判成「打开上下文菜单」的点击。
            ui.data_mut(|data| data.insert_temp(suppress_menu_id, true));
            ctx.request_repaint();
        } else if !drag.cancelled && drag_delta != Vec2::ZERO {
            let (shift_held, ctrl_held) = ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
            if shift_held {
                // 平移：画面跟着鼠标走。一个逻辑点对应的世界距离由渲染用的同一套
                // 视场约定（fov 弧度直接当作成像平面缩放）与当前视图深度换算，保证 1:1 跟手。
                let depth = view_focus_distance(&app.scene, width, height);
                let units_per_point = app.scene.camera.fov_degrees.to_radians() * depth
                    / image_rect.height().max(1.0);
                app.scene.camera.pan(
                    -drag_delta.x * units_per_point,
                    drag_delta.y * units_per_point,
                );
            } else if ctrl_held {
                // 向上拖 = 推近；向下拖 = 拉远。
                zoom_state_dirty |= zoom_at_view_center(
                    &mut app.scene,
                    width,
                    height,
                    (drag_delta.y * DRAG_ZOOM_PER_POINT).exp(),
                    &mut zoom_state,
                );
            } else {
                // 环绕：向右拖 → 视线向右转；向上拖 → 视线抬高（垂直方向与屏幕 y 相反）。
                orbit_from_drag(&mut app.scene.camera, drag_delta);
            }
            ui.data_mut(|data| data.insert_temp(drag_state_id, drag));
            ctx.request_repaint();
        }
    } else if image_response.drag_stopped_by(PointerButton::Middle) {
        ui.data_mut(|data| data.remove::<NavigationDrag>(drag_state_id));
    }

    if image_response.hovered() {
        let (scroll, zoom_delta, shift_held) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift));
        let mut changed = false;
        if (zoom_delta - 1.0).abs() > 1.0e-4 {
            // egui 会把 Ctrl + 滚轮 / 触控板捏合折算成 zoom_delta，也当作相机缩放。
            zoom_state_dirty |= zoom_at_view_center(
                &mut app.scene,
                width,
                height,
                1.0 / zoom_delta,
                &mut zoom_state,
            );
            changed = true;
        }
        if shift_held {
            // Blender：Shift + 滚轮竖直平移（egui 会把 Shift+滚轮折算到 x 分量）。
            let vertical = if scroll.x.abs() > 0.01 {
                scroll.x
            } else {
                scroll.y
            };
            if vertical.abs() > 0.01 {
                let depth = view_focus_distance(&app.scene, width, height);
                let units_per_point = app.scene.camera.fov_degrees.to_radians() * depth
                    / image_rect.height().max(1.0);
                app.scene.camera.pan(0.0, vertical * units_per_point);
                changed = true;
            }
        } else if scroll.y.abs() > 0.01 {
            // Blender 默认以视图中心（我们的注视点）为缩放中心，而不是鼠标位置。
            zoom_state_dirty |= zoom_at_view_center(
                &mut app.scene,
                width,
                height,
                (-scroll.y * WHEEL_ZOOM_PER_POINT).exp(),
                &mut zoom_state,
            );
            changed = true;
        }
        if changed {
            ctx.request_repaint();
        }
    }
    if zoom_state_dirty && let Some(state) = zoom_state {
        ui.data_mut(|data| data.insert_temp(zoom_state_id, state));
    }

    if image_response.clicked_by(PointerButton::Primary)
        && let Some(pointer) = image_response.interact_pointer_pos()
    {
        pick_sphere_at(app, pointer, image_rect, &ctx);
    }

    if image_response.dragged() {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    } else if image_response.hovered() {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
    }

    let suppress_menu = ui.data(|data| data.get_temp::<bool>(suppress_menu_id).unwrap_or(false));
    if suppress_menu && !ui.input(|i| i.pointer.button_down(PointerButton::Secondary)) {
        // 右键已经松开，这一次 click 被吃掉了，后续恢复正常。
        ui.data_mut(|data| data.remove::<bool>(suppress_menu_id));
    }
    if !middle_down && !suppress_menu {
        let has_selection = app.selected_sphere.is_some();
        let running_label = app.toggle_running_label();
        image_response.context_menu(|ui| {
            if ui
                .add_enabled(
                    has_selection,
                    egui::Button::new("聚焦选中的球体").shortcut_text("F"),
                )
                .clicked()
            {
                actions.push(Action::FocusSelected);
                ui.close();
            }
            if ui
                .add(egui::Button::new("恢复初始视角").shortcut_text("Home"))
                .clicked()
            {
                actions.push(Action::ResetView);
                ui.close();
            }
            ui.separator();
            if ui
                .add(egui::Button::new(running_label).shortcut_text("Space"))
                .clicked()
            {
                actions.push(Action::ToggleRunning);
                ui.close();
            }
            if ui
                .add(egui::Button::new("重新开始采样").shortcut_text("R"))
                .clicked()
            {
                actions.push(Action::ResetSamples);
                ui.close();
            }
            if ui
                .add(egui::Button::new("切换专注模式").shortcut_text("Ctrl+B"))
                .clicked()
            {
                actions.push(Action::ToggleFocusMode);
                ui.close();
            }
            ui.separator();
            ui.label(
                RichText::new("中键 环绕 · Shift+中键 平移 · Ctrl+中键 缩放")
                    .size(font::CAPTION)
                    .color(TEXT_MUTED),
            );
        });
    }

    // ---------- 画面上的 HUD ----------
    let chip_bg = Color32::from_rgba_unmultiplied(8, 10, 15, 195);
    let title_text = format!("{}  ·  {} × {}", app.scene_title, width, height);
    paint_chip(
        &painter,
        pos2(image_rect.left() + 10.0, image_rect.top() + 10.0),
        title_text,
        TEXT,
        chip_bg,
    );

    let samples_text = format!(
        "{} spp",
        widgets::thousands(u64::from(app.gpu.sample_count()))
    );
    paint_chip_right(
        &painter,
        image_rect.right() - 10.0,
        image_rect.top() + 10.0,
        samples_text,
        TEXT,
        chip_bg,
    );

    // 目标进度条：贴在图片最底部的一条 3px 细线。
    if app.target_samples > 0 {
        let ratio = (app.gpu.sample_count() as f32 / app.target_samples as f32).clamp(0.0, 1.0);
        let full = Rect::from_min_max(
            pos2(image_rect.left(), image_rect.bottom() - 3.0),
            pos2(image_rect.right(), image_rect.bottom()),
        );
        painter.rect_filled(full, 0.0, Color32::from_black_alpha(150));
        let done = Rect::from_min_max(
            full.left_top(),
            pos2(full.left() + full.width() * ratio, full.bottom()),
        );
        painter.rect_filled(done, 0.0, ACCENT);
    }

    // 状态提示：暂停或完成时在画面正上方居中放一个小胶囊。
    let overlay_badge = if app.is_complete() {
        Some((
            format!(
                "已完成  ·  达到目标 {} spp",
                widgets::thousands(u64::from(app.target_samples))
            ),
            GREEN,
        ))
    } else if !app.running {
        Some(("已暂停  ·  按空格继续".to_owned(), TEXT_MUTED))
    } else {
        None
    };
    if let Some((text, color)) = overlay_badge {
        // 排版一次：量宽度决定居中位置后，用同一个 galley 画。
        let galley = widgets::chip_galley(&painter, text, color);
        let chip_width = galley.size().x + 16.0;
        widgets::paint_chip_galley(
            &painter,
            pos2(
                image_rect.center().x - chip_width / 2.0,
                image_rect.top() + 10.0,
            ),
            galley,
            color,
            Color32::from_rgba_unmultiplied(8, 10, 15, 220),
        );
    }

    if image_rect.height() > 130.0 {
        paint_chip(
            &painter,
            pos2(image_rect.left() + 10.0, image_rect.bottom() - 30.0),
            "中键 环绕  ·  Shift+中键 平移  ·  Ctrl+中键 缩放  ·  滚轮 缩放  ·  右键 菜单",
            TEXT_MUTED,
            Color32::from_rgba_unmultiplied(8, 10, 15, 170),
        );
    }

    // ---------- 选中球体的瞄准圈 ----------
    draw_selection_marker(app, &painter, image_rect);
    actions
}

/// 当前视图中心的「注视深度」：从画面中心射出的射线到最近几何体的距离。
///
/// smallpt 风格的 `camera.target` 往往只是原点前方 1 个单位的方向锚点（真正的几何体
/// 在几百个单位之外），不能当作平移/缩放的比例尺。这里复用 CPU 拾取求交取得真实
/// 命中深度，让 Shift+中键和滚轮的手感与 Blender 一致；打空时退回目标距离。
fn view_focus_distance(scene: &Scene, width: u32, height: u32) -> f32 {
    let basis = scene.camera.basis(width, height);
    let ray = basis.ray(width / 2, height / 2, 0.0, 0.0);
    match intersect_scene(scene, &ray) {
        Some(hit) if hit.t.is_finite() && hit.t > 0.05 => hit.t,
        _ => (scene.camera.target - scene.camera.origin)
            .length()
            .max(0.25),
    }
}

fn paint_chip_right(
    painter: &egui::Painter,
    right: f32,
    top: f32,
    text: impl Into<String>,
    text_color: Color32,
    background: Color32,
) -> Rect {
    // 只排版一次：量完宽度直接用同一个 galley 画。
    let galley = widgets::chip_galley(painter, text, text_color);
    let width = galley.size().x + 16.0;
    widgets::paint_chip_galley(
        painter,
        pos2(right - width, top),
        galley,
        text_color,
        background,
    )
}

/// 把显示矩形里的鼠标坐标换算成渲染像素坐标（左上角原点）。
fn pointer_to_pixel(
    pointer: Pos2,
    image_rect: Rect,
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    let nx = (pointer.x - image_rect.left()) / image_rect.width();
    let ny = (pointer.y - image_rect.top()) / image_rect.height();
    if !(0.0..1.0).contains(&nx) || !(0.0..1.0).contains(&ny) {
        return None;
    }
    let px = ((nx * width as f32).floor() as u32).min(width - 1);
    let py = ((ny * height as f32).floor() as u32).min(height - 1);
    Some((px, py))
}

/// 在画面上点一下：用 CPU 的求交函数从相机中心发射拾取射线，选中最近的球。
///
/// 这里只做「选择」，不会改变渲染结果。用 CPU 求交是为了让拾取与渲染解耦，
/// 也顺便复用/验证了 [`intersect_scene`] 这份参考实现。
/// Quad 也参与遮挡判断，但当前对象编辑器只支持球体：最近的命中若是 Quad，
/// 就清除选择而不是把统一图元下标误当成球体下标。
fn pick_sphere_at(app: &mut SmallptApp, pointer: Pos2, image_rect: Rect, ctx: &egui::Context) {
    let (width, height) = app.gpu.size();
    let Some((px, py)) = pointer_to_pixel(pointer, image_rect, width, height) else {
        return;
    };

    let basis = app.scene.camera.basis(width, height);
    let ray = basis.ray(px, py, 0.0, 0.0);
    let hit = intersect_scene(&app.scene, &ray);
    match hit {
        Some(hit) if hit.index < app.scene.spheres.len() => {
            app.selected_sphere = Some(hit.index);
            app.left_tab = LeftTab::Objects;
            app.reveal_selected = true;
            let material = app.scene.spheres[hit.index].material.label();
            app.set_toast(
                format!("已选中球体 #{}（{material}）", hit.index),
                ToastTone::Info,
            );
        }
        Some(_) => {
            app.selected_sphere = None;
            app.set_toast(
                "点到的是 Quad 平面；当前对象编辑器只支持球体",
                ToastTone::Info,
            );
        }
        None => {
            // 点到空处：取消选择。与大多数编辑器「点空白取消选中」的习惯一致。
            app.selected_sphere = None;
        }
    }
    ctx.request_repaint();
}

/// 把选中球体的球心投影到画面上，画一个琥珀色的瞄准圈和编号。
///
/// 投影用 [`crate::camera::CameraBasis::project`]（相机射线生成的逆运算）；只有球心在相机前方且
/// 在画面内时才画。
fn draw_selection_marker(app: &SmallptApp, painter: &egui::Painter, image_rect: Rect) {
    let Some(index) = app.selected_sphere else {
        return;
    };
    let Some(sphere) = app.scene.spheres.get(index) else {
        return;
    };
    let (width, height) = app.gpu.size();
    let basis = app.scene.camera.basis(width, height);
    let Some((pixel_x, pixel_y)) = basis.project(sphere.center) else {
        return;
    };
    if !(0.0..=width as f32).contains(&pixel_x) || !(0.0..=height as f32).contains(&pixel_y) {
        return;
    }

    let screen = pos2(
        image_rect.left() + pixel_x / width as f32 * image_rect.width(),
        image_rect.top() + pixel_y / height as f32 * image_rect.height(),
    );
    painter.circle_stroke(
        screen,
        12.0,
        Stroke::new(3.0, Color32::from_black_alpha(150)),
    );
    painter.circle_stroke(screen, 11.0, Stroke::new(1.6, ACCENT));
    painter.circle_filled(screen, 2.6, ACCENT);

    let label = format!("选中 #{index}");
    let label_pos = if screen.x + 110.0 < image_rect.right() {
        pos2(screen.x + 16.0, screen.y - 26.0)
    } else {
        pos2(screen.x - 105.0, screen.y - 26.0)
    };
    paint_chip(painter, label_pos, label, BG_DEEP, ACCENT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;

    fn test_camera() -> Camera {
        Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO)
    }

    #[test]
    fn dragging_up_raises_the_view_and_dragging_down_lowers_it() {
        let mut up = test_camera();
        let before = up.axes().forward;
        orbit_from_drag(&mut up, Vec2::new(0.0, -20.0));
        let raised = up.axes().forward;
        assert!(raised.y > before.y + 0.05, "向上拖应抬高视线：{raised:?}");
        assert!(raised.x.abs() < 1.0e-4, "纯竖直拖动不应改变左右方向");
        assert!(up.origin.y < 0.0, "视线抬高时相机绕注视点向下走");

        let mut down = test_camera();
        orbit_from_drag(&mut down, Vec2::new(0.0, 20.0));
        assert!(
            down.axes().forward.y < before.y - 0.05,
            "向下拖应压低视线：{:?}",
            down.axes().forward
        );
    }

    #[test]
    fn horizontal_orbit_direction_was_not_flipped() {
        let mut right = test_camera();
        orbit_from_drag(&mut right, Vec2::new(20.0, 0.0));
        assert!(right.axes().forward.x > 0.05, "向右拖 → 视线向右转");
        assert!(right.axes().forward.y.abs() < 1.0e-4);

        let mut left = test_camera();
        orbit_from_drag(&mut left, Vec2::new(-20.0, 0.0));
        assert!(left.axes().forward.x < -0.05, "向左拖 → 视线向左转");
    }

    fn center_hit(scene: &Scene, width: u32, height: u32) -> Option<crate::render::cpu::Hit> {
        let basis = scene.camera.basis(width, height);
        let ray = basis.ray(width / 2, height / 2, 0.0, 0.0);
        intersect_scene(scene, &ray)
    }

    #[test]
    fn fixed_zoom_anchor_can_reenter_an_enclosed_scene_after_wheel_zooms_out() {
        let mut scene = crate::scene::library::find_builtin("cornell")
            .expect("应有康奈尔盒")
            .load();
        let original = scene.camera.clone();
        let mut zoom_state = None;
        let wheel_notch = (40.0 * WHEEL_ZOOM_PER_POINT).exp();

        // 三格滚轮缩远会越过前端黑色墙的外表面；最近命中因此从后墙（2）变成前墙（3）。
        for _ in 0..3 {
            assert!(zoom_at_view_center(
                &mut scene,
                960,
                720,
                wheel_notch,
                &mut zoom_state
            ));
        }
        assert_eq!(
            center_hit(&scene, 960, 720).map(|hit| hit.index),
            Some(3),
            "测试前提：相机应确实缩到了 Cornell 盒外壳之外"
        );

        // 原来的实现此时会用 36 左右的近墙命中距离当新尺度，放大只能无限逼近墙面。
        // 固定锚点仍指向最初的场景中心，三格滚轮回来应穿过前墙并恢复原视角。
        for _ in 0..3 {
            assert!(zoom_at_view_center(
                &mut scene,
                960,
                720,
                wheel_notch.recip(),
                &mut zoom_state
            ));
        }
        assert!(
            (scene.camera.origin - original.origin).length() < 0.01,
            "回来的相机位置应接近出发位置：{:?}",
            scene.camera.origin
        );
        assert!(
            (scene.camera.target - original.target).length() < 0.01,
            "回来的注视点应接近出发位置：{:?}",
            scene.camera.target
        );
        assert_eq!(
            center_hit(&scene, 960, 720).map(|hit| hit.index),
            Some(2),
            "回到室内后中心射线应重新看见后墙"
        );
    }

    #[test]
    fn changing_the_camera_reanchors_the_next_zoom_at_the_new_view_center() {
        let mut scene = crate::scene::library::find_builtin("cornell")
            .expect("应有康奈尔盒")
            .load();
        let mut zoom_state = None;
        let wheel_notch = (40.0 * WHEEL_ZOOM_PER_POINT).exp();
        for _ in 0..3 {
            assert!(zoom_at_view_center(
                &mut scene,
                960,
                720,
                wheel_notch,
                &mut zoom_state
            ));
        }

        // 模拟环绕 / 键盘飞行 / 撤销等“不是这次滚轮手势”的相机变化。
        scene.camera.translate(Vec3::new(7.0, 0.0, -12.0));
        let moved = scene.camera.clone();
        let new_depth = view_focus_distance(&scene, 960, 720);
        assert!(zoom_at_view_center(
            &mut scene,
            960,
            720,
            0.9,
            &mut zoom_state
        ));

        let saved = zoom_state.expect("缩放后应保存新锚点");
        let expected_anchor = moved.origin + moved.axes().forward * new_depth;
        assert!(
            (saved.anchor - expected_anchor).length() < 1.0e-3,
            "相机被外部改变后，应以新的中心命中重新取锚点"
        );
        assert_eq!(saved.camera, scene.camera);
    }
}
