//! 应用内运行日志：把原先写到命令行窗口的 `log` 记录带进界面。
//!
//! 设计很克制：
//! - 一个全局 [`Log`] 实现把记录写入最多 [`MAX_ENTRIES`] 条的环形缓冲，
//!   「帮助 → 运行日志…」窗口每帧取 [`snapshot`]：缓冲没变时拿到的是同一份 `Arc`，
//!   不再逐帧克隆条目；
//! - 仍可通过 `RUST_LOG` 过滤模块与级别（默认本项目 `info`、第三方 `warn`/`error`），
//!   旧的调试习惯不用改；
//! - 不向 stdout / stderr 写任何东西；Windows 构建因此以 GUI 子系统启动，
//!   不会附带一个控制台窗口。
//!
//! 唯一的例外是 [`append_fatal_log`]：启动失败或 panic 时窗口可能根本没起来，
//! 这时把错误追加写到系统临时目录，让用户有东西可以反馈。
//!
//! 缓冲是进程内共享的 `Mutex`。即使锁中毒也拿回内部数据继续用，写日志不应导致程序崩溃。

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::SystemTime;

use log::{Level, LevelFilter, Log, Metadata, Record};

/// 内存里最多保留的日志条数；超出后丢弃最旧的一条。
pub const MAX_ENTRIES: usize = 2000;

/// 致命错误（启动失败、panic）的落盘文件名，放在系统临时目录。
const FATAL_LOG_FILE_NAME: &str = "smallpt-gpu-rs-error.log";

/// 一条可在界面展示的日志。
///
/// `search_fold` 是写入时就把「模块 + 消息」折叠成小写的搜索文本：日志窗口有搜索词时
/// 每帧都要过滤全部条目，不能每帧再对每条做两次 `to_lowercase()` 分配。
#[derive(Clone, Debug)]
pub struct LogEntry {
    /// 本地时间（`HH:MM:SS.mmm`）。
    pub time: String,
    pub level: Level,
    /// 去掉 crate 前缀后的模块路径，例如 `app`、`ui::logs`。
    pub target: String,
    pub message: String,
    search_fold: String,
}

impl LogEntry {
    /// 是否匹配已经小写化的搜索词（空串匹配一切）。只查模块与消息，不看时间与级别。
    pub fn matches(&self, query_lower: &str) -> bool {
        query_lower.is_empty() || self.search_fold.contains(query_lower)
    }
}

/// 一份不可变的日志快照，外加界面每帧都要显示的计数。
#[derive(Debug)]
pub struct LogSnapshot {
    /// 这份快照对应的缓冲修改计数；与下一次 [`snapshot`] 返回值相同即表示没有新日志。
    pub revision: u64,
    /// 从旧到新的全部条目。
    pub entries: Vec<LogEntry>,
    /// 级别为 `Warn` 的条目数。
    pub warning_count: usize,
    /// 级别为 `Error` 的条目数。
    pub error_count: usize,
}

#[derive(Default)]
struct Store {
    entries: VecDeque<LogEntry>,
    revision: u64,
    /// 上一次交给界面的快照；`revision` 仍相等时可以直接复用，不必再克隆条目。
    cached_snapshot: Option<Arc<LogSnapshot>>,
}

impl Store {
    fn push_stamped(&mut self, level: Level, target: &str, message: String, time: String) {
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(LogEntry {
            time,
            level,
            target: short_target(target),
            search_fold: format!("{target} {message}").to_lowercase(),
            message,
        });
        self.revision = self.revision.wrapping_add(1);
    }
}

fn short_target(target: &str) -> String {
    target
        .strip_prefix("smallpt_gpu_rs::")
        .unwrap_or(target)
        .to_owned()
}

/// 用 jiff 取系统本地时间；任何失败都退化为占位符，日志格式不能因此崩。
fn local_time() -> String {
    let Ok(now) = jiff::ZonedDateTime::try_from(std::time::SystemTime::now()) else {
        return "--:--:--.---".to_owned();
    };
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

/// 带日期的本地时间戳（`YYYY-MM-DD HH:MM:SS`），给落盘的错误日志分段用。
fn full_local_time() -> String {
    let Ok(now) = jiff::ZonedDateTime::try_from(SystemTime::now()) else {
        return "----".to_owned();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// 把一条致命错误**追加**写到系统临时目录的 `smallpt-gpu-rs-error.log`，返回写到的路径。
///
/// 常规运行日志刻意只在内存里；但 Windows 构建无控制台，窗口没起来时界面日志
/// 也看不到——这是用户唯一能把错误带出来反馈的通道。写失败只意味着没有日志文件
/// （返回 `None`），调用方仍应弹窗提示。
pub fn append_fatal_log(message: &str) -> Option<PathBuf> {
    let path = std::env::temp_dir().join(FATAL_LOG_FILE_NAME);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    writeln!(file, "===== {} =====\n{message}\n", full_local_time()).ok()?;
    file.flush().ok()?;
    Some(path)
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut guard)
}

/// 清空内存中的日志。等同于「清空」按钮，不卸载全局日志器。
pub fn clear() {
    with_store(|store| {
        store.entries.clear();
        store.revision = store.revision.wrapping_add(1);
        store.cached_snapshot = None;
    });
}

/// 取当前日志快照（从旧到新）。界面每帧绘制日志窗口时调用。
///
/// 缓冲自上次调用后没有变化时返回的是**同一份** `Arc`，只是引用计数加一；
/// 有了新日志才重新收集条目。快照与缓冲在同一把锁后面比较 `revision`，
/// 所以不会出现「计数是新的、内容是旧的」。
pub fn snapshot() -> Arc<LogSnapshot> {
    with_store(|store| {
        if let Some(cached) = &store.cached_snapshot
            && cached.revision == store.revision
        {
            return Arc::clone(cached);
        }
        let snapshot = Arc::new(LogSnapshot {
            revision: store.revision,
            entries: store.entries.iter().cloned().collect(),
            warning_count: store
                .entries
                .iter()
                .filter(|entry| entry.level == Level::Warn)
                .count(),
            error_count: store
                .entries
                .iter()
                .filter(|entry| entry.level == Level::Error)
                .count(),
        });
        store.cached_snapshot = Some(Arc::clone(&snapshot));
        snapshot
    })
}

struct UiLogger {
    filter: env_filter::Filter,
}

impl Log for UiLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if !self.filter.matches(record) {
            return;
        }
        let level = record.level();
        let target = record.target().to_owned();
        let message = record.args().to_string();
        // 取系统时区是相对慢的操作，放在锁外做；锁里只做入队。
        let time = local_time();
        with_store(|store| store.push_stamped(level, &target, message, time));
    }

    fn flush(&self) {}
}

