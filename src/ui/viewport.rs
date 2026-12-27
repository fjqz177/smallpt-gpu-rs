//! 中央视口：显示 GPU 渲染出的纹理，并把鼠标意图交给导航控制器。
//!
//! 这里没有使用 `egui::Image` 控件，而是自己按「等比缩放、居中」算出图片矩形，
//! 再用 `Painter::image` 直接贴上去——这样鼠标坐标 ↔ 渲染像素坐标的换算完全可控，
//! 画面上的 HUD 小标签、手势胶囊、临时环绕支点与选中球体的瞄准圈也可以画在同一个
//! 坐标空间里。
//!
//! 本文件负责视口绘制、鼠标拾取/菜单/HUD，并把拖拽与滚轮意图交给 [`crate::navigation`]；
//! 拖拽手势的数学、深度/锚点/支点与分组生命周期主要在 `NavigationController` 里，
//! 滚轮推拉倍率与 Shift 分量换算在这里完成，历史组的实际提交在 app 的同步阶段。

use eframe::egui::{
    self, Color32, CursorIcon, PointerButton, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2,
};

use super::theme::*;
use super::widgets::{self, paint_chip};
use crate::app::{Action, LeftTab, SmallptApp, ToastTone};
use crate::navigation::{GestureKind, GestureStartError, WHEEL_DOLLY_PER_POINT};
use crate::render::cpu::intersect_scene;

