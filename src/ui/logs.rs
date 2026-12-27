//! 「运行日志」窗口：原先写到命令行的记录，现在在应用内部即可查看。
//!
//! 这是普通工具窗口（可移动、可缩放），不阻塞渲染；打开时 `Esc` 或 `F12` 关闭。
//! 支持级别筛选、关键字搜索、自动跟随最新一条、复制当前显示项与清空。
//!
//! # 每帧开销
//!
//! 窗口打开时每帧都要重画，所以这里刻意做三件事：用 [`logging::snapshot`] 复用未变化的
//! 快照（否则 2000 条 × 4 个 String 每帧克隆一次）；搜索只对搜索词做一次 `to_lowercase`，
//! 条目侧的小写文本在写入时就准备好了；列表用 `show_rows` 虚拟化，只排版可见的几十行。

use eframe::egui::{
    self, Align, Color32, FontFamily, FontId, Layout, RichText, ScrollArea, TextEdit, Ui,
};

use super::theme::*;
use super::widgets;
use crate::app::{SmallptApp, ToastTone};
use crate::logging::{self, LogEntry};

/// 日志窗口的默认尺寸（逻辑点）。
const DEFAULT_WINDOW_SIZE: egui::Vec2 = egui::vec2(940.0, 590.0);
/// 列表里每一行的高度，含行间距；`show_rows` 需要行高固定。
const LOG_ROW_HEIGHT: f32 = 19.0;
/// 行与行之间的额外间距。
const LOG_ROW_SPACING: f32 = 3.0;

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
        .default_size(DEFAULT_WINDOW_SIZE)
        .default_pos(center - DEFAULT_WINDOW_SIZE / 2.0)
        .show(ctx, |ui| contents(app, ui));
    if !open {
        app.log_open = false;
    }
}

fn contents(app: &mut SmallptApp, ui: &mut Ui) {
    let snapshot = logging::snapshot();
    let entries = &snapshot.entries;
    let total = entries.len();
    let warnings = snapshot.warning_count;
    let errors = snapshot.error_count;

    // ---------- 概览 ----------
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("运行日志")
                .size(font::TITLE)
                .strong()
                .color(TEXT),
        );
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
        "这些原本输出到命令行窗口。常规运行日志只保存在本次运行的进程内存中（最多 2000 条）；启动失败或 panic 的致命错误会另追加写入系统临时目录的错误日志。RUST_LOG 可调整采集级别。",
    );
    ui.add_space(4.0);

    // ---------- 筛选 ----------
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("级别").size(font::SMALL).color(TEXT_MUTED));
        for (filter, label) in [
            (log::LevelFilter::Trace, "全部"),
            (log::LevelFilter::Info, "信息"),
            (log::LevelFilter::Warn, "警告"),
            (log::LevelFilter::Error, "错误"),
        ] {
            ui.selectable_value(&mut app.log_level, filter, label);
        }
        ui.add_space(4.0);
        ui.label(RichText::new("搜索").size(font::SMALL).color(TEXT_MUTED));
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

    // 搜索词每帧只小写一次；条目侧的小写文本在 logging 写入时已经准备好。
    let query = app.log_search.trim().to_lowercase();
    let level_filter = app.log_level;
    let filtered: Vec<&LogEntry> = entries
        .iter()
        .filter(|entry| entry.level.to_level_filter() <= level_filter)
        .filter(|entry| entry.matches(&query))
        .collect();

    let mut copy_requested = false;
    let mut clear_requested = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("显示 {} / {total} 条", filtered.len()))
                .size(font::SMALL)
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
    if filtered.is_empty() {
        ScrollArea::vertical()
            .id_salt("smallpt_log_scroll")
            .max_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| empty_state(app, ui, entries.is_empty()));
    } else {
        // 只排版可见的行：2000 条日志也只画几十行，滚动不再随条目数变卡。
        ScrollArea::vertical()
            .id_salt("smallpt_log_scroll")
            .max_height(list_height)
            .auto_shrink([false, false])
            .stick_to_bottom(auto_scroll)
            .show_rows(
                ui,
                LOG_ROW_HEIGHT - LOG_ROW_SPACING,
                filtered.len(),
                |ui, rows| {
                    ui.spacing_mut().item_spacing.y = LOG_ROW_SPACING;
                    for row in rows {
                        log_row(ui, filtered[row]);
                    }
                },
            );
    }

    ui.add_space(2.0);
    ui.label(
        RichText::new("F12 打开 / 关闭本窗口  ·  Esc 关闭  ·  常规日志不会写入磁盘（致命错误另见系统临时目录错误日志）")
            .size(font::CAPTION)
            .color(TEXT_DIM),
    );
}

fn empty_state(app: &mut SmallptApp, ui: &mut Ui, buffer_is_empty: bool) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| {
        if buffer_is_empty {
            ui.label(
                RichText::new("本次运行还没有日志")
                    .size(font::EMPHASIS)
                    .color(TEXT_MUTED),
            );
            ui.label(
                RichText::new("切换场景、保存 PNG、达到采样目标或发生错误时，这里都会留下记录。")
                    .size(font::SMALL)
                    .color(TEXT_DIM),
            );
        } else {
            ui.label(
                RichText::new("没有符合筛选条件的日志")
                    .size(font::EMPHASIS)
                    .color(TEXT_MUTED),
            );
            if ui.button("重置筛选").clicked() {
                app.log_search.clear();
                app.log_level = log::LevelFilter::Info;
            }
        }
    });
}

/// 一行日志。为了配合 `show_rows` 的固定行高，消息单行截断，完整内容放在悬停提示里。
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
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.label(mono(&entry.time, TEXT_DIM));
        ui.label(mono(entry.level.as_str(), level_color));
        ui.label(mono(&entry.target, TEXT_MUTED));
        ui.add(
            egui::Label::new(
                RichText::new(&entry.message)
                    .size(font::SMALL)
                    .color(message_color),
            )
            .truncate(),
        )
        // 用 on_hover_ui 而不是 on_hover_text：后者每帧都会把 &String 克隆成 String。
        .on_hover_ui(|ui| {
            ui.set_max_width(560.0);
            ui.label(entry.message.as_str());
        });
    });
    // 行内容只有一行文字高；撑到 show_rows 约定的行高，行距才均匀。
    ui.set_min_height(LOG_ROW_HEIGHT - LOG_ROW_SPACING);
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
