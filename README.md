# smallpt-gpu-rs

**用 Rust 从零重写的 SmallptGPU 教学级路径追踪演示。**
保留原版那套短小精悍的蒙特卡洛路径追踪算法，把渲染内核移植到现代的
**wgpu / WGSL 计算着色器**，重新设计了 **egui 中文界面**、快捷键与菜单，
并配上一份与 GPU 逐句对应的 **CPU 参考实现**、丰富的中文注释和可复现的测试。

`Rust 2024` · `wgpu 30` · `egui / eframe 0.38` · `MIT`（smallpaint 衍生部分为 `MITNC-1.0`）

![Smallpt GPU · Rust 主界面](docs/images/main.png)

> 上图：960×720 的康奈尔盒在真实窗口里渐进累积到约 800 spp 时的样子。
> 界面与快捷键的完整说明见下文；设计原理见 [docs/architecture.md](docs/architecture.md)，
> 想跟着提交顺序读源码可以从 [docs/walkthrough.md](docs/walkthrough.md) 开始。

## 这是什么

- **算法血统**：smallpt（Kevin Beason, 2008）→ SmallptGPU2（David Bucciarelli, 2009）→
  本仓库作者的 smallptGPU-Py → 本项目。算法忠实还原：三种材质、直接光采样、发光门控、
  玻璃菲涅耳概率选择、7 次表面交互上限、逐样本累积。