/// 底部提示的简短操作表；右键菜单与 HUD 共用，避免不同入口文案漂移。
const NAV_HINT: &str =
    "中键 环顾  ·  Shift+中键 平移  ·  Ctrl+中键/滚轮 推拉  ·  WASD 飞行  ·  Alt+中键 环绕表面";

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

    // ---------- 鼠标交互：交给 NavigationController ----------
    //
    // 拖动开始时锁定手势：
    //   中键 = 原地环顾；Shift+中键 = 平移；Ctrl+中键 = 推拉；
    //   Alt+中键按在可见表面 = 绕该支点环绕。
    // 中键拖动中按右键取消整次手势；左键单击仍是拾取球体，右键单击打开菜单。
    let image_response = ui.interact(
        image_rect,
        ui.scope_id().with("render_viewport"),
        Sense::click_and_drag(),
    );
    let drag_delta = image_response.drag_delta();
    let suppress_menu_id = ui.scope_id().with("viewport_suppress_context_menu");
    let middle_down = ui.input(|i| i.pointer.button_down(PointerButton::Middle));
    let secondary_pressed = ui.input(|i| i.pointer.button_pressed(PointerButton::Secondary));

    if image_response.drag_started_by(PointerButton::Middle) {
        let modifiers = ui.input(|i| i.modifiers);
        let kind = GestureKind::from_modifiers(modifiers.alt, modifiers.shift, modifiers.ctrl);
        let pointer = image_response
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.interact_pos()));
        let pointer_pixel = pointer.and_then(|p| pointer_to_pixel(p, image_rect, width, height));
        if let Err(GestureStartError::OrbitNeedsSurface) = app.navigation.begin_gesture(
            &app.scene,
            kind,
            width,
            height,
            image_rect.height(),
            pointer_pixel,
        ) {
            app.set_toast("Alt+中键：请按在可见表面上再环绕", ToastTone::Info);
        }
        ctx.request_repaint();
    }

    if image_response.dragged_by(PointerButton::Middle) {
        if secondary_pressed && app.navigation.gesture_kind().is_some() {
            app.navigation.cancel_gesture(&mut app.scene);
            // 取消手势时按下的右键不能被松开时误判成「打开上下文菜单」的点击。
            ui.data_mut(|data| data.insert_temp(suppress_menu_id, true));
            ctx.request_repaint();
        } else if app.navigation.gesture_kind().is_some() && drag_delta != Vec2::ZERO {
            app.navigation
                .apply_drag(&mut app.scene, drag_delta.x, drag_delta.y);
            ctx.request_repaint();
        }
    } else if image_response.drag_stopped_by(PointerButton::Middle) {
        app.navigation.end_gesture();
    }
    // 指针在视口外松开或窗口失焦时，egui 可能不给 drag_stopped；用按键状态兜底。
    if !middle_down && app.navigation.gesture_kind().is_some() {
        app.navigation.end_gesture();
        ctx.request_repaint();
    }

    // ---------- 滚轮 / 触控板：只在没有拖动时处理 ----------
    if image_response.hovered() && app.navigation.gesture_kind().is_none() {
        let (scroll, zoom_delta, shift_held) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift));
        let mut changed = false;
        if (zoom_delta - 1.0).abs() > 1.0e-4 {
            // egui 会把 Ctrl+滚轮 / 触控板捏合折算成 zoom_delta；和滚轮一样沿视线推拉。
            changed |= app
                .navigation
                .dolly_wheel(&mut app.scene, 1.0 / zoom_delta, width, height);
        } else if shift_held {
            // Blender：Shift + 滚轮竖直平移（egui 会把 Shift+滚轮折算到 x 分量）。
            let vertical = if scroll.x.abs() > 0.01 {
                scroll.x
            } else {
                scroll.y
            };
            if vertical.abs() > 0.01 {
                changed |= app.navigation.pan_wheel(
                    &mut app.scene,
                    0.0,
                    vertical,
                    width,
                    height,
                    image_rect.height(),
                );
            }
        } else if scroll.y.abs() > 0.01 {
            // 推拉镜头位置，不改 FOV；连续滚动共用控制器里的固定世界锚点。
            let factor = (-scroll.y * WHEEL_DOLLY_PER_POINT).exp();
            changed |= app
                .navigation
                .dolly_wheel(&mut app.scene, factor, width, height);
        }
        if changed {
            ctx.request_repaint();
        }
    }

    if image_response.clicked_by(PointerButton::Primary)
        && let Some(pointer) = image_response.interact_pointer_pos()
    {
        pick_sphere_at(app, pointer, image_rect, &ctx);
    }

    if app.navigation.gesture_kind().is_some() || image_response.dragged() {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    } else if image_response.hovered() {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
    }

    let suppress_menu = ui.data(|data| data.get_temp::<bool>(suppress_menu_id).unwrap_or(false));
    if suppress_menu && !ui.input(|i| i.pointer.button_down(PointerButton::Secondary)) {
        // 右键已经松开，这一次 click 被吃掉了，后续恢复正常。
        ui.data_mut(|data| data.remove::<bool>(suppress_menu_id));
    }
    app.layout_rects.context_menu_open = false;
    if !middle_down && !suppress_menu {
        let has_selection = app.selected_sphere.is_some();
        let running_label = app.toggle_running_label();
        image_response.context_menu(|ui| {
            app.layout_rects.context_menu_open = true;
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
                RichText::new(NAV_HINT)
                    .size(font::CAPTION)
                    .color(TEXT_MUTED),
            );
            ui.label(
                RichText::new("中键拖动中按右键可取消 · Alt+中键需按在物体表面")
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

    // 目标进度条：贴在图片最底部的一条 3 逻辑点细线。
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
    let has_overlay_badge = overlay_badge.is_some();
    if let Some((text, color)) = overlay_badge {
        paint_centered_chip(
            &painter,
            image_rect.center().x,
            image_rect.top() + 10.0,
            text,
            color,
            Color32::from_rgba_unmultiplied(8, 10, 15, 220),
        );
    }

    // 当前手势胶囊：明确告诉用户「现在在环顾/平移/推拉/环绕」，右键可取消。
    let mut hud_top = image_rect.top() + 10.0;
    if has_overlay_badge {
        hud_top += 30.0;
    }
    if let Some(kind) = app.navigation.gesture_kind() {
        paint_centered_chip(
            &painter,
            image_rect.center().x,
            hud_top,
            format!("{}  ·  右键取消", kind.label()),
            ACCENT_BRIGHT,
            Color32::from_rgba_unmultiplied(8, 10, 15, 225),
        );
    }

    if image_rect.height() > 130.0 {
        paint_chip(
            &painter,
            pos2(image_rect.left() + 10.0, image_rect.bottom() - 30.0),
            format!("{NAV_HINT}  ·  H 帮助"),
            TEXT_MUTED,
            Color32::from_rgba_unmultiplied(8, 10, 15, 170),
        );
    }

    // ---------- 选中球体瞄准圈与临时环绕支点 ----------
    draw_selection_marker(app, &painter, image_rect);
    draw_orbit_pivot(app, &painter, image_rect);
    actions
}

fn paint_centered_chip(
    painter: &egui::Painter,
    center_x: f32,
    top: f32,
    text: impl Into<String>,
    text_color: Color32,
    background: Color32,
) {
    let text = text.into();
    let galley = widgets::chip_galley(painter, text, text_color);
    let width = galley.size().x + 16.0;
    widgets::paint_chip_galley(
        painter,
        pos2(center_x - width / 2.0, top),
        galley,
        text_color,
        background,
    );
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

/// 显式环绕期间画出世界空间支点在画面上的位置；它不会长期保留。
fn draw_orbit_pivot(app: &SmallptApp, painter: &egui::Painter, image_rect: Rect) {
    let Some(pivot) = app.navigation.orbit_pivot() else {
        return;
    };
    let (width, height) = app.gpu.size();
    let basis = app.scene.camera.basis(width, height);
    let Some((pixel_x, pixel_y)) = basis.project(pivot) else {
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
        9.0,
        Stroke::new(3.0, Color32::from_black_alpha(160)),
    );
    painter.circle_stroke(screen, 8.0, Stroke::new(1.8, TEAL));
    painter.line_segment(
        [screen - Vec2::splat(12.0), screen + Vec2::splat(12.0)],
        Stroke::new(1.2, TEAL),
    );
    painter.line_segment(
        [
            screen + Vec2::new(-12.0, 12.0),
            screen + Vec2::new(12.0, -12.0),
        ],
        Stroke::new(1.2, TEAL),
    );
    let label_pos = if screen.x + 100.0 < image_rect.right() {
        pos2(screen.x + 14.0, screen.y - 26.0)
    } else {
        pos2(screen.x - 88.0, screen.y - 26.0)
    };
    paint_chip(painter, label_pos, "环绕支点", BG_DEEP, TEAL);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_inside_the_image_maps_to_pixel_coordinates() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), Vec2::new(960.0, 720.0));
        assert_eq!(
            pointer_to_pixel(pos2(100.0, 50.0), rect, 960, 720),
            Some((0, 0))
        );
        assert_eq!(
            pointer_to_pixel(pos2(580.0, 410.0), rect, 960, 720),
            Some((480, 360))
        );
        assert_eq!(
            pointer_to_pixel(pos2(1059.99, 769.99), rect, 960, 720),
            Some((959, 719))
        );
    }

    #[test]
    fn pointer_outside_the_image_is_rejected() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), Vec2::new(960.0, 720.0));
        assert_eq!(pointer_to_pixel(pos2(99.0, 60.0), rect, 960, 720), None);
        assert_eq!(pointer_to_pixel(pos2(100.0, 49.0), rect, 960, 720), None);
        assert_eq!(pointer_to_pixel(pos2(1060.0, 60.0), rect, 960, 720), None);
        assert_eq!(pointer_to_pixel(pos2(500.0, 770.0), rect, 960, 720), None);
    }
}
