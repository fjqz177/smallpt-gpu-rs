//! 中央视口：显示 GPU 渲染出的纹理，并承载鼠标交互（选球、环绕、平移、推拉）。
//!
//! 这里没有使用 `egui::Image` 控件，而是自己按「等比缩放、居中」算出图片矩形，
//! 再用 `Painter::image` 直接贴上去——这样鼠标坐标 ↔ 渲染像素坐标的换算完全可控，
//! 画面上的 HUD 小标签与选中球体的瞄准圈也可以画在同一个坐标空间里。

use eframe::egui::{
    self, Color32, CursorIcon, FontFamily, FontId, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2,
};

use super::theme::*;
use super::widgets::{self, paint_chip};
use crate::app::{LeftTab, SmallptApp, ToastTone};
use crate::render::cpu::intersect_scene;

/// 画中央视口并处理其上的鼠标操作。
pub fn show(app: &mut SmallptApp, ui: &mut Ui) {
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

    // ---------- 鼠标交互 ----------
    let image_response = ui.interact(
        image_rect,
        ui.scope_id().with("render_viewport"),
        Sense::click_and_drag(),
    );
    let drag_delta = image_response.drag_delta();
    let secondary_drag = image_response.dragged_by(PointerButton::Secondary);
    let middle_drag = image_response.dragged_by(PointerButton::Middle);
    let shift_held = ui.input(|i| i.modifiers.shift);

    if (secondary_drag || middle_drag) && drag_delta != Vec2::ZERO {
        if middle_drag || shift_held {
            // 平移：让画面跟着鼠标走。换算成世界单位需要知道「一个屏幕点对应多远」。
            let distance = (app.scene.camera.target - app.scene.camera.origin).length();
            let units_per_point =
                app.scene.camera.fov_degrees.to_radians() * distance / image_rect.height().max(1.0);
            app.scene.camera.pan(
                -drag_delta.x * units_per_point,
                drag_delta.y * units_per_point,
            );
        } else {
            // 绕注视点轨道：向右拖 → 相机绕到左侧（视线向右转），向上拖 → 相机升高。
            let sensitivity = 0.0075;
            app.scene
                .camera
                .orbit(-drag_delta.x * sensitivity, drag_delta.y * sensitivity);
        }
        ctx.request_repaint();
    }

    if image_response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            // 滚轮向前（正值）推近注视点；每次最多走当前距离的 25%。
            app.scene.camera.dolly((scroll * 0.003).clamp(-0.25, 0.25));
            ctx.request_repaint();
        }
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

    // ---------- 画面上的 HUD ----------
    let chip_bg = Color32::from_rgba_unmultiplied(8, 10, 15, 195);
    let title_text = format!("{}  ·  {} × {}", app.scene_title, width, height);
    paint_chip(
        &painter,
        pos2(image_rect.left() + 10.0, image_rect.top() + 10.0),
        &title_text,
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
        &samples_text,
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
        let galley = painter.layout_no_wrap(
            text.clone(),
            FontId::new(12.0, FontFamily::Proportional),
            color,
        );
        let chip_width = galley.size().x + 16.0;
        paint_chip(
            &painter,
            pos2(
                image_rect.center().x - chip_width / 2.0,
                image_rect.top() + 10.0,
            ),
            &text,
            color,
            Color32::from_rgba_unmultiplied(8, 10, 15, 220),
        );
    }

    if image_rect.height() > 130.0 {
        paint_chip(
            &painter,
            pos2(image_rect.left() + 10.0, image_rect.bottom() - 30.0),
            "左键 选球  ·  右键 环绕  ·  中键 平移  ·  滚轮 推拉  ·  H 帮助",
            TEXT_MUTED,
            Color32::from_rgba_unmultiplied(8, 10, 15, 170),
        );
    }

    // ---------- 选中球体的瞄准圈 ----------
    draw_selection_marker(app, &painter, image_rect);
}

fn paint_chip_right(
    painter: &egui::Painter,
    right: f32,
    top: f32,
    text: &str,
    text_color: Color32,
    background: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        FontId::new(12.0, FontFamily::Proportional),
        text_color,
    );
    let width = galley.size().x + 16.0;
    paint_chip(
        painter,
        pos2(right - width, top),
        text,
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
fn pick_sphere_at(app: &mut SmallptApp, pointer: Pos2, image_rect: Rect, ctx: &egui::Context) {
    let (width, height) = app.gpu.size();
    let Some((px, py)) = pointer_to_pixel(pointer, image_rect, width, height) else {
        return;
    };

    let basis = app.scene.camera.basis(width, height);
    let ray = basis.ray(px, py, 0.0, 0.0);
    let hit = intersect_scene(&app.scene, &ray);
    match hit {
        Some(hit) => {
            app.selected_sphere = Some(hit.index);
            app.left_tab = LeftTab::Objects;
            app.reveal_selected = true;
            let material = app.scene.spheres[hit.index].material.label();
            app.set_toast(
                format!("已选中球体 #{}（{material}）", hit.index),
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
/// 投影公式来自相机射线的构造方式：
/// `k_cx = dot(offset, right) / (depth · |right|²)`、`k_cy = dot(offset, up) / (depth · |up|²)`，
/// 其中 `depth = dot(offset, forward)`。只有球心在相机前方且在画面内时才画。
fn draw_selection_marker(app: &SmallptApp, painter: &egui::Painter, image_rect: Rect) {
    let Some(index) = app.selected_sphere else {
        return;
    };
    let Some(sphere) = app.scene.spheres.get(index) else {
        return;
    };
    let (width, height) = app.gpu.size();
    let basis = app.scene.camera.basis(width, height);
    let offset = sphere.center - app.scene.camera.origin;
    let depth = offset.dot(basis.forward);
    if depth <= 0.05 {
        return;
    }
    let kcx = offset.dot(basis.right) / (depth * basis.right.length_sq());
    let kcy = offset.dot(basis.up) / (depth * basis.up.length_sq());
    let pixel_x = (kcx + 0.5) * width as f32;
    let pixel_y = (0.5 - kcy) * height as f32;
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
    paint_chip(painter, label_pos, &label, BG_DEEP, ACCENT);
}
