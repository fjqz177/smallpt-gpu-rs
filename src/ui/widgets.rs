//! 小型可复用控件与文案格式工具。
//!
//! 这些函数只做纯展示，不接触应用状态；让各个面板的代码读起来像「排版」，
//! 而不是重复的 `Frame::new().fill(...)...` 样板。

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Painter, Pos2, Rect, Response,
    RichText, Stroke, Ui, Vec2,
};

use super::theme::*;

/// 小节标题：左侧一小段琥珀色竖条 + 加粗标题。
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(3.0, 14.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(2), ACCENT);
        ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
    });
    ui.add_space(1.0);
}

/// 小号弱化说明文字。
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).color(TEXT_MUTED));
}

/// 行内小胶囊标签。
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            30,
        ))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 95),
        ))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color))
        })
        .response
}

/// 圆角卡片容器。
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, add_contents)
        .inner
}

/// 在原始 painter 上画一个半透明底色的文字小标签（用于画面上的 HUD 覆盖层）。
///
/// 返回标签占用的矩形，方便调用方继续排下一个。
pub fn paint_chip(
    painter: &Painter,
    pos: Pos2,
    text: &str,
    text_color: Color32,
    background: Color32,
) -> Rect {
    let font = FontId::new(12.0, FontFamily::Proportional);
    let galley = painter.layout_no_wrap(text.to_owned(), font, text_color);
    let size = galley.size() + Vec2::new(16.0, 8.0);
    let rect = Rect::from_min_size(pos, size);
    painter.rect_filled(rect, CornerRadius::same(8), background);
    painter.galley(pos + Vec2::new(8.0, 4.0), galley, text_color);
    rect
}

/// 主行动按钮：暖琥珀填充 + 深色粗体字。
pub fn primary_button(ui: &mut Ui, label: &str, width: f32) -> Response {
    ui.add_sized(
        [width, 36.0],
        egui::Button::new(RichText::new(label).size(14.0).strong().color(BG_DEEP))
            .fill(ACCENT)
            .stroke(Stroke::new(0.0, Color32::TRANSPARENT)),
    )
}

/// 快捷键键帽小标签。
pub fn keycap(ui: &mut Ui, label: &str) -> Response {
    Frame::new()
        .fill(BG_CARD_HOVER)
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(label)
                    .font(FontId::new(11.5, FontFamily::Monospace))
                    .color(TEXT),
            )
        })
        .response
}

/// 帮助窗口里的一行：左边一组键帽，右边中文说明。
pub fn shortcut_row(ui: &mut Ui, keys: &[&str], description: &str) {
    ui.horizontal_wrapped(|ui| {
        for (index, key) in keys.iter().enumerate() {
            keycap(ui, key);
            if index + 1 < keys.len() {
                ui.label(RichText::new("+").size(11.0).color(TEXT_DIM));
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new(description).size(13.0).color(TEXT));
    });
    ui.add_space(1.0);
}

/// 给大数字加千位分隔符：`1234567` → `1,234,567`。
pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 把耗时格式化成「12.4 秒」或「02:03.5」。
pub fn format_duration(duration: std::time::Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds < 60.0 {
        format!("{seconds:.1} 秒")
    } else {
        let total_seconds = duration.as_secs();
        format!(
            "{:02}:{:04.1}",
            total_seconds / 60,
            (seconds - (total_seconds / 60 * 60) as f64)
        )
    }
}

/// 采样吞吐：每秒完成了多少个「像素 × 样本」。
pub fn format_throughput(
    samples_per_pixel: u32,
    pixels: u64,
    duration: std::time::Duration,
) -> String {
    let seconds = duration.as_secs_f64();
    if seconds <= 0.0 || samples_per_pixel == 0 {
        return "—".to_owned();
    }
    let million_per_second = f64::from(samples_per_pixel) * pixels as f64 / seconds / 1.0e6;
    if million_per_second >= 1.0 {
        format!("{million_per_second:.1} M 样本/秒")
    } else {
        format!("{:.1} K 样本/秒", million_per_second * 1000.0)
    }
}

/// 三列表格一样的向量输入行（X / Y / Z）。
pub trait UiExt {
    /// 给三个分量各放一个 `DragValue`，返回是否有任意分量被改动。
    fn vec3_row(
        &mut self,
        value: &mut crate::math::Vec3,
        speed: f32,
        range: std::ops::RangeInclusive<f32>,
        decimals: usize,
    ) -> bool;
}

impl UiExt for Ui {
    fn vec3_row(
        &mut self,
        value: &mut crate::math::Vec3,
        speed: f32,
        range: std::ops::RangeInclusive<f32>,
        decimals: usize,
    ) -> bool {
        let mut changed = false;
        let gap = 4.0;
        let total = self.available_width();
        let width = ((total - gap * 2.0) / 3.0).max(48.0);
        self.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (axis, component) in [
                ("X", &mut value.x),
                ("Y", &mut value.y),
                ("Z", &mut value.z),
            ] {
                let drag = egui::DragValue::new(component)
                    .speed(speed)
                    .range(range.clone())
                    .max_decimals(decimals)
                    .prefix(format!("{axis} "));
                changed |= ui.add_sized([width, 22.0], drag).changed();
            }
        });
        changed
    }
}
