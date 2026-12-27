//! 应用状态与行为：把场景编辑、GPU 渲染、撤销历史与界面粘合在一起。
//!
//! # 分层约定
//!
//! - `ui` 模块只负责「画」和收集用户操作，不直接管理 GPU 生命周期；
//! - `app` 负责「做什么」：切场景、撤销、保存 PNG、根据脏状态重建 GPU 资源；
//! - 渲染器 `render::gpu` 不依赖界面或历史，只接受渲染所需输入：场景（含相机与追踪
//!   语义）、分辨率、种子、显示参数（色调映射 / 曝光 / Gamma）、样本数与读回请求。
//!
//! # 一次界面刷新的完整流程
//!
//! ```text
//! 1. 处理键盘快捷键（相机移动、选球、撤销……）
//! 2. 画顶部栏、左右面板、视口；编辑操作直接改 `scene` / `settings`
//! 3. 统一处理菜单/按钮产生的 Action（打开文件、保存图片……）
//! 4. sync_after_ui：自动发现场景变化 → 记入历史 → 上传 GPU → 清空累积
//! 5. 推进渲染：按时间预算自适应地采样若干次，更新显示纹理
//! ```
//!
//! 之所以把「场景是否改变」做成**自动比较**，而不是要求每个控件记得调用
//! `notify_changed()`：少写很多易漏的样板代码，滑条、视角拖拽、撤销、菜单
//! 所有入口都会走同一条同步路径。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use eframe::egui;
use eframe::egui_wgpu;

use crate::export;
use crate::history::EditHistory;
use crate::math::Vec3;
use crate::navigation::{HeldNavigation, NavigationController};
use crate::render::gpu::{DEFAULT_SEED, GpuRenderer};
use crate::render::tonemap::{DEFAULT_EXPOSURE_EV, DEFAULT_GAMMA, ToneMap};
use crate::scene::{self, BuiltinScene, Scene, TracingMode};

/// 初始渲染宽度（4:3，兼顾画面与交互流畅度）。
pub(crate) const INITIAL_WIDTH: u32 = 960;
/// 初始渲染高度。
pub(crate) const INITIAL_HEIGHT: u32 = 720;
/// 界面允许的最小渲染边长。
pub(crate) const MIN_UI_DIMENSION: u32 = 160;
/// 界面允许的最大渲染边长（GpuRenderer 本身支持到 8192）。
pub(crate) const MAX_UI_DIMENSION: u32 = 2048;
/// 每帧自适应批处理（每批若干样本）的目标 GPU 耗时预算（毫秒）默认值。
pub const DEFAULT_FRAME_BUDGET_MS: f32 = 12.0;

/// 分辨率快捷预设（宽、高、说明）。
pub(crate) const RESOLUTION_PRESETS: &[(u32, u32, &str)] = &[
    (640, 480, "640 × 480 · 轻巧"),
    (800, 600, "800 × 600 · 经典"),
    (960, 720, "960 × 720 · 推荐"),
    (1024, 768, "1024 × 768 · 原版默认"),
    (1280, 960, "1280 × 960 · 高清"),
    (1600, 1200, "1600 × 1200 · 大图"),
    (1920, 1440, "1920 × 1440 · 海报"),
];

/// 左侧栏当前显示的页签。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeftTab {
    /// 场景库：内置场景卡片、简介、统计与还原。
    Scene,
    /// 对象页（按钮显示「球 N · 面 M」）：球体筛选列表与选中球体的属性编辑器。
    Objects,
}

/// 影响画面、但不需要重新采样就能生效的显示设置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplaySettings {
    pub tone_map: ToneMap,
    pub exposure_ev: f32,
    pub gamma: f32,
}

/// 渲染设置。宽高或种子变化会重启采样；色调映射参数只影响显示；
/// `frame_budget_ms` 只影响调度节奏。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub seed: u32,
    pub tone_map: ToneMap,
    pub exposure_ev: f32,
    pub gamma: f32,
    pub frame_budget_ms: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            width: INITIAL_WIDTH,
            height: INITIAL_HEIGHT,
            seed: DEFAULT_SEED,
            tone_map: ToneMap::Clamp,
            exposure_ev: DEFAULT_EXPOSURE_EV,
            gamma: DEFAULT_GAMMA,
            frame_budget_ms: DEFAULT_FRAME_BUDGET_MS,
        }
    }
}

impl RenderSettings {
    /// 提取只需重绘显示纹理的那部分参数。
    pub fn display(&self) -> DisplaySettings {
        DisplaySettings {
            tone_map: self.tone_map,
            exposure_ev: self.exposure_ev,
            gamma: self.gamma,
        }
    }
}

/// 当前场景来自哪里：内置场景 id，或用户打开的磁盘文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SceneSource {
    Builtin(&'static str),
    File(PathBuf),
}

/// 提示条的语义（决定颜色）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToastTone {
    Info,
    Success,
    Warn,
}

/// 屏幕底部临时出现的提示消息。
#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub text: String,
    pub tone: ToastTone,
    pub born: Instant,
}

/// 需要用户确认的错误弹窗内容。
#[derive(Clone, Debug)]
pub(crate) struct UiError {
    pub title: String,
    pub detail: String,
}

/// 「CPU 参考对照」弹窗里保存的一张静态快照。
pub(crate) struct CpuPreview {
    pub texture: egui::TextureHandle,
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub elapsed: Duration,
}

