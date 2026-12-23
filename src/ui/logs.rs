//! 「运行日志」窗口：原先写到命令行的记录，现在在应用内部即可查看。
//!
//! 这是普通工具窗口（可移动、可缩放），不阻塞渲染；打开时 [Esc] 或 [F12] 关闭。
//! 支持级别筛选、关键字搜索、自动跟随最新一条、复制当前显示项与清空。

use eframe::egui::{
    self, Align, Color32, FontFamily, FontId, Layout, RichText, ScrollArea, TextEdit, Ui,
};

use super::theme::*;
use super::widgets;
use crate::app::{SmallptApp, ToastTone};
use crate::logging::{self, LogEntry};

/// 画运行日志窗口（仅在 `app.log_open` 时存在）。
pub fn show(app: &mut SmallptApp, ctx: &egui::Context) {
    if !app.log_open {
        return;
    }
    let mut open = true;
    let center = ctx.content_rect().center();
    egui::Window::new("运行日志")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([940.0, 590.0])
        .default_pos(center - egui::vec2(470.0, 295.0))
        .show(ctx, |ui| contents(app, ui));
    if !open {
        app.log_open = false;
    }
}

fn contents(app: &mut SmallptApp, ui: &mut Ui) {
    let entries = logging::entries();
    let total = entries.len();
    let warnings = entries
        .iter()
        .filter(|entry| entry.level == log::Level::Warn)
        .count();
    let errors = entries
        .iter()
        .filter(|entry| entry.level == log::Level::Error)
        .count();

    // ---------- 概览 ----------
    ui.horizontal(|ui| {
        ui.label(RichText::new("运行日志").size(19.0).strong().color(TEXT));
        widgets::pill(ui, &format!("共 {total} 条"), TEXT_MUTED);
        if warnings > 0 {
            widgets::pill(ui, &format!("警告 {warnings}"), ACCENT);
        }
        if errors > 0 {
            widgets::pill(ui, &format!("错误 {errors}"), RED);
        }
    });
    widgets::hint(
        ui,
        "这些原本输出到命令行窗口。日志只保存在本次运行的进程内存中（最多 2000 条），RUST_LOG 可调整采集级别。",
    );
    ui.add_space(4.0);

    // ---------- 筛选 ----------
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("级别").size(12.0).color(TEXT_MUTED));
        for (filter, label) in [
            (log::LevelFilter::Trace, "全部"),
            (log::LevelFilter::Info, "信息"),
            (log::LevelFilter::Warn, "警告"),
            (log::LevelFilter::Error, "错误"),
        ] {
            ui.selectable_value(&mut app.log_level, filter, label);
        }
        ui.add_space(4.0);
        ui.label(RichText::new("搜索").size(12.0).color(TEXT_MUTED));
        ui.add(
            TextEdit::singleline(&mut app.log_search)
                .hint_text("消息或模块…")
                .desired_width(190.0),
        );
        if !app.log_search.is_empty() && ui.small_button("清除").clicked() {
            app.log_search.clear();
        }
    });
    ui.add_space(2.0);

    let query = app.log_search.trim().to_lowercase();
    let level_filter = app.log_level;
    let filtered: Vec<&LogEntry> = entries
        .iter()
        .filter(|entry| entry.level.to_level_filter() <= level_filter)
        .filter(|entry| {
            query.is_empty()
                || entry.target.to_lowercase().contains(&query)
                || entry.message.to_lowercase().contains(&query)
        })
        .collect();

    let mut copy_requested = false;
    let mut clear_requested = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("显示 {} / {total} 条", filtered.len()))
                .size(12.0)
                .color(TEXT_MUTED),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // 右对齐子布局会吃掉窗口右侧留白；像顶栏一样先补一段留白再放控件。
            ui.add_space(12.0);
            ui.checkbox(&mut app.log_auto_scroll, "自动滚动")
                .on_hover_text("有新日志时自动跟随到最末尾");
            if ui
                .add_enabled(!filtered.is_empty(), egui::Button::new("复制显示项"))
                .on_hover_text("把当前筛选出的日志复制到剪贴板")
                .clicked()
            {
                copy_requested = true;
            }
            if ui
                .add_enabled(total > 0, egui::Button::new("清空"))
                .on_hover_text("清空本次运行的内存日志")
                .clicked()
            {
                clear_requested = true;
            }
        });
    });
    ui.separator();

    if copy_requested {
        let text = filtered
            .iter()
            .map(|entry| format_line(entry))
            .collect::<Vec<_>>()
            .join("\n");
        ui.ctx().copy_text(text);
        app.set_toast(
            format!("已复制 {} 条日志", filtered.len()),
            ToastTone::Success,
        );
    }
    if clear_requested {
        logging::clear();
        ui.ctx().request_repaint();
        return;
    }

    // ---------- 日志列表 ----------
    let auto_scroll = app.log_auto_scroll;
    let list_height = (ui.available_height() - 26.0).max(160.0);
    ScrollArea::vertical()
        .id_salt("smallpt_log_scroll")
        .max_height(list_height)
        .auto_shrink([false, false])
        .stick_to_bottom(auto_scroll)
        .show(ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    if entries.is_empty() {
                        ui.label(
                            RichText::new("本次运行还没有日志")
                                .size(15.0)
                                .color(TEXT_MUTED),
                        );
                        ui.label(
                            RichText::new(
                                "切换场景、保存 PNG、达到采样目标或发生错误时，这里都会留下记录。",
                            )
                            .size(12.0)
                            .color(TEXT_DIM),
                        );
                    } else {
                        ui.label(
                            RichText::new("没有符合筛选条件的日志")
                                .size(14.0)
                                .color(TEXT_MUTED),
                        );
                        if ui.button("重置筛选").clicked() {
                            app.log_search.clear();
                            app.log_level = log::LevelFilter::Info;
                        }
                    }
                });
            } else {
                ui.spacing_mut().item_spacing.y = 3.0;
                for entry in &filtered {
                    log_row(ui, entry);
                }
            }
        });

    ui.add_space(2.0);
    ui.label(
        RichText::new("F12 打开 / 关闭本窗口  ·  Esc 关闭  ·  日志不会写入磁盘")
            .size(11.0)
            .color(TEXT_DIM),
    );
}

fn log_row(ui: &mut Ui, entry: &LogEntry) {
    let mono = |text: &str, color: Color32| {
        RichText::new(text)
            .font(FontId::new(11.5, FontFamily::Monospace))
            .color(color)
    };
    let level_color = match entry.level {
        log::Level::Error => RED,
        log::Level::Warn => ACCENT,
        log::Level::Info => TEAL,
        log::Level::Debug => BLUE,
        log::Level::Trace => TEXT_DIM,
    };
    let message_color = match entry.level {
        log::Level::Error => RED,
        log::Level::Warn => ACCENT_BRIGHT,
        _ => TEXT,
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.label(mono(&entry.time, TEXT_DIM));
        ui.label(mono(entry.level.as_str(), level_color));
        ui.label(mono(&entry.target, TEXT_MUTED));
        ui.add(
            egui::Label::new(
                RichText::new(&entry.message)
                    .size(12.5)
                    .color(message_color),
            )
            .wrap(),
        );
    });
}

/// 复制到剪贴板 / 调试时使用的一行文本形式。
fn format_line(entry: &LogEntry) -> String {
    format!(
        "{}  {:<5}  {:<20}  {}",
        entry.time,
        entry.level.as_str(),
        entry.target,
        entry.message.replace('\n', "  ")
    )
}
