# AGENTS.md

`smallpt-gpu-rs` 是一个教学向的 Rust 桌面路径追踪器：wgpu / WGSL 负责交互式 GPU 渐进渲染，纯 Rust 的 CPU 实现是算法基准（也用于画面拾取与 `C` 键参考快照），egui 提供中文界面。`src/main.rs` 只启动窗口，可测试逻辑都在库 crate 中。要求 Rust ≥ 1.95（edition 2024），当前只在 Windows 上实测（Vulkan/DX12）。

## 先读什么

- 修改算法、GPU 资源、应用状态/同步、场景格式或扩展点前：读 [docs/architecture.md](docs/architecture.md) 的对应章节；它记录了数据流、布局表和扩展步骤，本文只强调高频易漏的约束。
- 查操作方式、功能边界和已知限制：[README.md](README.md)。按提交顺序学习实现：[docs/walkthrough.md](docs/walkthrough.md)。
- 定位代码从 `src/lib.rs` 的模块导出开始；测试写在各自源码内的 `#[cfg(test)] mod tests`，真实窗口验收脚本是 `examples/gui_qa.rs`。

## 必须保持的约束

- **CPU 与 GPU 同构**：`src/render/cpu.rs` 与 `src/render/shader.wgsl` 是同一算法的两套实现。改材质、采样、求交或发光逻辑时同步改两边，并保持随机数消耗顺序：每个样本在 `seed_for_pixel` 后先消耗两次抖动，再进入 `radiance`；其余顺序见 architecture §4.3。显示编码同理：`src/render/tonemap.rs` 与 WGSL 的 `present` 要一致。CPU 端还承担拾取与参考快照，不是可删除的后备代码。
- **GPU 布局是手工 ABI**：`GpuSphere`（48 B）、`GpuQuad`（80 B）、`GpuCamera`（64 B）和 `GpuGlobals`（对应 WGSL `Globals`，64 B）必须与 `shader.wgsl` 顶部逐字段一致。改字段时同步两端、编译期大小断言，以及 `gpu_struct_layouts_match_the_wgsl_contract` 的 `offset_of!` 断言。
- **同步与重置只有一条路径**：`SmallptApp::sync_after_ui` 统一处理上传与清空累积：场景（含相机）、种子、分辨率变化都会重置样本；色调映射、EV、Gamma 只重跑 `present`，保留样本（`GpuRenderer::set_tone_mapping`）。简单数值编辑直接改 `scene` / `settings`，由 `Scene` 比较和 `history.track` 自动发现；相机拖拽/连续滚轮/按住键移动由 `NavigationController` 提供显式分组 ID，走 `history.track_grouped`，整段手势只占一步撤销；复合行为优先走 `Action` → `apply_action`（路径追踪器切换/适配亮度是 `ui/right_panel` 直接调用 `SmallptApp` 方法的已知例外，见 architecture §6.3）。`ui/` 只画界面和收集动作，不直接管理 GPU 资源；新增会改变画面的状态时，把它接入这条同步路径。
- **忠实还原是默认值**：除非任务明确要求改算法，保留 `EPSILON = 0.01`、`MAX_DEPTH = 6`（最多 7 次表面命中）、漫反射不做俄罗斯轮盘赌、玻璃 IOR 1.5 与旧式 FOV 平面缩放；发光是否计入由 `last_bounce_was_specular` 门控。先看 architecture §4.4 区分「已修复的原版 bug」和「刻意保留的特征」，不要把这些看似怪异的保真项顺手改掉。
- **场景与测试联动**：`scenes/*.scn` 通过 `src/scene/library.rs` 的 `include_str!` 编进二进制，改动后需重新编译；新增内建场景要注册进 `BUILTIN_SCENES` 并更新库测试。扩展步骤见 architecture §9.1。
- **中文优先**：源码注释、模块/仓库文档、界面文案使用简体中文，保留解释「为什么」与原版取舍的注释；代码标识符用英文。

## 常用验证

在仓库根目录执行：

- `cargo run --release`：启动桌面程序。没有无界面 CLI；保存 PNG 用界面里的 `Ctrl+S`，或由代码调用 `GpuRenderer` 读回显示像素后走 `export::save_rgba_png`。
- 日常检查：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`；改公开 API 时补跑 `cargo doc --no-deps`。
- 改 CPU/GPU 共用算法后：`cargo test gpu_and_cpu_agree_for_cornell_statistically -- --nocapture`，通过时输出应包含 `[gpu] 适配器`。无可用适配器时 GPU 测试只打印 `跳过 GPU…` 就返回 `ok`，所以普通的 `cargo test` 全绿不代表 GPU 路径已经跑过；交付时说明这部分未验证。
- 改界面布局或交互后：`cargo run --release --example gui_qa`。它启动真实窗口、按帧注入事件，并按 `SCREENSHOTS` 表把截图写到 `target/qa/`，需要人工检查。脚本不硬编码坐标：点击位置从上一帧的布局矩形推导（`SmallptApp::qa_layout` / `qa_sphere_screen_position`），在关键状态节点用 `qa_snapshot` 断言状态（含右键菜单、显式模式切换与 Undo/Redo），失败即 panic；并非每次注入都有断言，保存/打开等原生文件对话框交互仍需人工核对。截图全部回调完成后窗口才关闭；断言失败、截图保存失败或回调超时都返回非零退出码。脚本固定 1480×920 逻辑窗口（关闭 `clamp_size_to_monitor_size`）以保证截图不随显示器漂移；新增关键控件时把它记进 `LayoutRects`，新增交互步骤时补一条断言并重跑。
- 性能改动：用 `cargo test --release gpu_benchmark_probe -- --ignored --nocapture` 在同一台机器上做前后对比；这个探针默认被 `cargo test` 忽略，不能拿 debug 构建或不同 GPU 的计时当作收益证据。