/// 上一帧各关键控件的矩形，由 ui 层在绘制对应面板时写入；自动验收脚本靠它在下一帧
/// 算点击位置。未绘制的面板字段可能保留更早一帧的值（例如专注模式下的左右栏），
/// 使用方不要假设每帧都会刷新。生产渲染路径不读它。
#[derive(Clone, Debug, Default)]
pub(crate) struct LayoutRects {
    /// 中央视口里等比缩放后的图片矩形。
    pub viewport_image: Option<egui::Rect>,
    /// 左栏「场景」页签按钮的矩形。
    pub scene_tab_button: Option<egui::Rect>,
    /// 这一帧已布局的全部场景卡片 `(id, 矩形)`（包括被滚动区裁剪的项，不保证只含可见项）。
    pub scene_cards: Vec<(&'static str, egui::Rect)>,
    /// 右侧「路径追踪器」三个选项按钮的矩形（每帧重写）。
    pub tracing_mode_buttons: Vec<(TracingMode, egui::Rect)>,
    /// 右侧面板整体矩形，供 QA 把滚轮事件送到可滚动区域。
    pub right_panel: Option<egui::Rect>,
    /// 右侧「相机」折叠头的矩形与当前展开状态。
    pub camera_section_header: Option<egui::Rect>,
    pub camera_section_open: bool,
    /// 视口右键菜单是否展开（由 `ui::viewport` 在上下文菜单闭包执行时标记）。
    pub context_menu_open: bool,
    /// 绘画感模式下方两个快捷按钮（只在 painterly 模式画出来时记录）。
    pub smallpaint_scene_button: Option<egui::Rect>,
    pub smallpaint_context_button: Option<egui::Rect>,
}

/// 给自动验收脚本（`examples/gui_qa.rs`）用的上一帧布局矩形。不是稳定 API。
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct QaLayout {
    pub viewport_image: Option<egui::Rect>,
    pub scene_tab_button: Option<egui::Rect>,
    pub scene_cards: Vec<(&'static str, egui::Rect)>,
    pub tracing_mode_buttons: Vec<(TracingMode, egui::Rect)>,
    pub right_panel: Option<egui::Rect>,
    pub camera_section_header: Option<egui::Rect>,
    pub camera_section_open: bool,
    pub context_menu_open: bool,
    pub smallpaint_scene_button: Option<egui::Rect>,
    pub smallpaint_context_button: Option<egui::Rect>,
}

/// 给自动验收脚本用的状态快照：在关键状态节点后用它断言结果（并非每一步都有断言）。
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct QaSnapshot {
    pub selected_sphere: Option<usize>,
    pub camera: crate::camera::Camera,
    pub active_gesture: Option<&'static str>,
    pub orbit_pivot: Option<Vec3>,
    pub vertical_fov_degrees: f32,
    pub running: bool,
    pub focus_mode: bool,
    pub help_open: bool,
    pub log_open: bool,
    pub left_tab_is_scene: bool,
    pub cpu_preview_open: bool,
    pub scene_id: Option<&'static str>,
    pub scene_title: String,
    pub tracing_mode: TracingMode,
    pub gamma: f32,
    pub smallpaint_native: bool,
    pub smallpaint_compat_scale: f32,
    pub context_menu_open: bool,
    pub toast: Option<String>,
}

/// 自动验收脚本的截图请求进度：只有每张截图都被请求、回调都完成且保存成功，才算通过。
///
/// 保存失败不会在回调里 panic，而是记录下来；窗口关闭后由 `gui_qa` 的 `main` 检查本结构并
/// 返回非零退出码。
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QaScreenshotTracker {
    requested: usize,
    completed: usize,
    failures: Vec<String>,
}

impl QaScreenshotTracker {
    /// 记录一次 `request_screenshot` 调用。
    pub fn record_request(&mut self) {
        self.requested += 1;
    }

    /// 记录一次截图回调的结果；失败消息会保留到最终校验。
    pub fn record_result(&mut self, result: Result<(), String>) {
        self.completed += 1;
        if let Err(message) = result {
            self.failures.push(message);
        }
    }

    /// 记录没有回调结果的失败（例如等待回调超时）。
    pub fn record_failure(&mut self, message: impl Into<String>) {
        self.failures.push(message.into());
    }

    pub fn requested(&self) -> usize {
        self.requested
    }

    pub fn completed(&self) -> usize {
        self.completed
    }

    /// 是否已经请求到预期数量，并且全部请求的回调都已返回。
    pub fn is_complete(&self, expected: usize) -> bool {
        self.requested >= expected && self.completed >= self.requested
    }

    /// 返回最终校验失败原因；全部成功时为 `None`。
    pub fn validation_error(&self, expected: usize) -> Option<String> {
        if self.requested != expected {
            return Some(format!(
                "截图请求数量不符：期望 {expected}，实际 {}",
                self.requested
            ));
        }
        if !self.failures.is_empty() {
            return Some(format!(
                "{} 张截图没有成功保存：{}",
                self.failures.len(),
                self.failures.join("；")
            ));
        }
        if self.completed != expected {
            return Some(format!(
                "截图回调未全部完成：期望 {expected}，实际 {}",
                self.completed
            ));
        }
        None
    }
}

/// 正在后台编码的图像导出任务（8 位 PNG / 16 位 PNG / 线性 HDR 共用这一条路径）。
///
/// 主线程只做了显存读回，最慢的编码与落盘在工作线程里；
/// 每帧用 [`SmallptApp::poll_png_save`] 轮询一次结果，完成后弹 Toast 或错误对话框。
pub(crate) struct PngSave {
    path: PathBuf,
    file_name: String,
    kind: ExportKind,
    width: u32,
    height: u32,
    samples: u32,
    receiver: Receiver<Result<(), String>>,
}

/// 可导出的图像格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportKind {
    /// 8 位 RGBA PNG：屏幕上看到的显示画面（原版 `toInt` 的等价物）。
    Png8,
    /// 16 位 RGB PNG：同样的显示编码，但保留 16 位精度。
    Png16,
    /// Radiance `.hdr`：线性显示值，走与显示相同的口径（经典 smallpt 先逐子像素
    /// clamp 再平均），未应用 EV/最终色调映射/Gamma；不承诺保留 >1 的动态范围。
    Hdr,
}

impl ExportKind {
    fn dialog_title(self) -> &'static str {
        match self {
            ExportKind::Png8 => "保存渲染结果（PNG）",
            ExportKind::Png16 => "导出 16 位 PNG（显示编码，16 位精度）",
            ExportKind::Hdr => {
                "导出线性 HDR（Radiance .hdr，线性显示值，不含 EV/最终色调映射/Gamma）"
            }
        }
    }

    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            ExportKind::Png8 | ExportKind::Png16 => ("PNG 图像", &["png"]),
            ExportKind::Hdr => ("Radiance HDR", &["hdr"]),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            ExportKind::Hdr => "hdr",
            _ => "png",
        }
    }

    fn file_name_suffix(self) -> &'static str {
        match self {
            ExportKind::Png8 => "",
            ExportKind::Png16 => "_16bit",
            ExportKind::Hdr => "_linear",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ExportKind::Png8 => "PNG",
            ExportKind::Png16 => "16 位 PNG",
            ExportKind::Hdr => "HDR",
        }
    }
}

/// 交给工作线程的像素数据：8 位 PNG 用显示纹理，其余用线性亮度。
enum ExportPixels {
    Display(Vec<u8>),
    Linear(Vec<Vec3>),
}

/// 界面通过按钮/菜单/快捷键发出的「动作」请求。
///
/// 数值编辑直接改字段；读写文件、切换场景、重置累积等复合操作走这里，统一在
/// `apply_action` 里处理。右侧栏切换路径追踪器与「适配亮度」是直接调用应用方法的
/// 显式例外（`set_tracing_mode` / `fit_smallpaint_compat_scale`），不经过本枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    LoadBuiltin(&'static str),
    RequestOpenScene,
    RequestSavePng,
    RequestSavePng16,
    RequestSaveHdr,
    RestoreScene,
    ResetView,
    Undo,
    Redo,
    ResetSamples,
    ToggleRunning,
    StepSample,
    FocusSelected,
    RerollSeed,
    OpenCpuPreview,
    ToggleFocusMode,
    OpenHelp,
    OpenAbout,
    OpenLog,
    Quit,
}

/// 整个桌面应用的全部状态。
pub struct SmallptApp {
    // ---------- 场景与编辑历史 ----------
    pub(crate) scene: Scene,
    /// 场景刚加载时的原样副本（未修改），用于「还原场景 / 还原视角」以及显示「已修改」。
    pub(crate) pristine: Scene,
    pub(crate) scene_source: SceneSource,
    pub(crate) scene_title: String,
    pub(crate) scene_blurb: String,
    pub(crate) history: EditHistory,
    /// 视口导航的会话状态：拖拽深度、锚点、显式环绕支点与撤销分组；不属于场景。
    pub(crate) navigation: NavigationController,
    pub(crate) selected_sphere: Option<usize>,
    pub(crate) left_tab: LeftTab,
    pub(crate) sphere_filter: String,
    pub(crate) reveal_selected: bool,
    pub(crate) nudge_step: f32,