/// 安装应用内日志器。重复调用没有副作用；若宿主已经装了别的全局日志器，则不抢。
pub fn install() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let spec = std::env::var("RUST_LOG")
            .ok()
            .filter(|spec| !spec.trim().is_empty())
            // 默认只让本项目的 info 进日志窗口，第三方 crate 留 warn/error，
            // 免得 wgpu / egui 的启动细节淹没了真正有用的运行记录。
            .unwrap_or_else(|| "warn,smallpt_gpu_rs=info".to_owned());
        let mut builder = env_filter::Builder::new();
        if builder.try_parse(&spec).is_err() {
            builder.filter_level(LevelFilter::Info);
        }
        let filter = builder.build();
        let logger: &'static dyn Log = Box::leak(Box::new(UiLogger { filter }));
        if log::set_logger(logger).is_ok() {
            // 真正的级别/模块过滤由 UiLogger::enabled 完成，这样模块级 directive 也能放开 debug。
            log::set_max_level(LevelFilter::Trace);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_keeps_newest_entries_and_drops_the_oldest() {
        let mut store = Store::default();
        for index in 0..MAX_ENTRIES + 5 {
            store.push_stamped(
                Level::Info,
                "smallpt_gpu_rs::app",
                format!("message {index}"),
                "12:00:00.000".to_owned(),
            );
        }
        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert_eq!(store.entries.front().unwrap().message, "message 5");
        assert_eq!(
            store.entries.back().unwrap().message,
            format!("message {}", MAX_ENTRIES + 4)
        );
        assert_eq!(store.entries.front().unwrap().target, "app");
        assert_eq!(store.revision, (MAX_ENTRIES + 5) as u64);
    }

    #[test]
    fn short_target_only_strips_our_crate_prefix() {
        assert_eq!(short_target("smallpt_gpu_rs::ui::logs"), "ui::logs");
        assert_eq!(short_target("smallpt_gpu_rs"), "smallpt_gpu_rs");
        assert_eq!(short_target("other_crate::thing"), "other_crate::thing");
    }

    #[test]
    fn search_fold_matches_module_or_message_case_insensitively() {
        let mut store = Store::default();
        store.push_stamped(
            Level::Warn,
            "smallpt_gpu_rs::render::gpu",
            "Adapter NVIDIA 初始化失败".to_owned(),
            "12:00:00.000".to_owned(),
        );
        let entry = &store.entries[0];
        assert!(entry.matches(""), "空搜索词匹配一切");
        assert!(entry.matches("nvidia"), "消息按小写匹配");
        assert!(entry.matches("失败"), "中文按原样匹配");
        assert!(
            entry.matches("render::gpu"),
            "去掉 crate 前缀后的模块路径应可搜"
        );
        assert!(!entry.matches("missing"));
    }

    #[test]
    fn snapshot_is_shared_while_the_buffer_is_unchanged() {
        // 库测试不会安装全局日志器，其余测试也都用本地 Store，所以全局缓冲在这里是安静的。
        let before = snapshot();
        let again = snapshot();
        assert!(
            Arc::ptr_eq(&before, &again),
            "没有新日志时应复用同一份快照，而不是再克隆 2000 条"
        );

        with_store(|store| {
            store.push_stamped(
                Level::Error,
                "smallpt_gpu_rs::logging::tests",
                "snapshot-test-boom".to_owned(),
                "12:00:00.001".to_owned(),
            )
        });
        let after = snapshot();
        assert_ne!(
            after.revision, before.revision,
            "新日志必须让 revision 前进"
        );
        assert!(!Arc::ptr_eq(&before, &after), "内容变了就不能再复用旧快照");
        assert!(after.error_count >= 1);
        assert!(
            after
                .entries
                .iter()
                .any(|entry| entry.message == "snapshot-test-boom")
        );
    }

    #[test]
    fn fatal_log_is_appended_to_the_temp_directory() {
        // 用进程号保证标记唯一：这个文件是跨运行追加的，不能假设它是空的。
        let marker = format!(
            "fatal-log-test-marker pid={} time={}",
            std::process::id(),
            local_time()
        );
        let path = append_fatal_log(&marker).expect("临时目录应可写");
        assert!(path.ends_with(FATAL_LOG_FILE_NAME), "意外的路径 {path:?}");
        let contents = std::fs::read_to_string(&path).expect("刚写过的日志应能读回");
        assert!(contents.contains(&marker), "追加写后文件里应能找到本次标记");
        assert!(contents.contains("====="), "每条记录前应有时间戳分段头");
    }
}