- **smallpaint 绘画感体验**：普通 smallpt 场景可在右侧「路径追踪器」的「显式光采样 /
  原版 smallpt / smallpaint」之间切换；原生 smallpaint 场景只开放 smallpaint 模式。
  smallpaint 模式复刻 Károly Zsolnai-Fehér 的
  [smallpaint](https://github.com/twominutepapers/smallpaint) painterly bug：
  相关 Halton 维度、未旋转且未归一化的半球采样，以及由此触发的原版「单位方向假设」
  球面求交假命中。内置第 17 个场景 `smallpaint` 是它的 10 球原作场景；其它 smallpt
  场景也可以切过去，会启用自动亮度标定的「通用绘画感」兼容规则。详见
  [architecture §4.6](docs/architecture.md)。这是有意的 bug 复刻，不是无偏渲染。
- **有限面积平面与矩形面光源**：除球体外新增 `Quad` 图元（`origin + edge_u + edge_v`
  的有限平行四边形，双面、可发光），可拼出房间、方块和矩形灯。第 18 个内置场景
  `quad_cornell` 用 Quad 拼出房间与带灯口的天花板、1 块与天花板齐平的发光 Quad 当顶灯，再放入镜面球与玻璃球；
  详见 [architecture §4.7](docs/architecture.md)。对象编辑器目前仍只编辑球体，Quad 先参与渲染。
- **内置场景来源清楚地分组**：10 个 Kevin Beason 的原文（`smallpt.cpp` 原版康奈尔盒 +
  `extraScenes.txt` 的 8 个场景及 vista 声明对照）、6 个 David Bucciarelli 的
  SmallptGPU 社区移植示例场景、1 个 Károly Zsolnai-Fehér 的 smallpaint 绘画感场景，
  以及 1 个本项目原创的 Quad 有限平面示例分开标注；详见 [docs/scenes.md](docs/scenes.md)。
- **不再需要旧 SDK**：用 `wgpu` + WGSL 取代 OpenCL C 与 GLUT。Windows 上经 Vulkan 或
  DX12 在 GPU 上运行；不需要安装任何厂商 SDK，`cargo run --release` 即可。
- **全新界面与交互**：场景卡片、球体编辑器、画面里点击选球、自由相机导航
  （中键原地环顾、Shift+中键平移、Ctrl+中键/滚轮推拉、Alt+中键绕可见表面支点环绕、右键菜单）、自适应帧预算、
  目标采样数、撤销/重做、色调映射、路径追踪器切换、实时统计、CPU 对照快照、PNG 导出、快捷键帮助表。
- **按独立桌面程序的方式启动**：release 的单个 exe 使用 Windows GUI 子系统，双击/启动
  都不会附带命令行窗口；原本打到控制台的日志收进「帮助 → 运行日志…」（`F12`）。
  资源管理器与任务栏里都显示正式的应用图标；窗口每次按当前显示器逻辑尺寸的 85% 打开，
  并以外框中心对齐屏幕中心。
- **为了学习而写**：中文模块文档与逐段注释；纯 Rust CPU 参考实现可以逐行对照
  WGSL；同一种子下两条路径使用**相同的随机数与采样顺序**，并有自动对拍测试。
- **可复现、可验证**：205 个单元测试（204 个通过 + 1 个 ignored 性能探针）、20 张“真实窗口 + 注入事件”的界面验收截图（关键状态节点带断言，无断言步骤需结合截图人工核对，仍有未覆盖交互）、
  一个手动 GPU 性能探针；每个提交都是可编译、可测试的小里程碑。

## 界面预览

| 球体编辑 + 画面拾取 | CPU 参考对照（`C` 键） |
|---|---|
| ![选中镜面球后打开对象编辑器](docs/images/objects.png) | ![CPU 参考对照快照](docs/images/cpu_reference.png) |

| 相机与导航面板（`Home` 后展开） | 快捷键与操作 |
|---|---|
| ![相机与导航面板](docs/images/camera_panel.png) | ![快捷键与操作](docs/images/help.png) |

![专注模式（Ctrl+B）：隐藏左右侧栏，把画面留给渲染结果](docs/images/focus.png)

![smallpaint 绘画感模式：右侧切到 smallpaint 并点击「原作显示（Gamma 1.0）」](docs/images/smallpaint.png)

普通场景同样能切：下面的康奈尔盒由「通用绘画感」兼容模式渲染（自动预采样得到 ×0.06 亮度倍率）：

![普通康奈尔盒的 smallpaint 通用绘画感兼容模式](docs/images/smallpaint_compat.png)

新增的 Quad 有限平面示例场景：Quad 拼出房间与带灯口的天花板、发光 Quad 与天花板齐平作矩形顶灯，球体仍用原来的镜面/玻璃材质（GPU 960×720，512 spp）：

![Quad 有限平面康奈尔盒](docs/images/quad_cornell.png)

<details>
<summary>一张 960×720、2048 spp 的康奈尔盒成图（点击展开）</summary>

![康奈尔盒 2048 spp](docs/images/cornell_960x720.png)

</details>

## 快速开始

### 前置要求

- Windows 10/11，支持 Vulkan 或 DirectX 12 的显卡驱动（本机实测：NVIDIA GeForce RTX 4060
  Laptop GPU，Vulkan，驱动 595.97）。
- **Rust 1.95 或更新**（`eframe 0.38` 的最低要求）。仓库用 `rust-toolchain.toml` 钉在
  实测版本 `1.100.1`（edition 2024），rustup 会自动安装。
- 首次构建需要联网拉取 crates（`Cargo.lock` 已提交）。

### 运行

```powershell
cd smallpt-gpu-rs
cargo run --release
```

或先构建再直接启动：

```powershell
cargo build --release
.\target\release\smallpt-gpu-rs.exe
```

启动后默认打开 **康奈尔盒**（960×720、无限细化、目标帧预算 12 ms），并自动开始渐进采样。
界面依赖 egui / eframe 的**系统字体回退**显示中文（Windows 用 DirectWrite），仓库不需要
内置字体文件。Linux / macOS 的代码路径是跨平台的，但本项目只在 Windows 上实测过。

> 当前版本**没有**独立的命令行无界面渲染模式（按需求选择）；保存成图请用界面里的
> `Ctrl+S` / 「文件 → 保存 PNG…」，或在测试/示例里调用 `GpuRenderer` 与 `export::save_rgba_png`。

### 体验 smallpaint 绘画感

1. `cargo run --release` 启动；在左侧场景页底部点 **「smallpaint 绘画感」**（或右侧
   「路径追踪器」点 `smallpaint` → 「载入 smallpaint 原作场景」）。
2. 点右侧出现的 **「原作显示（Gamma 1.0）」**：原作没有色调映射，直接写 0–255 的
   显示值；这一步会切到 Clamp / EV 0 / Gamma 1.0。不点也能看，只是 Gamma 2.2 会更亮。
3. 让它继续累积；几十到几百 spp 后，红绿墙、镜面球和玻璃球上的油画笔触会越来越明显。
   这个原生场景使用 0–255 材质和 0.0001 半径点光源，只适配 smallpaint 语义，因此
   「显式光采样 / 原版 smallpt」按钮在此时会禁用并给出说明：硬切过去会被经典模式当成
   大于 1 的反照率（俄罗斯轮盘概率恒大于 1，路径拖到 1024 层保险丝），又几乎撞不到点
   光源，结果极慢且全黑。要对比其他追踪器，请先在左侧选一个普通 smallpt 场景——
   普通场景仍可自由切换三种模式。（「原作显示」改的是全局显示设置；切回普通场景后
   若觉得偏暗，可把 Gamma 调回 2.2。）
4. 原作图是 900×900 正方形；本项目默认 960×720 会保持垂直 90° 并横向多露出一点侧墙。
   想把构图调回原作画面，可把分辨率改成 720×720 或 900×900。
5. **其他场景也能试**：切到任意普通 smallpt 场景，右侧「路径追踪器」点 `smallpaint`，
   会进入「通用绘画感」并自动预采样一个亮度倍率；右侧「适配亮度」可再算一次。
   它保留同样的采样 bug，但会按普通场景修正法线朝向、巨型球求交和漫反射倍率；
   观感会因场景而异，玻璃/镜面复杂的场景可能比 `smallpaint` 原景更“野”。

### 启动行为与运行日志

- **不再弹控制台**：`src/main.rs` 在 Windows 上启用 `windows_subsystem = "windows"`；
  release 构建是一个无控制台的 GUI exe。`cargo run --release` 后也不会多出一个黑色窗口。
- **自带图标**：`assets/app-icon.svg` 是康奈尔盒主题的可编辑源稿；`build.rs` 用
  `winresource` 把包含 7 个尺寸的 `app-icon.ico` 写进 exe，并把 `Cargo.toml` 里
  `[package.metadata.winresource]` 的产品名与版权写进版本信息（资源管理器「属性 → 详细信息」）；
  `src/branding.rs` 解码同一套视觉的 512px PNG 交给 eframe 设置窗口/任务栏图标，顶栏也用这枚图标取代了旧 S 方标。
  资产清单与重新生成方法见 [`assets/README.md`](assets/README.md)。
- **默认窗口几何**：启动时读取当前显示器的逻辑尺寸（物理像素 ÷ 系统缩放），客户区宽、高
  都取 **85%**，最小可用尺寸为 1024×640；再用「窗口外框」中心对齐显示器中心。
  例如 1920×1080 @100% → 1632×918，2560×1600 @150% → 1451×907。
  这些窗口设置在第一帧显示前生效，不会先闪一下占位尺寸。
- **日志进界面**：`log` 的 `info / warn / error / debug` 记录进入一个最多 2000 条的
  内存环形缓冲。点顶部「帮助 → 运行日志…」或按 `F12` 打开日志窗口，可做级别筛选、
  关键字搜索、自动滚动、复制显示项和清空。默认采集 `smallpt_gpu_rs=info` 与其它
  crate 的 `warn`；想深挖 wgpu/eframe 时用环境变量 `RUST_LOG=debug` 覆盖过滤规则。
  运行日志本体只保存在内存，不写常规日志文件，也不向 stdout/stderr 输出；唯一例外是
  启动失败或 panic 时，把致命错误追加到系统临时目录的 `smallpt-gpu-rs-error.log`，并弹窗提示路径。

## 操作指南

所有**单键**快捷键只在文本输入框没有聚焦时生效；在筛选框或数字输入框里打字时不会误触相机。
按 `H` 或 `F1` 可随时打开界面内的快捷键表。

### 鼠标

| 操作 | 作用 |
|---|---|
| 在画面上**左键单击**球体 | 最近图元为球体时选中并自动切到左侧对象页（页签显示「球 N · 面 M」），画出琥珀色瞄准圈与编号；被 Quad 遮挡时不会穿透选中 |
| 在画面上**左键单击** Quad 平面 | 清除当前球体选择，并提示当前对象编辑器只支持球体（Quad 同样参与遮挡与拾取判断） |
| **中键拖动** | **原地环顾**：相机位置不动，只改变朝向；向右拖视线右转，向上拖视线抬高 |
| **Shift + 中键拖动** | **平移**：相机在屏幕平面横移，朝向与 FOV 不变；整次拖动固定使用按下时画面中心的命中深度，画面 1:1 跟手 |
| **Ctrl + 中键拖动** | **推拉**：相机沿视线朝固定锚点靠近 / 后退，不改变朝向或 FOV；向上拖推近，向下拖拉远 |
| **滚轮**（鼠标在画面上） | **推拉**视图；连续滚动共用世界空间锚点，缩出封闭场景后反向滚可以原路回到室内（不改变 FOV） |
| **Shift + 滚轮** | 在屏幕平面内竖直平移视图 |
| **Alt + 中键按在可见表面并拖动** | **显式环绕**：绕光标命中的那个表面支点转动整台相机；画面显示「环绕支点」标记，空处不会开始并提示 |
| **中键拖动中按右键** | 取消本次环顾 / 平移 / 推拉 / 环绕，相机回到开始拖拽之前；不会留下撤销步骤 |
| **右键单击画面** | 打开视图上下文菜单：聚焦选中球体、恢复初始视角、暂停/继续渲染、重新采样、专注模式 |
| 点击画面空白 | 取消当前选择 |

鼠标导航只响应画面矩形内的操作；手势类型在按下时锁定（例如中键开始环顾后再按 `Shift`
不会变成平移），整次手势共用一个固定深度/锚点/支点。导航和相机参数走同一条同步路径：
暂停时也会自动补 1 个样本的预览，并且可以用 `Ctrl+Z` 撤销。

滚轮第一次推拉时会把画面中心命中的点固定为世界空间锚点，后续滚轮、Ctrl+中键或触控板
推拉都按到该锚点的距离等比进退，不会因为相机缩到房间外壳之外、最近命中变成外侧前墙，
就把步长改小。环绕、平移、键盘飞行、聚焦、撤销或切场景改变相机后，下一次推拉会
自动重新取当前画面中心的锚点。缩出封闭场景外壳时画面仍可能暂时是黑色（前墙挡住了
视线），但反向滚轮能沿原路穿回，不会被困在外面。

长拖动、连续滚轮和按住键移动都有显式撤销分组：一次连续手势只占一步 `Ctrl+Z`。连续滚轮按墙钟
判断相邻输入间隔：停手超过 0.35 秒后，旧组在下一次同步或新滚轮输入时收尾并开启新组，不依赖
暂停期间持续重绘。中途按右键取消不会触碰撤销/重做栈。旧的「注视点」不再作为相机参数，
`Camera` 运行时只保存位置、偏航/俯仰、原版平面缩放与射线起点偏移；`.scn` 的 `camera` 行在载入时转换成朝向。

### 键盘

| 按键 | 作用 |
|---|---|
| `W` `A` `S` `D` | 沿视线飞行（含俯仰的前后移动）与水平侧移；按住 `Shift` 提速 3 倍 |
| `Q` / `E` | 沿世界 Y 轴下降 / 上升 |
| `←` `→` `↑` `↓` | 原地环顾（左右转、抬头/低头；俯仰限制在 ±89°） |
| `Home` | 恢复场景加载时的初始视角 |
| `[` / `]` | 选择上一个 / 下一个球体（首尾循环） |
| `Shift` + 方向键 | 在相机平行画面内微调选中的球体（步长在左侧对象页的「球 N · 面 M」页签里设置，默认 1.0） |
| `Shift` + `PgUp` / `PgDn` | 沿世界 Y 轴上下移动选中的球体 |
| `F` | 把相机聚焦到选中的球体（半径 > 500 的“房间墙壁”会提示不适合聚焦） |
| `Space` | 暂停 / 继续渲染；若已达到目标采样数则从头重新开始 |
| `R` | 清空累积，从样本 0 重新采样 |
| `C` | 用 CPU 参考实现渲染当前场景的低分辨率对照快照（教学用） |
| `Ctrl`+`Z` | 撤销（滑条按 450 ms 合并；相机手势、连续滚轮、按住移动按整段手势合并为一步，相邻滚轮间隔超过 0.35 s 时开始新步骤） |
| `Ctrl`+`Y` / `Ctrl`+`Shift`+`Z` | 重做 |
| `Ctrl`+`S` | 保存 PNG…（系统原生文件对话框；写出的就是当前显示画面） |
| `Ctrl`+`O` | 打开磁盘上的 `.scn` 场景文件 |
| `Ctrl`+`B` | 专注模式：隐藏左右侧栏，只留顶部栏/底栏与大幅画面（再次按下返回） |
| `H` / `F1` | 打开 / 关闭快捷键帮助 |
| `F12` | 打开 / 关闭「运行日志」窗口（等同「帮助 → 运行日志…」） |
| `Ctrl`+`Q` | 退出 |
| `Esc` | 依次：关闭弹窗 → 退出专注模式 → 取消球体选择 |

### 相比 C++ 原版键位的变化

原版用 `+`/`-` 选球、数字键移球、`PageUp`/`PageDown` 移注视点，以及 `n/m/v/b` 手工调多设备
权重。这一版把这些都重新设计了：列表/画面点选 + `[` `]` 切换、`Shift`+方向键移球；
单 GPU 渐进渲染由自适应帧预算自动调度；色调映射、采样统计、相机参数与撤销/重做都放进了
可点击的面板。

## 界面导览

- **顶部栏**：康奈尔盒图标品牌区、中文菜单（文件 / 场景 / 渲染 / 视图 / 帮助）、撤销/重做按钮、
  右侧实时状态胶囊（`渲染中 / 已暂停 / 已完成 · N spp`）。「文件」菜单里除了 `Ctrl+S` 保存 8 位
  PNG（当前显示画面），还能导出 **16 位 PNG**（同一条显示编码、16 位精度，适合后期调色）与
  **Radiance `.hdr`**（保存 `read_display_linear` 口径的线性显示值：经典模式已在 2×2 子像素上
  先 `clamp(0,1)` 再平均，尚未应用 EV、最终色调映射与 Gamma；显式与 smallpaint 这类单槽输出
  才保留未截断值）。16 位 PNG 同样先读回这组线性显示值，再走显示编码；HDR 直接保存这些值。
  它不是未截断的 scene-linear 辐射亮度；若需要后者，应另行从累积缓冲读回。三种导出都在后台线程
  编码，界面不卡；先在同目录写 `.<目标文件名>.tmp` 再 rename：失败时目标文件保持原样、不会被截断；
  写或 rename 失败都会尽力清理临时文件，只有清理本身失败时才可能残留隐藏的 `.tmp`。
- **左侧「场景」页**：当前场景标题与简介（含作者来源标签）、球体/Quad/光源/材质/追踪语义统计、18 个内置场景卡片
  （悬停可看完整简介）、「打开 .scn 文件…」、还原场景、恢复初始视角。
- **左侧对象页（页签显示「球 N · 面 M」）**：编号/材质筛选框、可滚动的球体列表、选中球体的属性编辑器（Quad 暂不在列表中显示，也不可编辑）
  （材质、半径、球心、颜色、自发光、聚焦、单球恢复、微调步长）。
- **右侧栏**：渲染控制（暂停/继续、单步 +1 样本、重采样、目标采样数与快捷预设）、
  **路径追踪器**（显式光采样 / 原版 smallpt / smallpaint 绘画感；原生 smallpaint 场景
  会禁用前两项并说明原因，后者的「载入原作场景」与「原作显示（Gamma 1.0）」快捷按钮保留）、
  分辨率预设与自定义宽高、色调映射（Clamp / Reinhard / ACES）、曝光 EV、Gamma、
  实时统计、**相机面板**（默认折叠：位置、偏航/俯仰、实际垂直 FOV、只读水平 FOV、
  鼠标灵敏度与移动速度倍率）、可折叠的「高级」（随机种子、帧预算）。
- **中央视口**：等比适配的渲染结果、左上标题/分辨率、右上 spp、底部操作提示、
  暂停/完成提示胶囊、当前手势胶囊（环顾/平移/推拉/环绕 + 右键取消）、目标进度条、
  选中球体的瞄准圈与临时环绕支点。
- **底部状态栏**：GPU 适配器与后端、当前选中球体的简要信息、操作提示。
- **弹窗**：快捷键帮助、关于、错误提示、CPU 参考对照快照、运行日志（可移动、可缩放的
  工具窗口，含级别筛选、搜索、自动滚动、复制显示项与清空）；操作反馈用底部 Toast。

界面配色（`src/ui/theme.rs`）：暗房深蓝灰为底，钨丝灯暖琥珀 `#F5B256` 为主强调色，
青绿 `#66D4C9` 用于 GPU/技术信息；与康奈尔盒里的暖光相呼应。

## 项目结构

```text
smallpt-gpu-rs/
├─ src/
│  ├─ main.rs / lib.rs        程序入口与库入口（便于测试）
│  ├─ math.rs                 Vec3、Ray：加减/点积/叉积/clamp，bytemuck Pod 布局
│  ├─ camera.rs               自由相机姿态、射线、look/orbit_about_pivot/pan/fly/dolly_toward 与实际 FOV 换算
│  ├─ navigation.rs           导航会话、固定深度/锚点/支点、按住移动与撤销分组
│  ├─ rng.rs                  PCG 哈希随机数、seed_for_pixel 种子混合
│  ├─ sampling.rs             均匀球面采样、余弦加权半球采样、smallpaint 的相关 Halton 半球
│  ├─ scene/
│  │  ├─ mod.rs               Material / Sphere / Quad / Scene 数据模型
│  │  ├─ parser.rs            带行号中文报错的 .scn 解析器
│  │  └─ library.rs           18 个内置场景 + BuiltinOrigin 来源分组（include_str!）
│  ├─ render/
│  │  ├─ mod.rs               渲染模块入口
│  │  ├─ cpu.rs               与 WGSL 同构的 CPU 参考路径追踪
│  │  ├─ gpu.rs               wgpu 资源/管线/调度/读回
│  │  ├─ shader.wgsl          accumulate + present 两个计算入口
│  │  └─ tonemap.rs           Clamp / Reinhard / ACES、EV 曝光、Gamma 编码
│  ├─ app.rs                  SmallptApp：状态机、动作、渐进调度、快捷键
│  ├─ history.rs              快照式撤销/重做（450ms 合并、64 步上限）
│  ├─ export.rs               PNG8/PNG16/HDR 后台导出与原子写盘
│  ├─ logging.rs              应用内环形日志（2000 条、RUST_LOG 过滤）
│  ├─ branding.rs             内嵌应用图标 → 运行时窗口/任务栏图标
│  ├─ windowing.rs            按屏幕 85% 计算默认窗口尺寸并居中
│  └─ ui/
│     ├─ mod.rs               根布局、面板编排、状态栏
│     ├─ theme.rs             色板、Visuals、间距、字号
│     ├─ widgets.rs           小节标题、胶囊、卡片、键帽、数值格式工具
│     ├─ top_bar.rs           品牌、菜单、撤销重做、状态
│     ├─ left_panel.rs        「场景」/ 对象页（球·面）页签
│     ├─ right_panel.rs       渲染/分辨率/显示/统计/相机/高级
│     ├─ viewport.rs          贴图、HUD、鼠标交互、拾取、选中瞄准圈
│     ├─ logs.rs              「运行日志」窗口：筛选/搜索/复制/清空
│     └─ dialogs.rs           帮助/关于/错误/CPU 对照/Toast
├─ assets/                    图标矢量源、512px PNG、多尺寸 ICO 与资产说明
├─ scenes/*.scn               18 个内置场景的源文件（来源与数量见 docs/scenes.md）
├─ examples/gui_qa.rs         真实窗口自动验收脚本（注入事件 + eframe 截图）
├─ build.rs                   把 app-icon.ico 写入 Windows exe 资源
├─ docs/
│  ├─ architecture.md         架构与数据流图解
│  ├─ walkthrough.md          按 commit 的分阶段源码导读
│  └─ images/                 README/文档截图与成图
├─ references/                原作者参考成图（仅对照，不参与构建）
│  ├─ README.md               来源、SHA-256 与使用边界
│  └─ kevin-beason/*.png      Kevin Beason 主页的 9 张原图（1024×768）
├─ LICENSES/                  smallpaint 的 MITNC-1.0 全文与衍生部分说明
├─ Cargo.toml / Cargo.lock / LICENSE / README.md
```

## 核心设计一览

- **两套实现、一条契约**：CPU 与 GPU 都按 `seed_for_pixel → 抖动 → radiance` 的随机数
  顺序运行；显式模式是两次均匀抖动，经典 smallpt 恢复原版的 2×2 子像素 + tent 抖动，
  各自累积后先逐子像素 clamp 再平均（§4.5.6）。采样、材质、发光门控、直接光采样公式
  一一对应。WGSL 结构与 Rust 结构体的大小/偏移有编译期断言与测试钉死
（`GpuSphere` 48B、`GpuQuad` 80B、`GpuCamera` 64B、`GpuGlobals` 64B）。
- **累积用总和 + 计数**：GPU 的 `accumulation: array<vec4<f32>>` 中 xyz 存辐射亮度总和、
  w 存该像素已累积的样本数；经典 smallpt 每像素有 4 个子像素槽，`present` 先逐槽
  clamp 再平均，最后做曝光、色调映射与 Gamma 编码写进 RGBA8 显示纹理。切换显示设置
  只重跑 `present`，不丢样本。
- **自动比较驱动同步**：每帧 `sync_after_ui` 用 `Scene ==` 自动发现相机/球体/Quad/场景改动，
  记录撤销历史、重新上传 GPU、清空累积；无需每个控件手写 `notify_changed()`。
- **自适应帧预算**：每批先按 `next_batch` 采样，根据实测耗时按 0.5×–4× 调整下一批
  （1–512 个样本），目标是 `frame_budget_ms`（默认 12 ms），保证界面跟手。
- **暂停中编辑**：仍然清空累积，但只补 1 个样本的“预览”，并保持暂停状态。
- **改正了原版的两个小坑**：`viszero` 只检查 x 两次导致“只有 z 分量的发光”被忽略；
  命中点法线与射线点积恰为 0 时 `sign(0)` 产生零法线。
- **保留了原版的历史特征**：显式模式的 `EPSILON 0.01`、经典模式原版的 `1e-4`（仅对
  上一颗球保留 0.01 的 f32 自交保护）、7 次表面交互、漫反射不做俄罗斯轮盘赌、
  相机射线起点沿方向前移 0.1、45° 是“弧度值直接当成像平面缩放”的旧公式
  （标称 45° 的实际垂直视场约 42.9°）。这些都在代码注释与架构文档中说明。

更完整的数据结构、缓冲区布局表、一帧时序图和与原版 C++ 的逐项对照见
[docs/architecture.md](docs/architecture.md)。

### 内置场景来源与三种路径追踪语义

**先把来源分清**：18 个内置场景不是同一位作者的。Kevin Beason 本人给的共 10 个内置
条目——`smallpt.cpp` 自带的原始康奈尔盒 `smallpt_cornell`（1 个），以及
[extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt) 的 8 个额外场景
`sky` / `nightsky` / `island` / `vista` / `overlap` / `wada` / `wada2` / `forest`
（其中 vista 因官网图与声明矛盾拆成 `vista` 和 `vista_declaration` 两版）。另外 6 个
（`cornell`、`simple`、`caustic`、`caustic3`、`cornell_large`、`complex`）来自
**David Bucciarelli 的 SmallptGPU v1.6 / SmallptGPU2 v2.0 分发包**——Kevin 主页
Ports 栏链接的社区 OpenCL 移植项目；六个 `.scn` 与分发包逐字节一致。第 17 个
`smallpaint` 是 Károly Zsolnai-Fehér 的 smallpaint 绘画感场景，第 18 个 `quad_cornell`
则是**本项目原创**的 Quad 有限平面示例（构图参考 Henrik Jensen 的两球 Cornell box，
但用 Quad 重新搭建，不是原作者提供的场景文件）。**默认打开的
`cornell` 是 SmallptGPU 改版（相机 205.6、灯半径 7、镜面 .9），不是 `smallpt.cpp`
原版**；原版是 `smallpt_cornell`。核对过程、原始包哈希与逐项对比见
[docs/scenes.md](docs/scenes.md)。对照用的 9 张 Kevin 原图保存在
[`references/kevin-beason/`](references/README.md)，来源、SHA-256 与使用边界见该目录的说明。

extraScenes 的原文是 C++ 表达式加球体的定义；本项目按 double 求值后写成 `.scn`（f32），
并把原版相机、视口缩放与射线起点前移一并记录为 `.scn` 的可选扩展行：

| 可选行 | 缺省 | 含义 |
|---|---|---|
| `fov <度>` | 45 | 相机平面缩放；extraScenes 用 `29.421383` 还原 smallpt 的 `0.5135 rad` |
| `tracer gpu` / `tracer smallpt` / `tracer smallpaint` | gpu | `gpu` = 默认 SmallptGPU 显式光采样；`smallpt` = Kevin Beason 原版 smallpt 语义；`smallpaint` = 绘画感 bug 语义 |
| `offset <距离>` | 0.1 | 射线先归一化视线，再沿该方向前移这个距离；extraScenes 大多用 `140` 还原原版 `Ray(cam.o + d * 140, d.norm())`（overlap 按作者参考图用默认 0.1） |

`.scn` 的几何部分还可以在 `size n` 后紧跟一行 `quads m`（缺省 0）：随后先写 `n` 行
`sphere rad px py pz er eg eb cr cg cb material`，再写 `m` 行
`quad ox oy oz ux uy uz vx vy vz er eg eb cr cg cb material`。Quad 是有限平行四边形，
`s,t ∈ [0,1]`，双面且可发光；解析器拒绝零面积/共线边和折射材质（2）。旧文件不写
`quads` 行时行为完全不变。详见 [architecture §4.7](docs/architecture.md)。

这 8 个场景是为原版 smallpt 写的，默认 SmallptGPU 语义会“失真”：内向发光的天空球不会被
`sample_lights` 采到，而 wada2 的万花筒依赖远超 7 次表面命中的近完美镜面反射。`tracer smallpt`
因此走另一条同构实现：不做显式光采样，发光不按 `last_bounce_was_specular` 门控（也不乘余弦）、
被加到路径贡献后继续弹射，超过 5 次表面命中后用俄罗斯轮盘（`p = max(color)`）决定是否继续。
上游 `smallpt.cpp` 在 `depth ≤ 2` 时同时求反射 + 透射，按 `Re`/`Tr` 加权；`depth > 2`
时才以 `P = 0.25 + 0.5·F` 选分支并乘 `Re/P` 或 `Tr/(1-P)`。这里不用递归，经典模式在
所有深度都抽一次随机数，以**真实菲涅耳反射率 `F`** 为反射概率，两分支权重均为 1；
每个深度上的期望仍与上游一致，但浅层也改为重要性采样、深层的采样概率也不同，方差发生了变化。
`depth > 2` 的原版 `P` 选择会在 `overlap` 里让反复透射的路径不断乘上 `1.315`，叠加高反射率
轮盘后形成长尾萤火虫（详见 architecture §4.5.4）；改用 `F` 后期望值不变，128×96×32768 spp 的双种子 RMSE
从 13.74/255 降到 1.70/255。显式 SmallptGPU 语义仍保留原版 `P` 公式。CPU 的
`radiance_classic_smallpt` 与 WGSL 的 `radiance_classic` 仍是同一套随机数顺序，并有
`overlap` 与 `sky` 的 64×48×4 spp 统计对拍。
另外为经典模式加了远高于正常路径的 `CLASSIC_MAX_DEPTH = 1024` 保险丝：玻璃 `color = 1`
时俄罗斯轮盘 `p = 1` 永不终止，贴着临界角的折射光若被数值误差判成全内反射，会在玻璃球内
沿对称弦无限反弹；CPU 与 WGSL 超过上限就返回当前累计值，避免 GPU 超时丢失设备。

不写 `tracer` 或写 `tracer gpu` 的 `.scn` 使用显式 SmallptGPU 语义：原有 6 个场景未写这三个可选行，
保持缺省的 45° 与 0.1 起点前移；`quad_cornell` 只把 `fov` 写成 47.465378，也使用缺省的 0.1
与显式模式。显式模式的内置场景共 7 个。
显式模式的 `EPSILON = 0.01` 与玻璃 IOR 1.5 不变。经典 smallpt 用原版的
`CLASSIC_EPSILON = 1e-4`，但只对非上一颗球生效；这样既修掉 `smallpt_cornell` 天花板
接缝的白线（相邻墙离命中点仅约 0.0046），又不让巨型 f32 球因量化误差再次命中自己。
同一处还恢复了原版 2×2 子像素的 tent 采样与“先逐子像素 clamp、再平均”的显示口径，
修掉 12 倍亮灯边缘的锯齿（根因、实测与回归测试见 architecture §4.5.6）。

#### smallpaint 绘画感模式（原生小画家 + 通用兼容）

[smallpaint](https://github.com/twominutepapers/smallpaint)（Károly Zsolnai-Fehér, 2010；
2026-12-20 官方公开）不是 smallpt 的移植，而是另一条教学渲染器支线。它的绘画感不是
后期滤镜，而是 `smallpaint_painterly.cpp` 的采样错误层层叠加：

- 两个 base-2 Halton 从同一个 0 出发，每次漫反射又同步 `next()`，所以 `u1 == u2`，
  二维低差异序列塌缩成对角线；
- `ray.d = N + hemisphere(u1, u2)` 的半球样本在局部 +Z 坐标系里，却被直接加到世界空间
  法线上：既没有转进正交基，也没有归一化。非单位方向还会让原版「假设 |d|=1」的球面
  二次方程出现大量**假命中**（把半径 0.0001 的点光源放大成画笔亮斑），
  `Sphere::normal` 的 `(p−c)/r` 也不再是单位法线；
- 此外还有不做直接光采样、命中发光就加 `emission×2`、镜面不乘颜色、玻璃永远只折射
  （IOR 1.9、无菲涅耳）、硬深度 20、漫反射权重里的魔法系数 0.1 等原版做法。

本版新增第三种 `TracingMode::SmallpaintPainterly`，CPU 的 `radiance_smallpaint_painterly`
与 WGSL 的 `radiance_smallpaint` 同构且随机数顺序一致；可在右侧「路径追踪器」切换。
内置的 `smallpaint` 场景把原版的 3 个小球 + 6 个平面 + 点光源改写成 10 球场景：
原版平面用半径 10000 的巨型球近似（坐标旋转为 +Y 朝上；原图是 900×900 正方形，
FOV 114.59156° 的旧式刻度在正方形下等价于原版 90° 水平视场；默认 960×720 保持垂直
90°、横向多看到约 1/3 房间）。`tracer smallpaint` 的 `.scn` 走**原生约定**：半径 ≥ 1000
的「墙球」按切平面求交与取法线、漫反射带原版 0.1 魔法系数、输出 ÷255。

**普通 smallpt 场景也能切到 smallpaint 了。** 它们用 0–1 反照率、按显式光采样标定的
发光量，和原版 smallpaint 的 0–255 数值完全不是同一量纲；直接把原来的原生内核套上去
会既偏暗又让房间法线朝向反掉，所以右侧切到 `smallpaint` 时走**通用绘画感兼容**：

- 巨型球仍用带 `a=d·d` 的高精度球面求交（只有原生 `.scn` 才用切平面近似）；
- 保留小球的 ``a=1`` 假命中；法线归一化，并在漫反射时翻向入射光；
- 漫反射倍率用 1.0 代替原版的 0.1，输出改用自动亮度倍率而不是 ÷255；
- 切模式时用 48×36×2（复杂场景 24×18×1）的 CPU 预采样估算
  `scene.smallpaint_compat_scale`，让「Clamp + 当前 Gamma」下的平均显示亮度约为 0.45；
  改过 Gamma / 颜色 / 种子后可点右侧 **「适配亮度」** 重新估。倍率会进撤销历史，CPU 与
  GPU 共用同一个值（`Globals.smallpaint_compat_scale`）。

兼容模式是实验性的：它仍是那套有 bug 的采样，只是按普通 smallpt 的量纲补上朝向法线和
亮度标定；不同场景的观感和稳定性会有差异（玻璃/镜面特别多的场景可能更怪）。

**原生 smallpaint 场景不能直接切到另外两种追踪器。** `scenes/smallpaint.scn` 的材质色
4–12、发光 120 与半径 0.0001 的点光源是按 smallpaint 的 0–255 量纲写的。切到原版
smallpt 后，俄罗斯轮盘概率 `p = max(color)` 恒大于 1，几乎每条路径都会走到
`CLASSIC_MAX_DEPTH = 1024`；同时它不做直接光采样，随机路径几乎不可能撞中点光源。
RTX 4060 / Vulkan 实测 960×720×1 spp：原版 smallpt 用时约 496 ms、显示均值 0/255，
smallpaint 约 2 ms、均值 118/255。界面现在通过 `Scene::supports_tracing_mode` 禁用
不兼容的模式按钮并在 `set_tracing_mode` 里再做一次兜底拦截；要比较三种模式，请使用
普通 smallpt 场景。

原版每个 OpenMP 线程的 Halton 状态会跨像素持久保留，输出还会随线程调度漂移；本版改为
由 `(seed, pixel, sample)` 的 PCG 选出 Halton 起始下标，之后每次漫反射 +1，输出可复现、
CPU/GPU 可以逐样本对拍。因此这是**可复现的近似改编**而不是逐像素复制：原版是 double、
本版是 f32，跨样本的 Halton 相位也不同，笔触的具体形态会与原图有差异（机制与风格同源）。
64×48×4 spp 对拍实测 relative L1 ≈ 7.48e-5、相关 0.999998。原作把 0–255 的浮点直接截断写 PPM，
原生 smallpaint 把 radiance 除以 255 接入现有显示管线：点击右侧「原作显示（Gamma 1.0）」
（Clamp / EV 0 / Gamma 1.0）即可得到原作的直出观感；保留默认 Gamma 2.2 也能看，
只是会更亮、更粉。兼容模式则用上面说的自动倍率，仍是 `Clamp` 下最稳。

smallpaint 的许可不是纯 MIT，而是 **MITNC-1.0**（MIT + NO CLAUDE）；衍生部分与完整
文本见 [`LICENSES/`](LICENSES/README.md)。绘画感只在 `scene.tracing_mode ==
SmallpaintPainterly` 时生效，默认的两种 smallpt 语义完全不受影响。

#### 与官方画面的两处差异（已查明）

- **sky 的 f32 求交误差**：原版 smallpt 的 `Sphere::intersect` 用 `double`。sky 里半径
  1e4~1e5 的巨型球会让 f32 的 `b*b - op.dot(op) + rad*rad` 发生灾难性抵消：在
  `precise_classic_intersection_repairs_huge_sphere_cancellation` 中，f64 参考交点距离为
  `2816.2294`，朴素 f32 偏成 `2814.4236`，CPU `Df` 为 `2816.2295`；最终画面（1024 spp）地面系统性少蓝约 4/255。
  `tracer smallpt` 现在使用 CPU `intersect_sphere_precise` / WGSL `intersect_sphere_precise`
  的 float-float（约 48 位尾数）求交；WGSL 还必须在 TwoSum 的中间值上异或一个
  「运行时恒 0 但编译期未知」的值，否则驱动会把补偿项代数化简成 0。这个零来自
  binding 6 的只读存储槽，不能放回 `Globals` 的 uniform padding（原写法会偶发被
  驱动优化穿透，整个画面退化成巨型球自交条纹）。
  显式 SmallptGPU 语义仍保留原版的 f32 求交。
- **vista 的官方图与声明互相矛盾**：[主页的 vista.png](http://www.kevinbeason.com/smallpt/vista.png)
  （[本地副本](references/kevin-beason/vista.png)）是暮色粉天空、没有前景玻璃装饰球和灌木；
  而 `extraScenes.txt` 的 vista 声明（蓝灰天空，含透明球）
  渲染后是另一种画面。逐项试算表明站点图来自更早的版本：太阳发光 ×2、天空发光 ×1/3、
  草地颜色 ×3，并还没有加入半径 30 的前景玻璃装饰球与半径 8 的灌木
  （重建版的水面仍由折射材质球表示）。现在内置 **vista** 按
  站点参考图重建（22 球，与官方图平均绝对误差约 1.9/255，只剩采样噪声），
  同时新增 **vista_declaration** 保存 extraScenes.txt 的声明原版（24 球）作对照。
  `overlap` 仍按站点图 [overlap.png](references/kevin-beason/overlap.png) 使用 `offset 0.1`。

## 测试、验收与性能

```powershell
cargo test                                              # 204 个测试通过（+1 个 ignored 性能探针）
cargo clippy --all-targets -- -D warnings               # 0 警告
cargo fmt --check
cargo doc --no-deps                                     # API 文档
cargo run --release --example gui_qa                    # 真实窗口 20 张截图 → target/qa/
cargo run --release --example noise_probe -- 128 96 32768 # overlap 双种子噪声验收
cargo test --release gpu_benchmark_probe -- --ignored --nocapture   # 手动性能探针
```

### 自动化测试覆盖面（204 个通过）

- 数学/相机/随机数/采样：向量代数与布局、原版视场缩放、俯仰夹紧、环顾/平移/飞行、
  固定锚点推拉保持方向与 FOV、倍率夹紧且可逆、拒绝无效锚点；实际垂直/水平 FOV 换算与
  `.scn` 旧 origin/target 迁移保持 `CameraBasis` 不变；
  `CameraBasis::project` 是射线生成的逆运算、
  PCG 输出向量、均匀球面与余弦半球分布、RNG 顺序契约。
- 导航会话：中键环顾只改朝向且位置不动（含 `quad_cornell` 用户场景）、手势类型按下时锁定、
  平移整次拖动固定深度、显式环绕要求表面命中并绕支点保持半径、推拉后外部改相机会重新取锚点、
  30/60/144 FPS 键移动位移一致、`Shift` 3 倍速与速度倍率；连续滚轮按墙钟窗口分组，
  间隔超过 0.35 s 时即使中间没有任何帧也会开启新撤销组，只撤销第二段。
- 撤销历史：长手势按显式分组合并为一步、取消整组不碰撤销/重做、组结束后的编辑不被误合并、
  组内撤销回退整段手势。
- 场景：最小场景解析、注释/空行、所有材质、缺行/多行、非法数字/NaN/Inf、非正半径、
  未知材质、相机重合、UTF-8 BOM 剥离、发光图元下标升序（先球体后 Quad）、18 个内置场景的球体/Quad/光源数量、
  fov 与追踪语义（complex 为 783 球）；来源分组断言钉住「6 个 SmallptGPU 社区移植 +
  1 个 smallpt.cpp 原版 + 9 个 BeasonExtraScenes 条目 + 1 个 smallpaint + 1 个本项目 Quad 示例」；
  按追踪语义则是 7 个显式、10 个 Classic（9 个 BeasonExtraScenes + 1 个 `smallpt_cornell`）
  与 1 个 smallpaint，并单独验证
  `smallpt_cornell` 的灯半径 600、`.999` 镜面与 140 前移，以及 `smallpaint` 的
  `tracer smallpaint`、114.59156° FOV 与 0.0001 半径点光源；Quad 还覆盖有限边界/双面/平行射线、
  零面积与共线拒绝、折射材质拒绝、计数与错误行号。
- CPU 参考实现：求交近根/远根/擦边、最近球/重叠球反向 tie-break、遮挡距离、
  Quad 有限边界与双面求交、球+Quad 统一图元下标、Quad 遮挡、矩形面光源按面积采样的解析公式；
  发光按 |cos| 加权、直接光采样可见/被遮挡、确定性、累积均值、三个复杂场景有限性；
  `tracer smallpt` 的 10 个场景有限性、漫反射命中后继续累加发光（默认模式会门控掉）；
  经典模式 `overlap` 的玻璃分支采样尾部回归（确保不会再次出现权重萤火虫）；
  巨型球掠射射线的 f32 抵消回归（`Df` 结果回到 f64 参考 2e-6 内）、float-float 加法/乘法；
  `render_reference_parallel` 在质数行高、退化尺寸与经典语义下与单线程版逐位相同；
  原版接缝阈值（1e-4 普通球 + 上一颗球 0.01 自交保护）、2×2 子像素槽与“先逐子像素
  clamp 再平均”的显示语义也各有回归测试；smallpaint 的 base-2 位反转 Halton、非单位
  方向的球面假命中、巨型墙球的切平面语义、只消耗一个随机字的起始下标和场景有限性；
  非经典模式的显示口径不再提前 clamp 整像素均值（否则 Reinhard / ACES 会与 GPU 不一致）；
  通用兼容模式在 cornell 上按预采样自动倍率后均值对齐目标，并遍历所有其它内置场景验证
  有限且亮起来。
- GPU：`GpuQuad` 80B 布局与转换、Quad 场景显式/经典/兼容绘画感三条路径的 CPU 对拍；
  强制玻璃球内全内反射的经典模式深度上限回归（CPU/GPU 都必须在 1024 次命中后返回有限值，
  防止再次出现无限弹射导致 GPU 超时丢设备）；
  与 CPU 的康奈尔盒 64×48×4 spp 对拍（实测 relative L1 ≈ 3.11e-4、相关 0.999999、
  每样本平均亮度 1.79100 vs 1.79078）、同种子逐位复现、换种子变化、累积/清空、显示纹理
  （含 17×13 的非 256 对齐行去填充）、色调映射只影响显示、空场景、18 个场景全部冒烟渲染；
  经典语义用 `overlap` 做 64×48×4 spp 对拍（本机 relative L1 ≈ 3.88e-4、相关 0.999979）；
  `sky` 的巨型球经典模式做 64×48×4 spp 对拍（relative L1 ≈ 4.00e-4、相关 0.999999，
  验证 WGSL 的 `Df` 求交与 CPU 同构）；`smallpt_cornell` 另做显示口径对拍（GPU
  `read_display_linear` / CPU `render_reference_display` / 显示纹理三条路径一致），并验证
  显式 1 槽 ↔ 经典 4 槽累积缓冲切换后仍能继续采样；
  三盏灯之间夹着不发光球的多光源对拍专门钉住光源索引缓冲的顺序；球灯与 Quad 灯混用时
  的 64×48×4 spp 对拍验证「先球后 Quad」的两类灯采样顺序与随机数消耗一致；
  `smallpaint` 的 64×48×4 spp 对拍（relative L1 ≈ 7.48e-5、相关 0.999998）与
  Clamp / Reinhard 两种色调映射的显示对拍（平均差约 0.03/255，最大 1/255）；
  cornell 的兼容模式对拍（relative L1 ≈ 2.2e-2、相关 0.985，兼容规则比原生更混沌所以阈值更宽）；
  从累积缓冲导出的 16 位 PNG 与显示纹理逐像素在同一条显示曲线上，HDR 解码回到所存的显示线性值。
  显示变换矩阵遍历三种 `ToneMap` × EV `{-1.5, 0, 1.5}` × Gamma `{1.0, 2.2, 3.0}` 共 27 组，
  逐通道对拍 CPU 编码；另验证 EV 夹紧到 ±16、Gamma 下限 0.05、非有限参数回落，以及显示设置
  不改变样本计数与累积缓冲。
- 导出/历史：真正写出并读回 PNG 的像素核对、16 位 PNG 无损往返、Radiance HDR 头部与
  按像素最大通道 1/128 的往返精度、原子写覆盖旧文件且成功后不留 `.tmp`、rename 失败时保留原目标
  目录并清理临时文件、目标目录不存在时不创建目标、错误尺寸与坏路径；耗时格式化在 59.9/60.0 秒、
  119.96 秒与 3599.96 秒边界不会出现 `60.0 秒` 或 `01:60.0`；撤销/重做、450 ms 合并、
  新编辑清空重做栈、重置、64 步上限。
- 启动/日志：85% 窗口尺寸（含 1280×960 逻辑屏与最小尺寸托底）、外框居中和副屏偏移；
  日志环形缓冲只保留最新 2000 条、模块前缀裁剪、搜索文本大小写不敏感匹配、快照在缓冲
  不变时复用同一份 `Arc`、致命错误追加写到临时目录；内嵌图标是 512×512 RGBA PNG，四角透明。
- 没有可用 GPU 适配器时，GPU 测试会打印“跳过”并正常返回，不会假装通过。

### 界面自动验收（examples/gui_qa.rs）

`gui_qa` 用真正的 eframe 窗口 + `raw_input_hook` 注入键盘/指针事件，再用
`ctx.request_screenshot` 保存 PNG（像素尺寸随系统缩放；当前机器为 1850×1150）。
脚本固定 1480×920 逻辑窗口（`clamp_size_to_monitor_size(false)`，避免显示器尺寸影响坐标），
当前覆盖 20 个状态：

| 截图 | 触发路径 |
|---|---|
| `01_main.png` | 默认康奈尔盒自动渲染 |
| `02_help.png` | 按 `H` 打开快捷键表 |
| `03_focus.png` | `Ctrl+B` 专注模式（验证不会让 egui 抢走键盘焦点） |
| `04_paused.png` | `Space` 暂停，画面徽章 + Toast + 主按钮变为「继续渲染」 |
| `05_selected.png` | 左键点击镜面球 #6：对象页、瞄准圈、选中 Toast、底栏信息全部切换 |
| `06_look.png` | **中键**水平拖动 60 点：原地环顾，断言原点不变、只改朝向；暂停中自动 1 spp 预览 |
| `06a_cancel.png` | 中键拖动途中按右键取消：相机回到本次拖动前、手势状态清空；不留下撤销步骤由 `history.rs` 的 `cancelling_a_group_restores_nothing_and_keeps_existing_history` 覆盖 |
| `06b_pan.png` | `Shift` + 中键向右拖 60 点：整次拖动固定深度平移，朝向与 FOV 不变 |
| `06c_dolly.png` | `Ctrl` + 中键向上拖 45 点：朝固定锚点推近，朝向与 FOV 不变 |
| `06d_wheel_dolly.png` | 画面上向上滚一格滚轮（Line +1）：经 egui 平滑滚动后继续沿视线推拉 |
| `07_simple_scene.png` | 点「场景」页签 → 点「三原色球」卡片：换场景、标题、统计、重新渲染 |
| `08_cpu_reference.png` | 按 `C`：CPU 参考快照弹窗（240×180×4 spp，当前种子/色调） |
| `09_log_window.png` | `F12` 打开「运行日志」：GPU/初始化/暂停/换场景/CPU 快照 5 条记录与筛选条 |
| `10_context_menu.png` | 右键单击画面：Blender 式视图上下文菜单 |
| `11_wheel_outside.png` | 重载康奈尔盒，向下滚三格缩出外壳：中心射线改命中外侧前墙，暂时黑屏 |
| `12_wheel_recovered.png` | 向上滚三格：固定锚点带相机穿过前墙，恢复缩远前位置与康奈尔盒画面 |
| `13_smallpaint.png` | 点右侧「smallpaint」→「载入 smallpaint 原作场景」→「原作显示（Gamma 1.0）」：10 球绘画感场景与 3 个验证状态 |
| `14_orbit.png` | `Alt` + 中键按在画面中心的可见表面拖动：HUD 显示「环绕支点中」，画面出现青绿色支点标记与标签 |
| `15_smallpaint_compat.png` | 点康奈尔盒 → 右侧切 `smallpaint`：普通场景自动启用通用绘画感、预采样亮度倍率约 0.06；验证不是原生 smallpaint 且仍为小画家语义 |
| `16_camera_panel.png` | 按 `Home` 恢复初始视角、切回显式光采样后滚动右侧栏并展开「相机」：位置、偏航/俯仰、实际垂直 FOV 42.9°、只读水平 FOV、灵敏度/速度与操作按钮布局 |

截图需要人工检查；README 里的操作/相机预览图已同步换成当前版本 QA 截图的 1480×920
缩小版，其余历史预览图仍用于示意。完整 20 张验收截图保存在 `target/qa/`（构建产物，不提交）。
脚本**不硬编码坐标**：点击位置从上一帧的布局矩形推导（视口图片矩形、页签按钮、场景卡片，
由 `SmallptApp::qa_layout` / `qa_sphere_screen_position` 提供，镜面球按球心投影定位），
它在关键状态节点调用 `qa_snapshot` 断言状态（选球、手势、弹窗开关、右键菜单开关、部分追踪模式
切换、末尾 Ctrl+Z / Ctrl+Y 撤销重做等；失败即 panic、退出码非零），但并非每次事件注入都有断言，
部分步骤仍只靠截图人工核对。保存、打开等涉及系统原生文件对话框的交互尚未纳入自动 QA，
其编码与解析逻辑由单元测试覆盖。截图请求由进度跟踪器收集：窗口会等全部截图回调完成后再关闭，
任一张保存失败、回调超时或断言失败都会返回非零退出码。新增交互步骤时仍应补断言并重跑；
改面板宽度、字号或窗口尺寸不需要同步维护坐标，但仍需重跑并人工检查截图。

### GPU 性能基线

环境：NVIDIA GeForce RTX 4060 Laptop GPU / Vulkan / Windows / release 构建。
单个批次的 `render_samples` 计时含提交与 `device.poll` 等待。

| 场景 | 分辨率 | 单批样本 | 用时 | 吞吐 |
|---|---:|---:|---:|---:|
| 康奈尔盒 | 960×720 | 16 spp | 27.55 ms | 401.4 M 样本/秒 |
| 康奈尔盒 | 1024×768 | 16 spp | 29.92 ms | 420.6 M 样本/秒 |
| 三原色球 | 960×720 | 32 spp | 5.94 ms | 3723.8 M 样本/秒 |
| 复杂花园 | 640×480 | 1 spp | 21.28 ms | 14.4 M 样本/秒 |
| 复杂花园 | 960×720 | 1 spp | 28.07 ms | 24.6 M 样本/秒 |

补充：离屏渲染康奈尔盒 960×720、2048 spp 用时 2.61 s（约 542 M 样本/秒）；交互式
自适应批处理在预热后也稳定在约 540–560 M 样本/秒（12 ms 预算、每批约 10 spp）。
数字因 GPU/驱动/时钟状态而异，仅作本机基线。复杂花园的这一组是加了 `light_indices`
缓冲与求交只读球心/半径之后的数字；此前同机测得 640×480 为 29.43 ms、960×720 为 65.00 ms。

## 已知边界与设计取舍

- **只需一个 GPU**：没有原版的多设备性能指数、动态权重重分配、`n/m/v/b` 调权与负载可视化；
  这是按照“单 GPU 渲染 + CPU 参考实现”的选型刻意简化的。多设备负载均衡是教学扩展题。
- **图元是球体与有限面积 Quad，材质是三种经典类型**：没有任意三角网格、BVH、纹理、
  景深、改进的采样器（例如 NEE 之外的 MIS）等；Quad 目前只参与渲染，对象编辑器仍只支持球体。
  `complex.scn` 的 783 个球仍是朴素遍历（阴影射线要对全部几何求交），
  所以 960×720 时仍要约 28 ms/样本（24.6 M 样本/秒）；界面会提示降低分辨率。
  CPU 对照在球多时会自动缩小到 144×108。
- **CPU 参考的角色**：它承担教学对照、自动测试、画面拾取（选球射线）与 `C` 键的
  对照快照；交互式渐进渲染始终走 GPU。若没有可用的 wgpu 适配器，eframe 无法创建窗口，
  此时不能把它当完整的实时 CPU 后端使用。
- **不改原版算法特征**：漫反射不用俄罗斯轮盘赌、玻璃按菲涅耳概率选择反射/折射、
  命中发光只在上一次为镜面弹射后计入、漫反射的直接光采样会对所有发光图元取面积均匀点。
  这些是“忠实还原”的一部分。显式模式的直接光采样沿用原版保真因子：吞吐量已含反照率后，
  球灯直接乘整球 `4πr²`、Quad 直接乘整个面积，没有再除 `π`；相对严格 Lambert BRDF +
  均匀面积 PDF 推导多一个 `π`，不要顺手改实现（§4.2）。显式模式还保留玻璃的 `P` 选择与权重
  补偿；经典模式为去除 `overlap` 萤火虫，把各深度的玻璃分支统一为真实 `F` 概率、权重 1 的
  重要性采样（期望不变，浅层与上游双分支、深层与上游 `P` 选择的方差不同，见 architecture
  §4.5/§4.5.4）。想升级算法时请把它当作新的实验分支并更新对拍阈值。
- **smallpaint 模式是有意保留 bug 的实验**：它复刻原版 smallpaint 的画家笔触，
  不是无偏、可收敛到真实辐射亮度的估计。内置 `smallpaint`（由 `tracer smallpaint` 选中）
  用巨型球近似原版平面，并把半径 ≥ 1000 的球按切平面求交、漫反射乘 0.1。从界面把
  普通 smallpt 场景切到 smallpaint 则进入「通用绘画感」：保留采样 bug，但巨型球改用
  真实球面求交、法线归一化并翻向入射光、漫反射倍率改成 1.0，并自动预采样一个亮度倍率；
  它仍是实验性效果，不同场景的稳定性/观感会有差异。原版用 double、这里是 f32，且
  跨线程持久 Halton 状态改成了可复现的 PCG 起点，所以观感同源但不是逐像素复制。
- **随机数实现升级**：用无状态的 PCG 哈希 + 每样本局部流替换了原版的持久化 MWC 种子缓冲
  （这是选项里允许的“随机数实现可以升级”）。同一种子/场景/分辨率可逐位复现，
  但不承诺与 Python 版逐像素一致。
- **视场的故事**：原版把 `45° → 0.785 rad` 直接作为成像平面缩放；本版在 `fov_degrees`
  上沿用同一公式，所以标称 45° 对应实际垂直视场约 42.9°。调整 FOV 只是换缩放系数。
  内置 `smallpaint` 的 114.59156° 是同一旧式刻度，在**正方形**画面下对应原版的
  90° 水平视场（默认 4:3 保持垂直 90°、横向更宽）；右侧实际垂直视野滑块上限为 120°。
- **平台**：Windows 实测通过；Linux/macOS 依赖 wgpu/eframe 的跨平台实现，未在本机验证。
- **无独立 headless CLI**：按需求没有做；截图/批量出图目前走 GUI 的保存按钮
  （8 位 / 16 位 PNG、显示读回口径的线性 HDR），渲染与验收代码可由测试和示例直接调用
  （`export::encode_png` / `encode_png16` / `encode_hdr` 不依赖窗口）。

## 从哪开始读

1. [docs/walkthrough.md](docs/walkthrough.md)：按 14 个代码里程碑逐个提交讲解“加了什么、
   为什么这样加、读哪些文件、怎么验证”，适合从零跟着读。
2. [docs/architecture.md](docs/architecture.md)：模块分层、坐标系、算法公式、GPU 缓冲布局、
   一帧数据流、与 C++ 原版的对应关系。
3. [docs/scenes.md](docs/scenes.md)：18 个内置场景的作者/来源核对表，分清 Kevin Beason
   的原文、作者主页 Ports 栏链接的 SmallptGPU 社区移植项目与 smallpaint 绘画感场景。
4. 直接看代码：建议顺序 `math.rs → camera.rs → rng.rs → sampling.rs → scene → render/cpu.rs
   → render/shader.wgsl → render/gpu.rs → app.rs → ui/`。

## 许可与致谢

除 `LICENSES/MITNC-1.0.txt` 所指的 smallpaint 衍生部分外，本项目采用 MIT License，
见 [LICENSE](LICENSE)。

- **smallpt** — Kevin Beason（2008）：最初的教学路径追踪器。
- **SmallptGPU / SmallptGPU2** — David Bucciarelli（2009）：OpenCL + GLUT 的社区衍生
  项目（Kevin 主页 Ports 栏链接）。本项目 6 个 SmallptGPU 场景（`cornell`、`simple`、
  `caustic`、`caustic3`、`cornell_large`、`complex`）与算法基线来自这两个分发包，
  它们**不是** Kevin 本人的场景声明；原始署名与 MIT 许可保留在 `LICENSE` 中。
- **Kevin Beason 的 extraScenes** — [smallpt 主页](http://www.kevinbeason.com/smallpt/)
  的 [extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt)（2008-12-04）：
  新增的 8 个场景 `sky` / `nightsky` / `island` / `vista` / `overlap` / `wada` / `wada2` /
  `forest` 来自它，以及 wada2 图样的 smallpt 原版语义。
- **原作者参考成图** — [`references/kevin-beason/`](references/README.md) 原样保留了 Kevin
  主页上的 9 张成图（首页主图 `result_25k.png` 与 8 张 More Scenes），仅用于还原对照，
  不是本项目产物，也不参与构建或测试；来源核对与版权边界见目录说明。
- **smallptGPU-Py**（旧称 smallpt-gpu-py）— 本仓库作者 fjqz177 的 Python/OpenCL 移植版，
  是本次移植的行为参照；不是 Kevin 或 David 的官方项目，也没有向内置场景提供文件。
- **smallpaint** — Károly Zsolnai-Fehér（2010；2026-12-20 官方公开于
  <https://github.com/twominutepapers/smallpaint>）：绘画感模式、`scenes/smallpaint.scn`
  与相关算法/场景的出处。它沿用上游的 **MITNC-1.0（MIT + NO CLAUDE）** 而不是本项目的
  纯 MIT；许可全文与具体覆盖文件见 [`LICENSES/`](LICENSES/README.md)。
- 使用的开源库：`eframe` / `egui`、`wgpu`、`bytemuck`、`image`、`rfd`、`anyhow`、
  `log` / `env_filter` / `jiff`；`pollster` 仅用于测试/示例。感谢它们的作者与维护者。