    // ---------- 渲染状态 ----------
    pub(crate) settings: RenderSettings,
    /// 用户希望继续渲染吗？`true` 时每帧推进采样。
    pub(crate) running: bool,
    /// 目标采样数；0 表示无限细化，不自动停止。
    pub(crate) target_samples: u32,
    /// 暂停时也允许「单步」渲染一个样本（用于刷新编辑后的预览）。
    pub(crate) pending_single_step: bool,
    /// 场景/相机已改变，需要重新上传并清空累积。
    pub(crate) pending_scene_upload: bool,
    /// 下一次自动批处理期望采样几个样本；会根据实测耗时调整。
    pub(crate) next_batch: u32,
    /// 各批次墙钟耗时的累计（含 GPU 提交与同步等待，不含界面绘制和用户暂停/等待时间）。
    pub(crate) render_time: Duration,
    /// 最近一批样本的 GPU+同步耗时（毫秒）。
    pub(crate) last_batch_ms: f32,
    /// 最近一批样本包含几个样本。
    pub(crate) last_batch_samples: u32,

    // ---------- GPU 与 egui 贴图句柄 ----------
    pub(crate) gpu: GpuRenderer,
    pub(crate) render_state: egui_wgpu::RenderState,
    pub(crate) texture_id: egui::TextureId,
    pub(crate) registered_size: (u32, u32),
    /// 调整分辨率时换下了旧贴图；旧 TextureId 延迟到下一帧才释放，
    /// 因为当前帧的绘制指令可能还引用着它。
    pub(crate) deferred_texture_frees: Vec<egui::TextureId>,
    /// 顶栏 28 逻辑点品牌图标；与运行时窗口图标共用 `assets/app-icon.png`。
    pub(crate) brand_icon: egui::TextureHandle,
    pub(crate) applied_size: (u32, u32),
    pub(crate) applied_seed: u32,
    pub(crate) applied_display: DisplaySettings,
    pub(crate) adapter_name: String,
    pub(crate) backend_label: String,

    // ---------- 纯界面状态 ----------
    pub(crate) help_open: bool,
    pub(crate) about_open: bool,
    pub(crate) log_open: bool,
    pub(crate) log_level: log::LevelFilter,
    pub(crate) log_search: String,
    pub(crate) log_auto_scroll: bool,
    pub(crate) focus_mode: bool,
    pub(crate) toast: Option<Toast>,
    pub(crate) error: Option<UiError>,
    pub(crate) cpu_preview: Option<CpuPreview>,
    /// 有图像导出任务（8 位 PNG / 16 位 PNG / 线性 HDR）正在后台编码时为 `Some`；
    /// 同一时间只允许一个保存任务。
    pub(crate) pending_png_save: Option<PngSave>,
    /// 上一帧的关键控件矩形（见 [`LayoutRects`]）。
    pub(crate) layout_rects: LayoutRects,
}

impl SmallptApp {
    /// eframe 创建应用实例时调用：准备主题、GPU 资源与默认的康奈尔盒场景。
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self> {
        // 主程序入口已调用；这里再兜一次底，保证任何嵌入方创建应用时日志也能被采集。
        crate::logging::install();
        crate::ui::theme::install(&cc.egui_ctx);
        let brand_icon = crate::branding::load_texture(&cc.egui_ctx)?;

        let render_state = cc
            .wgpu_render_state
            .clone()
            .context("eframe 没有提供 wgpu 渲染状态（请确认启用了 wgpu 后端）")?;
        let info = render_state.adapter.get_info();
        let adapter_name = info.name.clone();
        let backend_label = format!("{:?}", info.backend);

        let default_scene = scene::default_scene();
        let scene = default_scene.load();
        let settings = RenderSettings::default();

        let mut gpu = GpuRenderer::new(
            Arc::new(render_state.device.clone()),
            Arc::new(render_state.queue.clone()),
            settings.width,
            settings.height,
        );
        gpu.set_seed(settings.seed);
        gpu.set_scene(&scene, settings.width, settings.height);
        let texture_id = render_state.renderer.write().register_native_texture(
            &render_state.device,
            gpu.display_view(),
            wgpu::FilterMode::Linear,
        );

        let applied_display = settings.display();
        log::info!("图形设备：{} · {}", adapter_name, backend_label);
        log::info!(
            "初始化渲染器：默认场景「{}」，{}×{}，种子 {}",
            default_scene.title,
            settings.width,
            settings.height,
            settings.seed
        );
        let navigation = NavigationController::new(&scene, settings.width, settings.height);
        Ok(Self {
            scene: scene.clone(),
            pristine: scene.clone(),
            scene_source: SceneSource::Builtin(default_scene.id),
            scene_title: default_scene.title.to_owned(),
            scene_blurb: default_scene.blurb.to_owned(),
            history: EditHistory::new(scene),
            navigation,
            selected_sphere: None,
            left_tab: LeftTab::Scene,
            sphere_filter: String::new(),
            reveal_selected: false,
            nudge_step: 1.0,

            settings: settings.clone(),
            running: true,
            target_samples: 0,
            pending_single_step: false,
            pending_scene_upload: false,
            next_batch: 1,
            render_time: Duration::ZERO,
            last_batch_ms: 0.0,
            last_batch_samples: 0,

            gpu,
            render_state,
            texture_id,
            registered_size: (settings.width, settings.height),
            deferred_texture_frees: Vec::new(),
            brand_icon,
            applied_size: (settings.width, settings.height),
            applied_seed: settings.seed,
            applied_display,
            adapter_name,
            backend_label,

            help_open: false,
            about_open: false,
            log_open: false,
            log_level: log::LevelFilter::Info,
            log_search: String::new(),
            log_auto_scroll: true,
            focus_mode: false,
            toast: None,
            error: None,
            cpu_preview: None,
            pending_png_save: None,
            layout_rects: LayoutRects::default(),
        })
    }

    /// 当前是否已经达到用户设置的目标采样数。
    pub(crate) fn is_complete(&self) -> bool {
        self.target_samples > 0 && self.gpu.sample_count() >= self.target_samples
    }

    // ---------- 给自动验收脚本的只读钩子（不是稳定 API） ----------

    /// 上一帧的布局矩形。
    #[doc(hidden)]
    pub fn qa_layout(&self) -> QaLayout {
        QaLayout {
            viewport_image: self.layout_rects.viewport_image,
            scene_tab_button: self.layout_rects.scene_tab_button,
            scene_cards: self.layout_rects.scene_cards.clone(),
            tracing_mode_buttons: self.layout_rects.tracing_mode_buttons.clone(),
            right_panel: self.layout_rects.right_panel,
            camera_section_header: self.layout_rects.camera_section_header,
            camera_section_open: self.layout_rects.camera_section_open,
            context_menu_open: self.layout_rects.context_menu_open,
            smallpaint_scene_button: self.layout_rects.smallpaint_scene_button,
            smallpaint_context_button: self.layout_rects.smallpaint_context_button,
        }
    }

    /// 当前状态快照。
    #[doc(hidden)]
    pub fn qa_snapshot(&self) -> QaSnapshot {
        QaSnapshot {
            selected_sphere: self.selected_sphere,
            camera: self.scene.camera.clone(),
            active_gesture: self.navigation.gesture_kind().map(|kind| kind.label()),
            orbit_pivot: self.navigation.orbit_pivot(),
            vertical_fov_degrees: self.scene.camera.vertical_fov_degrees(),
            running: self.running,
            focus_mode: self.focus_mode,
            help_open: self.help_open,
            log_open: self.log_open,
            left_tab_is_scene: self.left_tab == LeftTab::Scene,
            cpu_preview_open: self.cpu_preview.is_some(),
            scene_id: match &self.scene_source {
                SceneSource::Builtin(id) => Some(*id),
                SceneSource::File(_) => None,
            },
            scene_title: self.scene_title.clone(),
            tracing_mode: self.scene.tracing_mode,
            gamma: self.settings.gamma,
            smallpaint_native: self.scene.smallpaint_native,
            smallpaint_compat_scale: self.scene.smallpaint_compat_scale,
            context_menu_open: self.layout_rects.context_menu_open,
            toast: self.toast.as_ref().map(|toast| toast.text.clone()),
        }
    }

    /// 场景里第一个镜面球的下标（QA 点选用，默认康奈尔盒里就是那颗镜面球）。
    #[doc(hidden)]
    pub fn qa_first_specular_sphere(&self) -> Option<usize> {
        self.scene
            .spheres
            .iter()
            .position(|sphere| sphere.material == scene::Material::Specular)
    }

    /// 当前画面中心射线命中的统一图元下标（先球体后 Quad；QA 用来断言相机是否缩到了
    /// 房间外壳之外）。仅当命中的是球体时它才是球体列表下标；命中 Quad 时返回
    /// `spheres.len() + Quad 下标`。
    #[doc(hidden)]
    pub fn qa_center_hit_index(&self) -> Option<usize> {
        let (width, height) = self.gpu.size();
        let basis = self.scene.camera.basis(width, height);
        let ray = basis.ray(width / 2, height / 2, 0.0, 0.0);
        crate::render::cpu::intersect_scene(&self.scene, &ray).map(|hit| hit.index)
    }

    /// 把第 `index` 个球体的球心投影到**上一帧**的视口图片矩形里，返回屏幕坐标。
    /// 球心在相机后方或画面外时返回 `None`。
    #[doc(hidden)]
    pub fn qa_sphere_screen_position(&self, index: usize) -> Option<egui::Pos2> {
        let rect = self.layout_rects.viewport_image?;
        let sphere = self.scene.spheres.get(index)?;
        let (width, height) = self.gpu.size();
        let (px, py) = self
            .scene
            .camera
            .basis(width, height)
            .project(sphere.center)?;
        if px < 0.0 || py < 0.0 || px > width as f32 || py > height as f32 {
            return None;
        }
        Some(egui::pos2(
            rect.left() + px / width as f32 * rect.width(),
            rect.top() + py / height as f32 * rect.height(),
        ))
    }

    /// 顶部状态标签用的文字与颜色语义。
    pub(crate) fn state_label(&self) -> &'static str {
        if self.is_complete() {
            "已完成"
        } else if self.running {
            "渲染中"
        } else {
            "已暂停"
        }
    }

    /// 渲染开关（右侧主按钮、「渲染」菜单、右键菜单）的统一文案：按下它会做什么。
    ///
    /// 三处入口共用一个函数，免得某一处漏掉「已完成 → 重新开始」这个分支
    /// （右键菜单曾经就漏过：达标后仍显示「继续渲染」，按下去却从头采样）。
    pub(crate) fn toggle_running_label(&self) -> &'static str {
        if self.running {
            "暂停渲染"
        } else if self.is_complete() {
            "重新开始"
        } else {
            "继续渲染"
        }
    }

    /// 场景是否相对刚加载时被修改过。
    pub(crate) fn is_modified(&self) -> bool {
        self.scene != self.pristine
    }

    /// 界面切换路径追踪语义的唯一入口（由右侧栏按钮直接调用，不经 `Action`）。
    ///
    /// 普通 smallpt 场景（`smallpaint_native == false`）每次切入 smallpaint 绘画感时，
    /// 需要重新标定亮度：原版 smallpaint 把材质颜色当 0–255 用、漫反射带 0.1 魔法
    /// 系数并且最后 ÷255；普通 smallpt 的颜色在 0–1、光也按显式光采样标定。
    /// 这里先用低分辨率 CPU 预采样估算一个倍率写回 `Scene`，之后 CPU 与 GPU 都乘它。
    /// 这一步是同步 CPU 计算，结果会参与撤销；再次从其他语义切回 painterly 会重算。
    pub(crate) fn set_tracing_mode(&mut self, mode: TracingMode) {
        if self.scene.tracing_mode == mode {
            return;
        }
        if !self.scene.supports_tracing_mode(mode) {
            let message = format!(
                "当前是 smallpaint 原生场景，只适配 smallpaint 追踪器；切到「{}」会几乎全黑并把路径拖到 1024 层上限。请先载入普通 smallpt 场景。",
                mode.label()
            );
            log::warn!("{message}");
            self.set_toast(message, ToastTone::Warn);
            return;
        }
        self.scene.tracing_mode = mode;
        if mode == TracingMode::SmallpaintPainterly && !self.scene.smallpaint_native {
            self.fit_smallpaint_compat_scale();
        }
    }

    /// 为当前普通场景估算 smallpaint 通用绘画感的亮度倍率。
    ///
    /// 由 `set_tracing_mode` 在普通场景切入 painterly 时调用，也可由右侧栏「适配亮度」
    /// 按钮直接调用；这条 UI 快捷路径同样不经 `Action`。
    ///
    /// 只用 current-scene 的一次低分辨率 CPU 预采样（不碰 GPU 累积）。目标是把
    /// 「Clamp + 当前 Gamma」下的平均显示亮度对齐到约 0.45，接近原版 smallpaint
    /// 截图的整体亮度。重球场景会自动缩小预采样分辨率。
    pub(crate) fn fit_smallpaint_compat_scale(&mut self) {
        let heavy = self.scene.primitive_count() > 100;
        let longest = self.settings.width.max(self.settings.height).max(1) as f32;
        let max_side = if heavy { 24.0 } else { 48.0 };
        let factor = (max_side / longest).min(1.0);
        let width = ((self.settings.width as f32 * factor).round() as u32).max(8);
        let height = ((self.settings.height as f32 * factor).round() as u32).max(8);
        let samples = if heavy { 1 } else { 2 };

        let saved_scale = self.scene.smallpaint_compat_scale;
        self.scene.smallpaint_compat_scale = 1.0;
        let preview = crate::render::cpu::render_reference_parallel_display(
            &self.scene,
            width,
            height,
            samples,
            self.settings.seed,
        );
        let mean = if preview.is_empty() {
            0.0
        } else {
            preview
                .iter()
                .map(|color| f64::from((color.x + color.y + color.z) / 3.0))
                .sum::<f64>()
                / preview.len() as f64
        };
        let target = 0.45_f64.powf(f64::from(self.settings.gamma.clamp(0.05, 3.5)));
        if mean.is_finite() && mean > 1.0e-8 && target.is_finite() {
            let scale = (target / mean).clamp(1.0e-4, 1.0e4) as f32;
            self.scene.smallpaint_compat_scale = scale;
            log::info!(
                "smallpaint 通用绘画感亮度倍率：×{scale:.4}（预采样 {width}×{height}×{samples}，均值 {mean:.5}，Gamma {}）",
                self.settings.gamma
            );
            self.set_toast(
                format!("已切到 smallpaint 通用绘画感：按当前场景适配亮度 ×{scale:.2}（可继续调曝光/重新适配）"),
                ToastTone::Info,
            );
        } else {
            // 预采样全黑或数值异常：至少退回一个安全倍率，别把 0–1 场景再除 255。
            self.scene.smallpaint_compat_scale = saved_scale.max(1.0);
            log::warn!(
                "smallpaint 通用绘画感预采样均值为 0 或非有限，沿用亮度倍率 ×{}",
                self.scene.smallpaint_compat_scale
            );
            self.set_toast(
                "已切到 smallpaint 通用绘画感；预采样全黑，可手动调曝光或换场景",
                ToastTone::Warn,
            );
        }
    }

    /// 在屏幕底部弹出一条提示消息。
    pub(crate) fn set_toast(&mut self, text: impl Into<String>, tone: ToastTone) {
        self.toast = Some(Toast {
            text: text.into(),
            tone,
            born: Instant::now(),
        });
    }

    /// 处理一个来自界面的动作。
    pub(crate) fn apply_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::LoadBuiltin(id) => {
                if let Some(entry) = scene::library::find_builtin(id) {
                    self.load_builtin(entry);
                }
            }
            Action::RequestOpenScene => self.open_scene_dialog(ctx),
            Action::RequestSavePng => self.save_image_dialog(ctx, ExportKind::Png8),
            Action::RequestSavePng16 => self.save_image_dialog(ctx, ExportKind::Png16),
            Action::RequestSaveHdr => self.save_image_dialog(ctx, ExportKind::Hdr),
            Action::RestoreScene => {
                self.scene = self.pristine.clone();
                self.navigation
                    .reset_scene(&self.scene, self.settings.width, self.settings.height);
                self.selected_sphere = None;
                self.set_toast("已还原场景到刚加载时的样子（可以撤销）", ToastTone::Info);
            }
            Action::ResetView => {
                self.navigation.interrupt();
                self.scene.camera = self.pristine.camera.clone();
                self.set_toast("已恢复场景的初始视角（可以撤销）", ToastTone::Info);
            }
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::ResetSamples => {
                self.restart_sampling(ctx);
                self.set_toast("已清空累积，从头开始采样", ToastTone::Info);
            }
            Action::ToggleRunning => self.toggle_running(ctx),
            Action::StepSample => {
                if !self.running && !self.is_complete() {
                    self.pending_single_step = true;
                    ctx.request_repaint();
                }
            }
            Action::FocusSelected => self.focus_selected(ctx),
            Action::RerollSeed => self.reroll_seed(),
            Action::OpenCpuPreview => self.build_cpu_preview(ctx),
            Action::ToggleFocusMode => self.focus_mode = !self.focus_mode,
            Action::OpenHelp => self.help_open = true,
            Action::OpenAbout => self.about_open = true,
            Action::OpenLog => self.log_open = true,
            Action::Quit => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        ctx.request_repaint();
    }

    /// 切换到一个内置场景：重置相机/球体、历史与采样累积，并开始渲染。
    fn load_builtin(&mut self, entry: &'static BuiltinScene) {
        let scene = entry.load();
        let sphere_count = scene.spheres.len();
        let quad_count = scene.quads.len();
        self.scene = scene.clone();
        self.pristine = scene.clone();
        self.history.reset(scene);
        self.navigation
            .reset_scene(&self.scene, self.settings.width, self.settings.height);
        self.scene_source = SceneSource::Builtin(entry.id);
        self.scene_title = entry.title.to_owned();
        self.scene_blurb = entry.blurb.to_owned();
        self.selected_sphere = None;
        self.sphere_filter.clear();
        self.reveal_selected = false;
        self.pending_scene_upload = true;
        self.pending_single_step = false;
        self.running = true;
        log::info!(
            "切换到内置场景「{}」（{sphere_count} 个球体，{quad_count} 个 Quad）",
            entry.title
        );
        if entry.id == "smallpaint" {
            self.set_toast(
                "已切换到「smallpaint · 绘画感」；点右侧「原作显示（Gamma 1.0）」更接近原作",
                ToastTone::Success,
            );
        } else if entry.id == "complex" && self.settings.width > 800 {
            self.set_toast(
                format!(
                    "已切换到「{}」；783 个球体较重，建议把分辨率降到 640×480 左右",
                    entry.title
                ),
                ToastTone::Warn,
            );
        } else {
            self.set_toast(format!("已切换到「{}」", entry.title), ToastTone::Success);
        }
    }

    /// 从磁盘读取 `.scn` 并把它设为当前场景。
    fn load_scene_from_path(&mut self, path: &Path) -> std::result::Result<(), String> {
        let loaded = scene::load_scene(path).map_err(|error| error.to_string())?;
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .unwrap_or("外部场景")
            .to_owned();
        let blurb = format!("外部场景文件：{}", path.display());

        self.scene = loaded;
        self.pristine = self.scene.clone();
        self.history.reset(self.scene.clone());
        self.navigation
            .reset_scene(&self.scene, self.settings.width, self.settings.height);
        self.scene_source = SceneSource::File(path.to_path_buf());
        self.scene_title = title;
        self.scene_blurb = blurb;
        self.selected_sphere = None;
        self.sphere_filter.clear();
        self.reveal_selected = false;
        self.pending_scene_upload = true;
        self.pending_single_step = false;
        self.running = true;
        Ok(())
    }

    fn open_scene_dialog(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .set_title("打开 Smallpt 场景（.scn）")
            .add_filter("Smallpt 场景", &["scn"])
            .pick_file();
        let Some(path) = picked else {
            return;
        };
        match self.load_scene_from_path(&path) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("场景文件");
                log::info!("已加载外部场景：{}", path.display());
                self.set_toast(format!("已打开 {name}"), ToastTone::Success);
            }
            Err(message) => {
                log::error!("无法打开场景文件 {}：{message}", path.display());
                self.error = Some(UiError {
                    title: "无法打开场景文件".to_owned(),
                    detail: message,
                });
            }
        }
        ctx.request_repaint();
    }

    /// 给保存对话框用的默认文件名，例如 `smallpt_cornell_960x720_64spp.png`、
    /// `smallpt_cornell_960x720_64spp_linear.hdr`。
    fn default_image_name(&self, kind: ExportKind) -> String {
        let stem = match &self.scene_source {
            SceneSource::Builtin(id) => (*id).to_owned(),
            SceneSource::File(path) => path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("scene")
                .to_owned(),
        };
        let safe_stem: String = stem
            .chars()
            .map(|ch| {
                if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let (width, height) = self.gpu.size();
        format!(
            "smallpt_{safe_stem}_{width}x{height}_{}spp{}.{}",
            self.gpu.sample_count().max(1),
            kind.file_name_suffix(),
            kind.extension()
        )
    }

    /// 从累积缓冲读回与显示同口径的逐像素**线性显示值**。
    ///
    /// 经典 smallpt 模式先对 2×2 子像素均值逐通道 clamp 到 `[0, 1]` 再平均；这里
    /// 尚未应用 EV、最终色调映射和 Gamma，因此不承诺保留 >1 的动态范围。
    /// 16 位 PNG 与 HDR 导出用；8 位 PNG 走显示纹理，不经过这里。
    fn read_linear_image(&self) -> Vec<Vec3> {
        self.gpu.read_display_linear()
    }

    /// 「保存 / 导出」的统一入口：选路径 → 主线程读回 → 工作线程编码并原子落盘。
    ///
    /// 主线程只做显存读回（几毫秒），最慢的编码与写盘交给工作线程；
    /// 结果通过 [`Self::poll_png_save`] 每帧轮询，期间界面照常渲染。
    fn save_image_dialog(&mut self, ctx: &egui::Context, kind: ExportKind) {
        if self.pending_png_save.is_some() {
            self.set_toast("上一张图还在编码，请稍候再保存", ToastTone::Warn);
            ctx.request_repaint();
            return;
        }
        let (filter_name, extensions) = kind.filter();
        let picked = rfd::FileDialog::new()
            .set_title(kind.dialog_title())
            .add_filter(filter_name, extensions)
            .set_file_name(self.default_image_name(kind))
            .save_file();
        let Some(mut path) = picked else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension(kind.extension());
        }

        let (width, height) = self.gpu.size();
        let samples = self.gpu.sample_count();
        let display = self.settings.display();
        let pixels = match kind {
            ExportKind::Png8 => ExportPixels::Display(self.gpu.read_display_rgba8()),
            ExportKind::Png16 | ExportKind::Hdr => ExportPixels::Linear(self.read_linear_image()),
        };
        let (sender, receiver) = mpsc::channel();
        let job_path = path.clone();
        std::thread::spawn(move || {
            let result = match (&pixels, kind) {
                (ExportPixels::Display(rgba), ExportKind::Png8) => {
                    export::encode_png(width, height, rgba)
                }
                (ExportPixels::Linear(linear), ExportKind::Png16) => export::encode_png16(
                    width,
                    height,
                    &export::linear_to_rgb16(
                        linear,
                        display.tone_map,
                        display.exposure_ev,
                        display.gamma,
                    ),
                ),
                (ExportPixels::Linear(linear), ExportKind::Hdr) => {
                    export::encode_hdr(width, height, &export::flatten_linear(linear))
                }
                _ => Err("导出格式与像素数据不匹配".to_owned()),
            }
            .and_then(|bytes| {
                export::write_atomically(&job_path, &bytes)
                    .map_err(|error| format!("写入 {} 失败：{error}", kind.extension()))
            });
            // 发送失败只说明界面已退出，没什么可补救的。
            let _ = sender.send(result);
        });

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("图像")
            .to_owned();
        log::info!("开始在后台导出 {}：{}", kind.label(), path.display());
        self.set_toast(format!("正在编码并保存 {file_name}…"), ToastTone::Info);
        self.pending_png_save = Some(PngSave {
            path,
            file_name,
            kind,
            width,
            height,
            samples,
            receiver,
        });
        ctx.request_repaint();
    }

    /// 每帧轮询后台导出：完成就弹 Toast / 错误对话框，未完成就请求下一帧。
    pub(crate) fn poll_png_save(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.pending_png_save else {
            return;
        };
        let finished = match job.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err("后台编码线程意外退出".to_owned())),
            Err(TryRecvError::Empty) => None,
        };
        let Some(result) = finished else {
            // 还在编码：请求下一帧继续轮询，别让界面停在没有重绘的状态。
            ctx.request_repaint();
            return;
        };
        let job = self
            .pending_png_save
            .take()
            .expect("刚确认有保存任务在等待");
        match result {
            Ok(()) => {
                log::info!("已保存 {}：{}", job.kind.label(), job.path.display());
                self.set_toast(
                    format!(
                        "已保存 {} · {}×{} · {} spp",
                        job.file_name, job.width, job.height, job.samples
                    ),
                    ToastTone::Success,
                );
            }
            Err(message) => {
                log::error!("无法保存图像 {}：{message}", job.path.display());
                self.error = Some(UiError {
                    title: "无法保存图像".to_owned(),
                    detail: message,
                });
            }
        }
        ctx.request_repaint();
    }

    /// 撤销一步。
    fn undo(&mut self) {
        let mut working = self.scene.clone();
        let undone = self.history.undo(&mut working);
        self.navigation.interrupt();
        if undone {
            self.scene = working;
            self.pending_scene_upload = true;
            self.set_toast("已撤销", ToastTone::Info);
        }
    }

    /// 重做一步。
    fn redo(&mut self) {
        let mut working = self.scene.clone();
        let redone = self.history.redo(&mut working);
        self.navigation.interrupt();
        if redone {
            self.scene = working;
            self.pending_scene_upload = true;
            self.set_toast("已重做", ToastTone::Info);
        }
    }

    /// 清空累积并从样本 0 重新开始采样。
    fn restart_sampling(&mut self, ctx: &egui::Context) {
        self.gpu.clear_accumulation();
        self.render_time = Duration::ZERO;
        self.last_batch_ms = 0.0;
        self.last_batch_samples = 0;
        self.next_batch = 1;
        self.pending_single_step = false;
        self.running = true;
        log::info!("采样已清空，从样本 0 重新开始");
        ctx.request_repaint();
    }

    /// 主按钮 / 空格键的行为：暂停 ↔ 继续；若已经完成目标则重新开始。
    fn toggle_running(&mut self, ctx: &egui::Context) {
        if self.running {
            self.running = false;
            log::info!("渲染已暂停");
            self.set_toast("已暂停渲染（空格继续）", ToastTone::Info);
        } else if self.is_complete() {
            self.restart_sampling(ctx);
            self.set_toast("重新开始采样", ToastTone::Info);
        } else {
            self.running = true;
            log::info!("继续渲染");
        }
        ctx.request_repaint();
    }

    /// 在列表里前后切换选中的球体（首尾循环）。
    pub(crate) fn select_adjacent(&mut self, delta: i32) {
        let count = self.scene.spheres.len();
        if count == 0 {
            return;
        }
        let index = match self.selected_sphere {
            Some(current) => {
                let count = count as i32;
                (((current as i32 + delta) % count + count) % count) as usize
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    count - 1
                }
            }
        };
        self.selected_sphere = Some(index);
        self.left_tab = LeftTab::Objects;
        self.reveal_selected = true;
    }

    /// 把相机拉到选中球体正前方（保持当前观察方向；距离为 `半径 × 3.2`，
    /// 再夹到 `3.0..=800.0`）。
    ///
    /// 半径大于 500 的球（如房间墙壁用的巨型球）不适合当聚焦对象，会给出提示并保持不动。
    fn focus_selected(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected_sphere else {
            self.set_toast("先在画面里点选一个球体，或按 [ / ] 选择", ToastTone::Info);
            return;
        };
        let Some(sphere) = self.scene.spheres.get(index) else {
            self.selected_sphere = None;
            return;
        };
        if sphere.radius > 500.0 {
            self.set_toast(
                "这个球体是房间的墙壁（半径太大），不适合聚焦",
                ToastTone::Warn,
            );
            return;
        }

        self.navigation.interrupt();
        let forward = self.scene.camera.axes().forward;
        let distance = (sphere.radius * 3.2).clamp(3.0, 800.0);
        let center = sphere.center;
        self.scene.camera.origin = center - forward * distance;
        self.scene.camera.look_at(center);
        self.set_toast(format!("已聚焦到球体 #{index}"), ToastTone::Info);
        ctx.request_repaint();
    }

    /// 用当前时间混合出一个新的随机种子（不引入额外随机数依赖）。
    fn reroll_seed(&mut self) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let mixed = (nanos as u32) ^ ((nanos >> 32) as u32).rotate_left(13) ^ 0x9E37_79B9;
        self.settings.seed = if mixed == 0 { 1 } else { mixed };
        log::info!("已换一组随机种子：{}", self.settings.seed);
        self.set_toast(
            format!("已换一组随机种子：{}", self.settings.seed),
            ToastTone::Info,
        );
    }

    /// 用 CPU 参考实现渲染一张低分辨率小图，放进「CPU 参考对照」弹窗。
    ///
    /// 分辨率会自动缩小（图元多的场景更小），避免教学对照按钮把界面卡住太久：
    /// 普通场景约 240×180 / 4 spp，复杂场景约 144×108 / 1 spp。
    /// 渲染走 `render_reference_parallel_display`（显示口径版，与单线程显示版逐位相同的
    /// 按行分片）。
    fn build_cpu_preview(&mut self, ctx: &egui::Context) {
        let heavy_scene = self.scene.primitive_count() > 100;
        let max_side = if heavy_scene { 144.0 } else { 240.0 };
        let scale = (max_side / self.settings.width.max(self.settings.height) as f32).min(1.0);
        let width = ((self.settings.width as f32 * scale).round() as u32).max(16);
        let height = ((self.settings.height as f32 * scale).round() as u32).max(16);
        let samples = if heavy_scene { 1 } else { 4 };

        let started = Instant::now();
        // display 并行版与单线程显示版逐位相同，只是按行分片到各线程；复杂场景的快照不再卡界面。
        // 用 display 版让经典 smallpt 的 2×2 子像素 clamp 与 GPU 显示一致。
        let linear = crate::render::cpu::render_reference_parallel_display(
            &self.scene,
            width,
            height,
            samples,
            self.settings.seed,
        );
        let elapsed = started.elapsed();
        let display = self.settings.display();
        let colors: Vec<egui::Color32> = linear
            .iter()
            .map(|color| {
                let [r, g, b] = crate::render::tonemap::encode_rgb8(
                    *color,
                    display.tone_map,
                    display.exposure_ev,
                    display.gamma,
                );
                egui::Color32::from_rgb(r, g, b)
            })
            .collect();
        let image = egui::ColorImage::new([width as usize, height as usize], colors);
        let texture = ctx.load_texture("smallpt-cpu-preview", image, egui::TextureOptions::LINEAR);
        self.cpu_preview = Some(CpuPreview {
            texture,
            width,
            height,
            samples,
            elapsed,
        });
        log::info!("CPU 参考快照完成：{width}×{height} × {samples} spp，用时 {elapsed:.2?}");
        self.set_toast(
            format!("CPU 参考快照完成：{width}×{height} × {samples} spp，用时 {elapsed:.2?}"),
            ToastTone::Info,
        );
    }

    /// 延迟释放被替换下来的 egui 贴图（见字段注释）。
    pub(crate) fn free_retired_textures(&mut self) {
        if self.deferred_texture_frees.is_empty() {
            return;
        }
        let mut renderer = self.render_state.renderer.write();
        for id in self.deferred_texture_frees.drain(..) {
            renderer.free_texture(&id);
        }
    }

    fn reregister_texture(&mut self) {
        let new_id = self.render_state.renderer.write().register_native_texture(
            &self.render_state.device,
            self.gpu.display_view(),
            wgpu::FilterMode::Linear,
        );
        let old = std::mem::replace(&mut self.texture_id, new_id);
        self.deferred_texture_frees.push(old);
        self.registered_size = self.gpu.size();
    }

    /// 每帧 UI 结束后调用：自动检测场景/设置变化，把该同步给 GPU 的全部同步过去。
    pub(crate) fn sync_after_ui(&mut self, ctx: &egui::Context) {
        let was_complete = self.is_complete();
        let now = Instant::now();
        // 右键取消的请求要在本帧记账前清掉，否则恢复后的相机会被误记成一次新编辑。
        if self.navigation.take_group_cancel() && self.history.cancel_group(&self.scene) {
            self.pending_scene_upload = true;
        }
        let group = self.navigation.history_group();
        if self.history.track_grouped(&self.scene, now, group) {
            self.pending_scene_upload = true;
        }
        if self.navigation.take_group_close() {
            self.history.end_group();
        }
        if let Some(index) = self.selected_sphere
            && index >= self.scene.spheres.len()
        {
            self.selected_sphere = None;
        }

        let size = (self.settings.width, self.settings.height);
        let size_changed = self.applied_size != size;
        let seed_changed = self.applied_seed != self.settings.seed;
        if self.pending_scene_upload || size_changed || seed_changed {
            self.gpu.set_seed(self.settings.seed);
            self.gpu.set_scene(&self.scene, size.0, size.1);
            if self.registered_size != size {
                self.reregister_texture();
            }
            self.applied_size = size;
            self.applied_seed = self.settings.seed;
            self.pending_scene_upload = false;
            self.render_time = Duration::ZERO;
            self.last_batch_ms = 0.0;
            self.last_batch_samples = 0;
            self.next_batch = 1;

            if was_complete {
                // 已完成目标后继续编辑，视为想重新开始收敛。
                self.running = true;
            } else if !self.running {
                // 暂停中编辑：给 1 个样本的新预览，但仍然保持暂停。
                self.pending_single_step = true;
            }
            // 场景/相机/种子/分辨率变了，旧的 CPU 对照快照不再对应当前画面。
            self.cpu_preview = None;
            ctx.request_repaint();
        }

        let display = self.settings.display();
        if display != self.applied_display {
            self.gpu
                .set_tone_mapping(display.tone_map, display.exposure_ev, display.gamma);
            self.applied_display = display;
            self.cpu_preview = None;
            ctx.request_repaint();
        }
    }

    /// 每帧最后一步：推进渲染（或在暂停时完成一次「单步预览」）。
    pub(crate) fn render_step(&mut self, ctx: &egui::Context) {
        if self.running && self.is_complete() {
            self.running = false;
        }
        let rendering = self.running;
        if !rendering && !self.pending_single_step {
            return;
        }

        let mut request = if rendering { self.next_batch.max(1) } else { 1 };
        if self.target_samples > 0 {
            let remaining = self.target_samples.saturating_sub(self.gpu.sample_count());
            request = request.min(remaining.max(1));
        }

        let start = Instant::now();
        self.gpu.render_samples(request);
        let elapsed = start.elapsed();
        self.render_time += elapsed;
        self.last_batch_ms = elapsed.as_secs_f32() * 1000.0;
        self.last_batch_samples = request;
        self.pending_single_step = false;

        if rendering {
            // 自适应批大小：让每批的 GPU 时间贴近 frame_budget_ms。
            // 系数夹在 [0.5, 4] 内避免剧烈震荡；下一批限制在 1..=512 个样本。
            let budget = self.settings.frame_budget_ms.clamp(2.0, 60.0);
            let measured = self.last_batch_ms.max(0.05);
            let scale = (budget / measured).clamp(0.5, 4.0);
            let next = (self.next_batch.max(1) as f32 * scale).round() as u32;
            self.next_batch = next.clamp(1, 512);

            if self.target_samples > 0 && self.gpu.sample_count() >= self.target_samples {
                self.running = false;
                log::info!("已达到目标 {} spp，渲染自动暂停", self.target_samples);
                self.set_toast(
                    format!("已达到目标 {} spp，渲染自动暂停", self.target_samples),
                    ToastTone::Success,
                );
            }
        }
        // 无论继续渲染还是暂停预览，都请求下一帧：前者为了持续采样，后者为了让新贴图显示出来。
        ctx.request_repaint();
    }

    /// 处理所有键盘快捷键与「按住」类相机操作。
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};

        self.navigation.tick(Instant::now());
        self.navigation.observe_camera(&self.scene.camera);

        let save = ctx
            .input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S)));
        let open = ctx
            .input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::O)));
        let quit = ctx
            .input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Q)));

        // 有弹窗时，快捷键只负责关闭弹窗，避免误触后面的操作。
        if self.help_open
            || self.about_open
            || self.log_open
            || self.error.is_some()
            || self.cpu_preview.is_some()
        {
            self.navigation.release_held_keys();
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.help_open = false;
                self.about_open = false;
                self.log_open = false;
                self.error = None;
                self.cpu_preview = None;
            } else if self.help_open
                && ctx.input(|i| i.key_pressed(Key::F1) || i.key_pressed(Key::H))
            {
                self.help_open = false;
            } else if self.log_open && ctx.input(|i| i.key_pressed(Key::F12)) {
                self.log_open = false;
            }
            return;
        }

        if save {
            self.apply_action(Action::RequestSavePng, ctx);
            return;
        }
        if open {
            self.apply_action(Action::RequestOpenScene, ctx);
            return;
        }
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // 正在输入框里打字（如球体筛选、数字编辑）时，单键快捷键全部让路。
        if ctx.egui_wants_keyboard_input() {
            self.navigation.release_held_keys();
            return;
        }

        let mut redo_modifiers = Modifiers::COMMAND;
        redo_modifiers.shift = true;
        let redo = ctx.input_mut(|i| {
            i.consume_shortcut(&KeyboardShortcut::new(redo_modifiers, Key::Z))
                || i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Y))
        });
        let undo = !redo
            && ctx.input_mut(|i| {
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z))
            });
        let toggle_focus = ctx
            .input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::B)));
        if redo {
            self.apply_action(Action::Redo, ctx);
            return;
        }
        if undo {
            self.apply_action(Action::Undo, ctx);
            return;
        }
        if toggle_focus {
            self.apply_action(Action::ToggleFocusMode, ctx);
        }

        let (space, r, f, c, home, h, f1, f12, esc, prev_obj, next_obj) = ctx.input(|i| {
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::R),
                i.key_pressed(Key::F),
                i.key_pressed(Key::C),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::H),
                i.key_pressed(Key::F1),
                i.key_pressed(Key::F12),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::OpenBracket),
                i.key_pressed(Key::CloseBracket),
            )
        });
        if h || f1 {
            self.help_open = true;
        }
        if f12 {
            self.log_open = true;
        }
        if space {
            self.toggle_running(ctx);
        }
        if r {
            self.restart_sampling(ctx);
            self.set_toast("采样已重置，从头开始累积", ToastTone::Info);
        }
        if f {
            self.focus_selected(ctx);
        }
        if c {
            self.apply_action(Action::OpenCpuPreview, ctx);
        }
        if home {
            self.navigation.interrupt();
            self.scene.camera = self.pristine.camera.clone();
            ctx.request_repaint();
        }
        if prev_obj {
            self.select_adjacent(-1);
        }
        if next_obj {
            self.select_adjacent(1);
        }
        if esc {
            if self.focus_mode {
                self.focus_mode = false;
            } else if self.selected_sphere.is_some() {
                self.selected_sphere = None;
            }
        }

        if self.help_open
            || self.about_open
            || self.log_open
            || self.error.is_some()
            || self.cpu_preview.is_some()
        {
            self.navigation.release_held_keys();
            return;
        }

        // ---------- 按住生效的相机 / 球体操作 ----------
        let held = ctx.input(|i| {
            (
                i.stable_dt,
                i.modifiers.shift,
                i.modifiers.command || i.modifiers.alt,
                i.key_down(Key::W),
                i.key_down(Key::S),
                i.key_down(Key::A),
                i.key_down(Key::D),
                i.key_down(Key::Q),
                i.key_down(Key::E),
                i.key_down(Key::ArrowLeft),
                i.key_down(Key::ArrowRight),
                i.key_down(Key::ArrowUp),
                i.key_down(Key::ArrowDown),
                i.key_down(Key::PageUp),
                i.key_down(Key::PageDown),
            )
        });
        let (dt, shift, blocked, w, s, a, d, q, e, left, right, up, down, page_up, page_down) =
            held;
        if blocked {
            self.navigation.release_held_keys();
            return;
        }

        let mut moved = self.navigation.handle_held(
            &mut self.scene.camera,
            HeldNavigation {
                forward: (i32::from(w) - i32::from(s)) as f32,
                strafe: (i32::from(d) - i32::from(a)) as f32,
                lift: (i32::from(e) - i32::from(q)) as f32,
                // Shift+方向键仍然微调选中球体；单独的箭头负责原地环顾。
                turn: if shift {
                    0.0
                } else {
                    (i32::from(left) - i32::from(right)) as f32
                },
                look_up: if shift {
                    0.0
                } else {
                    (i32::from(up) - i32::from(down)) as f32
                },
                fast: shift,
            },
            dt,
        );

        if shift {
            // Shift + 方向键：在相机平行画面内微调选中球体；Shift + PgUp/PgDn 沿世界 Y 轴。
            if let Some(index) = self.selected_sphere
                && let Some(sphere) = self.scene.spheres.get_mut(index)
            {
                let axes = self.scene.camera.axes();
                let step = self.nudge_step;
                let x = (i32::from(right) - i32::from(left)) as f32 * step;
                let y = (i32::from(up) - i32::from(down)) as f32 * step;
                let z = (i32::from(page_up) - i32::from(page_down)) as f32 * step;
                let delta = axes.right * x + axes.up * y + Vec3::Y * z;
                if delta != Vec3::ZERO {
                    sphere.center += delta;
                    moved = true;
                }
            }
        }

        if moved {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for SmallptApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::ui::draw(self, ui);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        crate::ui::theme::BG_DEEP.to_normalized_gamma_f32()
    }
}

#[cfg(test)]
mod tests {
    use super::QaScreenshotTracker;

    #[test]
    fn qa_screenshot_tracker_requires_every_callback_and_reports_failures() {
        let mut tracker = QaScreenshotTracker::default();
        assert!(
            tracker
                .validation_error(1)
                .is_some_and(|message| message.contains("请求数量不符"))
        );

        tracker.record_request();
        assert!(!tracker.is_complete(1));
        assert!(
            tracker
                .validation_error(1)
                .is_some_and(|message| message.contains("回调未全部完成"))
        );
        tracker.record_result(Ok(()));
        assert!(tracker.is_complete(1));
        assert_eq!(tracker.validation_error(1), None);

        tracker.record_request();
        tracker.record_result(Err("磁盘已满".to_owned()));
        assert!(tracker.is_complete(2));
        let error = tracker.validation_error(2).expect("保存失败必须让校验失败");
        assert!(error.contains("磁盘已满"), "应保留具体失败原因：{error}");

        tracker.record_failure("等待截图回调超时");
        let error = tracker.validation_error(2).expect("超时也必须让校验失败");
        assert!(error.contains("等待截图回调超时"));
        assert_eq!((tracker.requested(), tracker.completed()), (2, 2));
    }
}
