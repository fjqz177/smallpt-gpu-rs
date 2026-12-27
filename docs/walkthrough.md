# 分阶段源码导读：跟着 14 个代码提交读

> **阅读提示（当前版本）**：以下各节是相应提交当时的状态快照（含测试数、文件布局、旧接口与旧坐标等），不是当前实现。
> 后续重构与修复见各节补记；当前规则以 README、architecture 与源码为准。

这份导读按**真实提交顺序**讲解项目：每一节是一个可独立编译、测试通过的小里程碑。
你可以打开两个终端——一个 `git show <hash> --stat` 看改了哪些文件，另一个开着代码或
`git show <hash>` 看改动；也可以直接在主分支上按“先读哪些文件”的顺序读当前版本，
它们仍是同样的结构。

```powershell
git log --oneline --reverse           # 总览
git show 80668e6 --stat              # 看某一步的范围
git show 80668e6                     # 看某一步的完整 diff
cargo test                           # 每一步都应通过（数字见每节末尾）
```

> 两笔文档提交（`af15b67`、`1d5f168`）夹在第 11 与第 12 节之间，只增加 `README.md`、`docs/`、
> `AGENTS.md`，合并记在第 15 节；最后几笔里对代码的修改都记在对应的小节里。
> 提交 hash 以 `git log` 为准。

## 全景表

| # | 提交 | 主题 | 主要文件 | 验证 |
|---:|---|---|---|---|
| 1 | `5cb67c5` | 工程骨架与 MIT 许可 | `Cargo.toml`, `LICENSE`, `src/main.rs`, `src/lib.rs` | `cargo check` |
| 2 | `80668e6` | 三维向量、射线与颜色 | `src/math.rs` | 7 tests |
| 3 | `a1d81ef` | 原版相机模型与视角操作 | `src/camera.rs` | 17 tests |
| 4 | `964a303` | PCG 随机数与采样工具 | `src/rng.rs`, `src/sampling.rs` | 28 tests |
| 5 | `eee1a73` | 场景模型、`.scn` 解析、6 个内置场景 | `src/scene/*`, `scenes/*.scn` | 51 tests |
| 6 | `626c259` | CPU 参考路径追踪器 | `src/render/cpu.rs`, `src/render/mod.rs` | 64 tests |
| 7 | `beabeee` | wgpu + WGSL 计算后端与对拍 | `src/render/gpu.rs`, `shader.wgsl`, `tonemap.rs` | 77 tests |
| 8 | `3ea7861` | 全新 egui 中文界面与状态机 | `src/app.rs`, `history.rs`, `export.rs`, `ui/*` | 84 tests + QA 截图 |
| 9 | `590a527` | 真实窗口自动验收脚本 | `examples/gui_qa.rs` | 7 张验收截图（后来扩展到 8 张） |
| 10 | `3ace92b` | PNG 导出测试、全场景冒烟、性能探针 | `src/export.rs`, `src/render/gpu.rs` | 87 tests (+1 ignored) |
| 11 | `3daca8f` | CPU 参考对照快照与复杂场景提示 | `src/app.rs`, `ui/dialogs.rs`, `ui/top_bar.rs` | 87 tests + `08_cpu_reference.png` |
| 12 | `a680516` | 无控制台启动、应用内日志、按屏幕定窗口、Blender 风格导航 | `src/logging.rs`, `src/windowing.rs`, `ui/logs.rs`, `ui/viewport.rs`, `src/camera.rs` | 97 tests + 14 张验收截图 |
| 13 | `34c11e2` | 康奈尔盒图标：exe 资源 + 运行时窗口/任务栏/顶栏 | `assets/*`, `build.rs`, `src/branding.rs` | 98 tests |
| 14 | `20ee5a3` | extraScenes 的 8 个场景与 `tracer smallpt` 经典语义 | `scenes/*.scn`, `src/scene/*`, `src/render/cpu.rs`, `shader.wgsl`, `render/gpu.rs` | 113 tests (+1 ignored) |
| 15 | `af15b67` `1d5f168` | 文档提交（README / 架构 / 本导读 / AGENTS.md） | `README.md`, `docs/*`, `AGENTS.md` | 全绿 |

阅读路线建议：**2 → 3 → 4 → 5 → 6 → 7** 是“算法主干”；**8 → 9 → 10 → 11 → 12 → 13** 是
“把它做成产品并验证”；**14** 回到算法，讲当原版语义与 SmallptGPU 语义冲突时怎么两条路都保留。
每节末尾的“可以停下来想想”都是下一页代码在回答的问题。

---

## 1. `5cb67c5` — 先把地基与规则写清楚

**做了什么**

- `Cargo.toml`：edition 2024、`rust-version = "1.95"`（后来 eframe 0.38 的最低要求）、MIT、`publish = false`；
- dev profile 把优化级别提到 1（全优化 debug 会让路径追踪慢得没法调试；全不优化又会让 CPU 参考实现跑不动），
  第三方依赖在 dev 下也开 `opt-level = 2`，拖滑条才跟手；release 用 `lto = "thin"`、`codegen-units = 1`；
- crate 级 `#![forbid(unsafe_code)]` 与 Clippy `all` 警告；
- `LICENSE` 保留 SmallptGPU2（David Bucciarelli, 2009）与 smallpt（Kevin Beason, 2008）的署名；
- `src/main.rs` 此时只是一个占位入口。

**读什么**

`Cargo.toml` 的 `[profile.dev]` / `[profile.dev.package."*"]` 两段；`LICENSE` 顶部三行版权。

**可以停下来想想**

> 为什么一个教学渲染器也要认真写 release profile 和 lint 级别？
> ——因为“好学”不等于“可以乱”：先立好线，后面每一笔都容易解释。

---

## 2. `80668e6` — `Vec3` 与 `Ray`：最小的数学层

**做了什么**

- `Vec3 { x, y, z }`：`+ - * /`、`dot`、`cross`、`length_sq`、`length`、`normalize`、
  `clamped`/`lerp`/`max_component`；`#[repr(C)]` + `bytemuck::Pod`，编译期断言 12 字节；
- 约定：`a * b` 是**逐分量乘**（颜色调制），`v * 2.0` 是标量缩放；
- `Ray { origin, direction }` 与 `at(t)`；方向约定是单位向量，`t` 即距离；
- `src/lib.rs` 作为库入口（这样 CLI `main.rs` 和测试/示例可以共享代码）。

**先读**

1. `math.rs` 顶部模块文档（颜色、方向、位置三重复用同一个类型）；
2. `Vec3::cross` 的右手定则实现；
3. 文件底部 7 个测试，尤其 `dot_and_cross_follow_geometry` 的恒等式
   `|a × b|² = |a|²|b|² − (a·b)²` 与 12 字节布局测试。

**踩坑记录**

最初在测试里为了写 `a.sub(b)` 多写了一个本地 trait，后来删掉改成普通的 `(a - b).length()`。
保持测试代码同样直白，也是可读性的一部分。

**验收**：`cargo test` → 7 个测试通过。

---

## 3. `a1d81ef` — 相机：忠实还原旧公式，同时让视角可操作

**做了什么**

- `Camera { origin, target, fov_degrees }`，派生数据按需计算，不保存多余的 `dir/x/y`；
- `Camera::basis(width, height)` 复刻原版 `UpdateCamera`：
  `right = normalize(forward × Y) × (width·fov_rad/height)`、`up = right × forward` 再乘 `fov_rad`；
  `fov_rad` 直接作为平面缩放（不是 `tan`）——模块文档写明了这一点；
- `CameraBasis::ray(x, y, jitter_x, jitter_y)`：左上角原点，`kcy = 0.5 − (y+…)/h`，
  方向 = `forward + right·kcx + up·kcy`，先归一化方向，再沿该方向前移 `0.1`；
- 新操作：`look`（原地环顾）、`orbit`（绕注视点）、`pan`、`fly`（前向/右向/世界 Y）、`dolly`；
  俯仰限制 ±89°，正对天顶时用备用参考轴避免叉积为零导致 NaN。

**先读**

`basis` 与 `ray` → `rotated_forward`（yaw 绕 Y、pitch 绕右轴）→ `dolly` 里的 `clamp(-0.98,0.98)`。
测试里 `center_ray_points_forward_and_corner_rays_span_the_plane` 用 801×601 的奇数分辨率让中心像素
恰好落在 `(0,0)`（800×600 时中心在像素之间，会出现 0.00065 的偏移——这是真实发生的测试失败）。

**可以停下来想想**

> 原版为什么把相机射线起点前移 0.1？为什么 `w`/`s` 沿 `camera.dir` 而 `a`/`d` 沿 `x` 轴？
> ——前者是避免自相交的小技巧；后者在 `UpdateCamera` 里已经算好，是相机局部坐标系。

**验收**：17 个测试通过，包含 10 个相机新测试。

---

## 4. `964a303` — 随机数与采样：用纯函数取代“种子缓冲”

**做了什么**

- `pcg_hash(input)`：32 位 PCG 哈希（乘法/加法全部 `wrapping_*`，否则 debug 会溢出 panic）；
- `seed_for_pixel(seed, pixel_index, sample_index)`：先混像素与样本，再混用户种子；
- `Rng::new/next_u32/next_f32/next_signed`：`next_f32` 取高 24 位乘 `2^-24`，值严格落在 `[0,1)`；
- `sampling::sample_uniform_sphere`：球面面积均匀取点（用于灯面采样）；
  `sample_cosine_hemisphere`：原版的 `u/v/w` 正交基 + 余弦加权（`u·cos(r1)√r2 + v·sin(r1)√r2 + w·√(1−r2)`），
  随机数消耗顺序也与原版一致；
- 用一份**独立的 Python 实现**算出 PCG 测试向量硬编码进测试，避免“Rust 实现对拍自己”。

**先读**：`seed_for_pixel`（为什么三个输入要各自先混一遍）、`sample_cosine_hemisphere` 的推导注释。

**可以停下来想想**

> 为什么用 `next_u32() >> 8` 再乘 `2^-24`，而不是 `as f32 / u32::MAX as f32`？
> ——后者有极小概率恰好得到 1.0，会把“概率”变成非法值。

**验收**：28 个测试通过。`cosine_hemisphere_mean_points_along_the_normal` 检查 16384 个样本的均值
接近 `2/3·n`——这是余弦加权分布的理论均值。

---

## 5. `eee1a73` — 场景：读文件、给中文报错、把六个故事装进口袋

**做了什么**

- `scene/mod.rs`：`Material { Diffuse=0, Specular=1, Refractive=2 }`、`Sphere`、`Scene`；
  `Sphere::is_emissive()` 检查**三个分量**，修掉原版 `viszero` 只查 x 两次的 bug；
- `scene/parser.rs`：手写解析器，`camera` → `size` → `sphere × n`；支持空行与 `#` 注释（行尾也可）；
  每一项错误都带**行号 + 字段名 + 具体值**（例如 `第 3 行：球心 Y 不是合法的数字…`），并检查
  半径 > 0、材质 0/1/2、相机不重合、行数不足/多余、NaN/Inf；
- `scene/library.rs`：6 个 `.scn` 从 David Bucciarelli 的 SmallptGPU v1.6 / SmallptGPU2 v2.0
  分发包的 `scenes/` 逐字节复制（社区移植的项目自带场景，不是 Kevin 的声明；来源详见 `docs/scenes.md`），
  用 `include_str!("../../scenes/…")` 编进程序；附中文 `title`、`short_title`（按钮用）、`blurb`；
  `complex.scn` 共 783 球、1 灯；
- 默认场景 = `cornell`。

**先读**：`parser.rs` 的 `parse_scene`（每一步错误怎么附行号）→ `library.rs` 的 `BUILTIN_SCENES` →
测试 `all_builtin_scenes_parse_with_expected_sizes`（当前版本已扩到 18 个场景，含 Quad 示例）。

**可以停下来想想**

> 原版 `fscanf` 的 `size 999999999` 会怎样？为什么这里要设 `MAX_SPHERES = 1_000_000`？
> 允许 `#` 注释后，`.scn` 能否拿来做学习笔记？

**验收**：51 个测试。测试会解析每个内置场景并断言球数/灯数（cornell 9/1、simple 5/1、caustic 3/1、
caustic3 5/1、cornell_large 9/1、complex 783/1）。

---

## 6. `626c259` — CPU 参考实现：把 `Radiance` 一行一行讲清楚

**做了什么**

- `render/cpu.rs`：
  - `intersect_sphere`（二次方程的两个根、`EPSILON`）、`intersect_scene`（**倒序**遍历、严格 `<`，
    距离相同时取下标更大的球，复刻原版 tie-break）、`is_occluded`；
  - `sample_lights`：对每盏发光球均匀取面点、检查法线两侧余弦、遮挡、贡献
    `4πr²·wi·wo / d²`；
  - `radiance`：完整的 DIFF / SPEC / REFR、`last_bounce_was_specular` 发光门控、
    玻璃 `eta`、全内反射、Schlick 形式 Fresnel、`P=0.25+0.5Re` 的概率选择；
  - `sample_pixel_radiance`：种子 → 两次抖动 → 射线 → `radiance`；
  - `render_reference`：样本外层、像素内层的朴素平均。
- 常量：`EPSILON=0.01`、`MAX_DEPTH=6`（`depth > 6` 时返回，所以最多 7 次命中）、`GLASS_IOR=1.5`；
- 注释中解释：为什么漫反射没有俄罗斯轮盘赌、为什么直接光采样沿用原版保真写法——在吞吐量
  已含 `albedo` 后仍直接乘 `4πr²` / 整个 Quad 面积，而不是严格 Lambert BRDF + 均匀面积 PDF
  推导的 `4r²` / `area/π`（相对多一个 `π` 因子，不要顺手改实现）、
  `last_bounce_was_specular` 初值为真意味着什么。

**先读**（建议按调用链）

`sample_pixel_radiance` → `radiance` → `intersect_scene`/`intersect_sphere` → `sample_lights` →
`sample_cosine_hemisphere`。

**踩坑记录**

为了验证不是“自说自话”，我们临时写了一个 `examples/cpu_preview.rs` 把 160×120×4 spp 的康奈尔盒
渲染成 PPM，再用 Pillow 转 PNG 人工看了构图/红蓝墙/镜面/玻璃——对了才提交。提交时删掉了
临时示例（后来有了正式 QA 工具）。

**验收**：64 个测试（新增 12+ 个 CPU 测试，其中一项重复测试随后删除）。测试覆盖近根/远根、
球内命中、遮挡距离边界、仅 z 分量发光、直接光可见与遮挡、确定性、累积均值、三个复杂场景有限。

---

## 7. `beabeee` — GPU：WGSL 重写同一套算法，并与 CPU 对拍

这一步文件最多、也最容易踩坑。按“数据先行”的顺序读：

1. **`render/shader.wgsl` 顶部**：`GpuSphere`（48B）、`GpuCamera`（64B）、`Globals`（当时
   48B；后来 smallpaint 的 native/亮度字段把它扩成 64B）与 binding 表。注意 `vec3<f32>`
   的 16 字节对齐与后面的标量刚好互补；文档里把偏移写成了表。
2. **`render/gpu.rs` 的数据结构**：`GpuSphere/GpuCamera/GpuGlobals` 都是 `#[repr(C)] + Pod`；
   `const _: () = { assert!(size_of::<…>() == …) }` 在编译期检查；测试又用 `offset_of!` 逐字段钉死。
3. **WGSL 算法部分**：`pcg_hash`/`seed_for_pixel`/`rng_next_*`、`sample_*`、`intersect_*`、
   `sample_lights`、`radiance`——与 `cpu.rs` 对照读。注释标明了哪些 `select` 对应 Rust 的哪个 `if`。
4. **`accumulate` 与 `present`**：`accumulation` 是 `vec4<f32>`（xyz 和、w 计数）；
   `present` 做平均、曝光、tone map（0 Clamp / 1 Reinhard / 2 ACES）、`pow(1/gamma)`，写 RGBA8。
5. **`GpuRenderer`**：`new`（着色器、两个 pipeline、layout、buffer、bind group）、`set_scene`
   （尺寸变了自动 `resize`、必要时重建球缓冲与 bind group、上传相机基向量）、`clear_accumulation`、
   `render_samples`、`set_tone_mapping`、`read_accumulation`、`read_display_rgba8`。
6. **`render/tonemap.rs`**：与 WGSL 展示公式对应的 CPU 版本；默认 Clamp + 2.2 时与原版 `toInt` 等价。

**踩坑记录（WGSL 编译器教的三课）**

- 一开始写 `var rng = Rng { state: seed_for_pixel(...) };` → naga 报 “expected `;`, found `{`”。
  改成位置构造 `Rng(seed)`。
- `radiance` 里有无限 `loop` 且只在内部 `return`，但函数末尾没写 `return total;` → 类型检查失败。
  补上一条不可达的 return（并保留注释）让编译器满意。
- 第一版测试期望空场景的累积是 `[0,0,0,0]`，实际是 `[0,0,0,1]`——空场景也**有样本计数**，
  只是辐射亮度为零。修正断言。

**怎么验证**

- `gpu_and_cpu_agree_for_cornell_statistically`：64×48、4 spp、seed 2026。实测
  `relative_l1 = 7.402781e-4`、`corr = 0.999996`、平均亮度和 `7.16341` vs `7.16231`；
  37/3072 像素超过 2% 相对误差（绝大多数是阈值附近分叉/极小值），断言阈值留了充分余量。
- `gpu_render_is_deterministic_and_seed_sensitive`、`gpu_accumulation_adds_samples_and_clear_resets_it`、
  `gpu_display_texture_uses_the_same_tonemap_as_cpu_reference`（17×13 专门测 256 字节行填充）、
  `gpu_handles_an_empty_scene_and_zero_sample_requests`。
- 临时 `gpu_preview` 示例渲染了 320×240×32 spp 的康奈尔盒并转 PNG 人工确认；RTX 4060 上
  5.78 ms（约 425 M 样本/秒）。提交前删掉临时示例。

**验收**：77 个测试通过；`cargo clippy --all-targets -- -D warnings` 干净。

**可以停下来想想**

> 为什么 GPU 不保存每像素的 RNG 状态？如果保存，增加了哪些同步与重置麻烦？
> 为什么 `present` 不与 `accumulate` 合并成一段循环？

---

## 8. `3ea7861` — 界面与状态机：把算法做成好用的桌面工具

这一笔最大（15 个文件，约 7200 行）。建议从状态机往外观读，不要从像素细节开始：

1. **`src/app.rs` 的字段分组**：场景/历史、渲染设置、运行状态、GPU 句柄、纯 UI 状态；
   `RenderSettings::display()` 把不需要重采样的三项拿出来。
2. **`Action` 与 `apply_action`**：切场景、打开/保存文件、撤销/重做、重置、暂停、单步、聚焦、
   换种子、CPU 对照、专注模式、帮助/关于、退出。数字编辑**不**走 Action。
3. **`sync_after_ui`**：每帧 `history.track(&scene)` 自动发现变化 → 设定 `pending_scene_upload`；
   若 `pending || 尺寸变 || 种子变`：`gpu.set_seed`、`gpu.set_scene`、必要时 `reregister_texture`
   （旧 TextureId 延迟到下一帧释放）、清空统计与 `next_batch`；已完成的场景编辑会自动继续，
   暂停中的编辑只给 1 个样本预览。显示设置变化只 `set_tone_mapping`。
4. **`render_step`**：自适应批大小公式（`clamp(budget/measured,0.5,4)`，`next_batch` 限制 1..=512），
   目标采样与自动暂停，`request_repaint`。
5. **`handle_shortcuts`**：`consume_shortcut` 处理 Ctrl 组合；`egui_wants_keyboard_input` 时让路；
   按住类用 `key_down` + `stable_dt`；`Shift`+方向键走球体微调、否则环顾。
6. **`history.rs`**：快照 + 450ms 合并 + 64 步上限；`undo/redo` 后清 `last_change`。
7. **`ui/mod.rs` 的每帧顺序**：`free_retired_textures` → `handle_shortcuts` → 画顶/底栏与左右面板
   （收集 `Vec<Action>`）→ 中央视口（直接改相机/选中球）→ `apply_action` → `sync_after_ui` →
   `dialogs::show` → `render_step`。
8. **各面板**：`top_bar.rs`（菜单、撤销/重做、状态胶囊）、`left_panel.rs`（场景/球体两页签）、
   `right_panel.rs`（渲染控制/分辨率/显示/统计/相机/高级）、`viewport.rs`（图片矩形换算、
   HUD、拾取、轨道/平移/推拉、瞄准圈投影）、`dialogs.rs`（帮助、关于、错误、Toast）、
   `theme.rs` / `widgets.rs`。
9. **`main.rs`**：`eframe::NativeOptions`（1480×920、最小 1120×720、强制 wgpu、`system_font_fallback: true`）、
   `run_native`。

**踩坑记录（egui 0.38 是 API 变化很大的一版）**

- `App` trait 不再是 `update(ctx, frame)`，而是 `ui(&mut self, ui: &mut egui::Ui, frame)`；
  `TopBottomPanel/SidePanel` 换成了统一的 `egui::Panel::{top,bottom,left,right}(...).exact_size(..).show(ui, ...)`；
  `CentralPanel::default()` 变成 `CentralPanel::no_frame()/default_margins()`；
- `context.screen_rect()` → `content_rect()`、`ui.id()` → `ui.scope_id()`、`Id::new` → `Id::unique`、
  `ctx.wants_keyboard_input()` → `egui_wants_keyboard_input()`；
- `Panel` 的右对齐子布局会吃到右侧内边距之外：顶栏状态胶囊最初被裁切。解决：在 right-to-left 布局开头
  `item_spacing.x = 0` 并 `add_space(14)` 把内容推回来；
- 帮助窗口默认 340×420 高，刚打开时内容被截断；用 `default_size([660, ...])` 给足够高度；
- 左栏第一版的 4 个材质胶囊在 `horizontal_wrapped` 中换行成竖条；改成明确的两行；
- **Tab 焦点冲突**：`Tab` 先被 egui 拿去移动键盘焦点，“场景”菜单按钮获得了焦点，随后 `Space`
  打开了场景菜单而不是暂停。专注模式改用 `Ctrl+B`，问题消失；
- 左栏 Objects 页在 920 高度下底部提示被裁掉：把列表高度从 226 降到 160，并包一层
  `ScrollArea`，宁可多滚一下也不藏内容。

**验收**：84 个测试全部通过；随后第 9 节的 QA 脚本在真实窗口里走通了 H/帮助、Ctrl+B 专注、
Space 暂停、点击选球、右键轨道、点击切场景。

---

## 9. `590a527` — 用真实窗口做验收，而不是只看单元测试

`examples/gui_qa.rs` 是这一笔的全部内容：

- `QaApp` 包住真实的 `SmallptApp` 并实现 eframe 的 `raw_input_hook`/`ui`；
- 按帧号注入 `egui::Event::Key` / `PointerMoved` / `PointerButton`——是真实输入管线，不是直接改字段；
- 用 `ctx.request_screenshot(|image: Arc<ColorImage>| …)`（eframe wgpu 支持）把画面存成
  `target/qa/*.png`；`ColorImage::resolution()`/`pixels()` 转成 `image::RgbaImage`；
- 调度表：`H`(100) → Esc(124) → Ctrl+B(131) → Ctrl+B(156) → Space(163) →
  左键点镜面球(190-193) → 右键从(700,470)拖到(760,470)(212-223) → 点击场景页(246-248) →
  点击「三原色球」(254-256) → `C`(274)；截图在 90/118/150/182/207/238/270/294 帧。
- QA 循环里每次 `ctx.request_repaint()`，保证暂停后脚本的帧仍继续推进。

**重要细节**

- `Modifiers::COMMAND` 要同时写进 `Event::Key { modifiers, .. }`，`consume_shortcut` 才会匹配；
  单独发送 `Key::B` 没有用。
- 坐标按 1480×920 逻辑窗口编写：点击镜面球用的是 `(590, 544)`（由 01 截图换算），场景页签 `(79,79)`、
  三原色球卡片 `(221,344)`。**改布局后必须同步更新**。
- 截图分辨率 2220×1380（1.5× DPI）；README 的图缩到了 1480×920。

> **后续补记**：提交 `097d845` 把 gui_qa 改为动态坐标并加入关键状态节点断言；其提交标题对
> 断言覆盖的描述较宽，实际并非每次注入都有断言，部分步骤靠截图人工核对，另有未覆盖交互。
> 点击位置改由 `SmallptApp::qa_layout` 等从上一帧布局矩形推导，不再需要随布局同步修改硬编码
> 坐标；当前验收范围与维护要求以 README、AGENTS.md 和脚本为准。

**验收**：7 张截图（在下一笔追加了第 8 张 CPU 对照）人工检查通过。

---

## 10. `3ace92b` — PNG 导出测试、全场景冒烟、性能探针

**做了什么**

- 新增 `src/export.rs`：`save_rgba_png(path, width, height, rgba)`；
  `SmallptApp::write_png` 改为先 `gpu.read_display_rgba8()` 再调它；
- 测试真实写出 2×2 PNG、读回魔术字节与像素；覆盖错误长度、0 宽高、路径不存在；
- `gpu_renders_all_builtin_scenes_without_errors`：6 个场景各 1 spp，检查有限、非负、非全黑
  （打印每场景耗时）；
- `gpu_benchmark_probe` 标 `#[ignore]`：手动运行才测性能，避免每次 `cargo test` 都被耗时拖慢。

**手动运行并记录结果**

```powershell
cargo test --release gpu_benchmark_probe -- --ignored --nocapture
```

| 场景 | 分辨率 | 样本/批 | 用时 | 吞吐 |
|---|---:|---:|---:|---:|
| 康奈尔盒 | 960×720 | 16 | 29.75 ms | 371.8 M 样本/秒 |
| 康奈尔盒 | 1024×768 | 16 | 34.01 ms | 370.0 M 样本/秒 |
| 三原色球 | 960×720 | 32 | 5.39 ms | 4100.7 M 样本/秒 |
| 复杂花园 | 640×480 | 1 | 29.43 ms | 10.4 M 样本/秒 |
| 复杂花园 | 960×720 | 1 | 65.00 ms | 10.6 M 样本/秒 |

**可以停下来想想**

> 为什么“三原色球”比康奈尔盒快这么多？（5 个球 vs 9 个球、没有玻璃/镜面、大量像素直接打到大地面）
> 为什么“复杂花园”只有 10 M 样本/秒？——每像素每条路径都朴素遍历 783 个球做求交与遮挡测试。

**验收**：87 个测试通过（+1 ignored）。

---

## 11. `3daca8f` — CPU 参考对照快照、复杂场景提示

**做了什么**

- `Action::OpenCpuPreview`、`CpuPreview { texture, width, height, samples, elapsed }`、
  `App::build_cpu_preview(ctx)`：取当前设置宽高 → 最长边缩到 240（球数 > 100 时 144）→
  普通 4 spp、复杂 1 spp → 调 `render::cpu::render_reference` → 用当前 tone map/EV/Gamma
  编码 → `ctx.load_texture("smallpt-cpu-preview", …)` 存进 app；
- `dialogs::show_cpu_preview`：`Window` 里显示图片、`CPU · w×h · spp · 秒 · 种子`，并明确
  “只用于教学对照，交互式渲染仍由 GPU 完成”；
- `handle_shortcuts` 把 `cpu_preview.is_some()` 也视为“有弹窗”，Esc 一并关闭；场景/相机/
  种子/分辨率/显示设置变化时把旧快照设为 `None`；
- `top_bar` 的「渲染」菜单加一项，帮助表加 `C`；QA 在 274 帧按 `C`，294 帧截下图 `08_cpu_reference.png`；
- complex 的简介与切换时的 Toast 提示“较重，建议降低分辨率”。

**验收**：三原色球 240×180×4 spp 的 CPU 快照在 QA 中用时约 13 ms；87 个测试通过；
8 张截图检查通过。

**可以停下来想想**

> CPU 用 4 spp 噪声明显、GPU 几秒就上千 spp——哪些差异来自算法、哪些来自硬件并行度？
> 如果把 `render_reference` 换成线程池或 GPU，哪些函数是完全可复用的？

---

## 12. `a680516` — 无控制台启动、应用内日志、按屏幕定窗口、Blender 风格导航

这一笔把“一个能渲染的窗口”变成“一个像桌面软件的东西”：双击就开、没有黑框、崩了有日志、
鼠标按 Blender 的习惯来。

**做了什么**

- `main.rs` 顶部 `#![cfg_attr(windows, windows_subsystem = "windows")]`：release 版不再附带
  控制台。代价是 `println!`/`eprintln!` 全部消失，于是日志必须有新去处；
- 新增 `src/logging.rs`：一个全局 `Log` 实现把记录写进 `Mutex<Store>` 里的环形缓冲
  （`MAX_ENTRIES = 2000`，超限丢最旧），`env_filter` 解析 `RUST_LOG`
  （默认 `warn,smallpt_gpu_rs=info`，所以 wgpu 的启动细节只留 warning/error）；
  `short_target` 去掉 `smallpt_gpu_rs::` 前缀，`local_time` 用 jiff 取 `HH:MM:SS.mmm`；
  `revision()` 是给界面做缓存键用的（后来的 `perf(ui)` 提交把它并进了 `snapshot()`：没新日志时
  直接复用同一份 `Arc`）；
- 新增 `ui/logs.rs`：`F12` 或「帮助 → 运行日志…」打开的 `egui::Window`，4 档级别筛选、
  关键字搜索、`stick_to_bottom` 自动滚动、复制显示项、清空；
- 新增 `src/windowing.rs`：`initial_inner_size(monitor_w, monitor_h)` 取逻辑尺寸的 85%，
  最小 **1024×640**（比第 8 节的 1120×720 更宽松）；`centered_outer_position` 按**外框**
  居中，标题栏不会把视觉中心带偏；`apply_default_geometry(cc)` 在 eframe 的 creator 回调里、
  第一帧显示前读取 `current_monitor()` 并发 `ViewportCommand::InnerSize/OuterPosition`；
- 鼠标导航改为 Blender 默认键位：**中键**环绕（第 8 节是右键，右键改成上下文菜单）、
  Shift+中键平移、Ctrl+中键缩放、滚轮以视图中心缩放、Shift+滚轮竖直平移；
  中键拖动中按右键取消本次导航（相机恢复到拖拽前的快照，`NavigationDrag` 存在 egui 临时数据里）；
- `Camera::zoom(factor, view_distance)`：`origin` 与 `target` **一起**沿视线平移，
  方向不变、单次倍率夹在 0.1..=10。`view_focus_distance()` 从画面中心发 CPU 射线取真实
  命中深度——smallpt 的 `target` 常常只是相机前方 1 个单位的锚点，拿 `|target − origin|`
  当尺度几乎推不动画面；
- `orbit_from_drag` 只翻转垂直分量，修正“向上拖却低头”的颠倒，并加两个回归测试钉住方向；
- 新增测试：环形缓冲只留最新 2000 条、模块前缀裁剪、85% 尺寸（含 1280×960 逻辑屏与最小
  尺寸托底）、外框居中、副屏偏移。

**踩坑记录**

- eframe 本来就会隐藏窗口直到第一帧画完，所以在 creator 里改尺寸不会先闪一下占位尺寸；
  拿不到显示器信息时退回 `NativeOptions::centered + 1480×920`；
- `Panel` 的右对齐子布局会吃到右侧内边距之外：顶栏状态胶囊最初被裁切。解决：在
  right-to-left 布局开头 `item_spacing.x = 0` 并 `add_space(14)` 把内容推回来；
- QA 脚本固定 1480×920 逻辑窗口（`clamp_size_to_monitor_size(false)`），否则坐标随显示器漂移；
  提交说明里写的“15 张截图”数错了，`SCREENSHOTS` 从这一笔起就是 14 项。

**可以停下来想想**

> 为什么用环形缓冲而不是直接写文件？（教学演示里“日志窗口即时可见”比持久化重要；
> 真要排查启动崩溃，需要的是另一条通道——见后续提交 `8020ded fix(main): 启动失败与崩溃时弹窗并落盘，不再静默退出`。）
> 环绕绕的是 `target` 锚点、平移缩放用的是命中深度——为什么两套尺度必须分开？

**验收**：97 个测试通过；14 张截图人工检查通过，README 的预览图全部换成新的 1480×920 缩小版。

---

## 13. `34c11e2` — 康奈尔盒图标：exe 资源与运行时图标是两条通道

**做了什么**

- `assets/app-icon.svg`：康奈尔盒主题的可编辑源稿（暖琥珀主色与界面一致）；
  `app-icon.png` 512px 给运行时用；`app-icon.ico` 含 16–256 px 七个尺寸；
  `assets/README.md` 记录怎么从 SVG 重新生成；
- `build.rs` 用 `winresource` 把 `.ico` 写进 Windows exe 资源段——这是资源管理器、
  桌面快捷方式看到的图标；
- 新增 `src/branding.rs`：`window_icon()` 解码内嵌 PNG，交给 `eframe::ViewportBuilder::with_icon`
  ——这是窗口标题栏、任务栏、Alt-Tab 看到的图标；`load_texture()` 把同一张图给顶栏，
  取代旧的手绘 “S” 方标；`examples/gui_qa.rs` 也复用 `window_icon()`；
- 测试 `embedded_icon_is_a_512px_rgba_png_with_transparent_corners`。

**为什么要两条通道都做**

> 只设置 exe 资源，窗口打开后标题栏仍是系统默认图标；只设置 `with_icon`，桌面上看到的
> 仍是空白 exe 图标。两者用的是同一份视觉，但走的是完全不同的 API。

**验收**：98 个测试通过；文档截图换成带新图标的版本。

---

## 14. `20ee5a3` — extraScenes 的 8 个场景，以及两种路径追踪语义

Kevin Beason 主页的 [extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt)
里有 8 个为原版 smallpt 写的场景：`sky`、`nightsky`、`island`、`vista`、`overlap`、`wada`、
`wada2`、`forest`。它们直接用第 7 节的 SmallptGPU 语义渲染会“失真”：内向发光的天空球
不会被 `sample_lights` 采到，wada2 的万花筒要靠远超 7 次命中的近完美镜面。

**做了什么**

- 原文是 C++ 表达式加球体定义，按 double 求值后写成 `.scn`（f32）；
  `.scn` 头部新增三条**可选**扩展行：`fov <度>`（还原 smallpt 的 `0.5135 rad` 视口缩放）、
  `tracer gpu|smallpt`（选择语义）、`offset <距离>`（射线**先归一化视线**再前移，
  extraScenes 多为 140，让 wada 的相机落进前端玻璃球内部）。不写这三行的旧文件语义完全不变；
- `scene/mod.rs` 加 `TracingMode { ExplicitLights, ClassicSmallpt }`，`Camera` 加 `ray_start_offset`；
  `parser.rs` 的三个可选头各 ~25 行“peek→查重→分词→校验”，重复字段会被拒绝；
  `library.rs` 的 `BUILTIN_SCENES` 扩到 14 个，并测试 wada 相机确实在前玻璃球内；
- `render/cpu.rs` 新增 `radiance_classic_smallpt`，`shader.wgsl` 新增 `radiance_classic`：
  不做直接光采样；命中发光体**不**按 `last_bounce_was_specular` 门控、不乘余弦，
  `total += throughput * emission` 后继续弹射；没有 `MAX_DEPTH = 6` 硬上限，
  第 6 次命中起用 `p = max(color)` 做俄罗斯轮盘；
- 原版在浅层玻璃处会同时求反射 + 透射两条分支；这里抽一次随机数只选一条，WGSL 不用递归。
  此后为修掉 `overlap` 在数万 spp 后的长尾萤火虫，经典模式的选分支概率改为真实菲涅耳
  反射率 `Re`、两分支权重都是 1（期望不变；原来的 `P = 0.25 + 0.5·Re` 与除法权重仍留在
  显式 SmallptGPU 语义中，见 architecture §4.5.4）；
- `GpuGlobals` 的 `tracing_mode` 字段与 WGSL `Globals` 同步，`accumulate` 入口按它分发；
  CPU/WGSL 的随机数顺序仍逐项一致：两次抖动 → `depth > 5` 先抽一次轮盘 → DIFF 抽两次 →
  REFR 在 `cos2t ≥ 0` 时抽一次；
- 新增测试：三行可选头的解析与报错、8 个场景的 `tracing_mode`、经典模式“漫反射命中后
  仍累加发光”与显式模式的对照、`overlap` 的 64×48×4 spp CPU/GPU 统计对拍
  （当前统计：relative L1 ≈ 3.88e-4、相关 0.999979，见 architecture §4.5.1/§7）。

**踩坑记录**

- `overlap` 的参考图对应默认 `offset 0.1`：写 `offset 140` 会让射线起点进入场景中唯一的玻璃球内部；
- `fov 29.421383` 用 f32 的 `to_radians` 会精确回到 `0.5135`，这是原版的视口缩放值；
- wada2 那种全镜面万花筒对浮点舍入极敏感，统计对拍刻意选了稳定的 overlap。

**可以停下来想想**

> 同一个 `.scn` 用两种语义渲染，哪一种才是“对的”？（取决于场景是为哪套算法写的；
> 这正是 `tracer` 行存在的理由。）
> 经典模式里把 `obj.e` 无条件加进去，为什么在显式模式里会重复计算光照？

**验收**：113 个测试通过（+1 ignored）；14 个内置场景全部冒烟渲染；场景页改为 2 列网格并加滚动区。

> **后续补记（2026-12-26）**：对照作者站点参考图与 extraScenes.txt 后做了两处保真修复。
> ① `tracer smallpt` 的求交改用 float-float（`Df` / `intersect_sphere_precise`），
> 并在 WGSL 用 `df_guard`（异或恒 0 的只读存储槽，后改为 binding 6 的
> `df_zero_source`；旧的 `globals._pad2` 写法会偶发被驱动优化穿透并产生自交条纹）
> 阻止驱动重结合掉 TwoSum 补偿——
> 修复 sky 在巨型球上的 f32 抵消色偏；② 查明站点
> [vista.png](../references/kevin-beason/vista.png) 与 extraScenes.txt 的 vista 声明矛盾
> （站点图来自太阳 ×2、天空发光 ×1/3、草地 ×3、没有前景玻璃装饰球与灌木的较早版本；重建版水面仍由折射材质球表示），
> 内置 `vista` 按站点图重建（22 球），新增 15 号内置 `vista_declaration` 保留声明原版（24 球）。
> 细节见 architecture §4.5.1、§4.5.2。
>
> 这些站点参考图现原样保存在
> [`references/kevin-beason/`](../references/README.md)：首页主图 `result_25k.png` 加 8 张
> More Scenes 原图；来源、SHA-256 与使用边界见 [references/README.md](../references/README.md)。

> **来源整理（2026-12-26）**：重新核对了 `smallpt.cpp`、`extraScenes.txt` 和
> SmallptGPU v1.6 / SmallptGPU2 v2.0 原始压缩包：6 个旧场景是 David Bucciarelli 的
> 社区移植分发包自带，并非 Kevin Beason 的声明；此前文档叫它们「原版 SmallptGPU 场景」
> 容易误读成原作者。现给 `BuiltinScene` 加 `BuiltinOrigin`（Beason smallpt /
> Beason extraScenes / Bucciarelli SmallptGPU）并在界面标出，另补上 Kevin
> `smallpt.cpp` 自带的原版 Cornell Box `smallpt_cornell`（与 SmallptGPU 改版 `cornell`
> 不是同一个场景）。新的来源总表见 `docs/scenes.md`。

---

## 15. 文档提交

- `af15b67`：重写 `README.md`（特性、截图、快速开始、鼠标/键盘表、项目结构、测试/验收/性能、
  已知边界、许可与致谢）；新增 `docs/architecture.md`（模块图、坐标系、算法伪代码、GPU 缓冲
  布局表、时序图、与原版 C++ 对照表、测试地图与扩展指南）；新增本导读与 `docs/images/`；
  修一处 rustdoc 链接警告（`history.rs` 里指向私有常量的链接）；
- `1d5f168`：新增 `AGENTS.md`，把高频易漏的约束（CPU/GPU 同构、手工 ABI、同步路径、保真项、
  场景注册、中文优先）与常用验证命令写成给协作者的说明。

**验收**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、
`cargo doc --no-deps`、`cargo run --release --example gui_qa` 全绿。

> **画面补记（2026-12-26）**：复现 `smallpt_cornell` 时发现两处经典模式没有完全对齐原版
> `smallpt.cpp` 的细节。① 天花板与墙的接缝：半径 1e5 的巨型墙球相交处，命中点距相邻墙
> 只有约 0.0046，旧版沿用显式模式的 `EPSILON = 0.01`，把真实命中当成自交丢掉，射线
> 穿出房间命中室外灯球形成白线。现在经典模式普通球用原版 `eps = 1e-4`，只对上一颗球
> 保留 0.01 自交保护；② 亮灯边缘：原版用 2×2 子像素 + tent 抖动，每个子像素先 clamp
> 到 [0,1] 再平均；旧版整像素平均后才截白，12 倍亮灯边缘只剩硬阶梯。现在经典模式
> 每像素 4 个累积槽，`present` / `read_display_linear` / CPU 快照统一走子像素 clamp。
> 根因、回归测试与 18,285 spp 验收见 architecture §4.5.6。

> **相机与导航重构（2026-12-27）**：第 3 / 10 节记录的 `Camera { origin, target }` 与
> "中键环绕" 已被自由相机模型替换。运行时相机只保存位置、偏航/俯仰、原版平面缩放与
> 射线起点偏移；`.scn` 的旧 `target` 只在加载时转成朝向。`navigation.rs` 接管会话态：
> 中键原地环顾、`Shift`+中键固定深度平移、`Ctrl`+中键/滚轮沿固定锚点推拉、`Alt`+中键
> 绕可见表面支点显式环绕，以及 `WASD`/`QE` 按住移动。实际 FOV 与旧式平面缩放分开显示；
> 长拖动、连续滚轮、按住键移动用 `EditHistory::track_grouped` 合并成一步，取消不污染
> 撤销/重做。`GpuCamera` 布局与原版成像公式未变，旧 `.scn` 出图兼容；取舍与新旧键位见
> architecture §3、§6.5 和 `docs/camera-navigation-proposal.md`。

---

## 读完之后可以试试的练习

1. **改一个数值**：把 `EPSILON` 改成 `0.1`，观察康奈尔盒玻璃球附近的变化；为什么原版选 0.01？
2. **加一盏灯**：在左侧对象页（球体编辑区）选中一个球，把自发光从 `0` 调到 `12`，再暂停后观察 `SampleLights`
   遍历次数翻倍对噪点/速度的影响。
3. **证明 `cos2t` 分支**：在 CPU `radiance_explicit_lights` 的 REFR 分支临时加计数器，验证全内反射不消耗随机数；
   同时确认显式模式进入 REFR 时已把 `last_bounce_was_specular` 置为 true，所以反射后的发光仍计入（经典模式没有这个门控变量）。
4. **写一个新场景**：用 `#` 注释记录你的光路假设，加载后在 `C` 的 CPU 对照与 GPU 画面间比较。
5. **扩展题**：给 783 个球加一个均匀网格/BVH，并让 `GpuSphere` 缓冲新增加速结构；
   或者把「多设备负载均衡」以原版的性能指数思路做回来（会是一组新的提交）。
6. **比较两种语义**：把 `overlap.scn` 里的 `tracer smallpt` 删掉再加载，观察内向发光球
   在 SmallptGPU 语义下为什么采不到光；再把 `wada2` 的轮盘阈值从 5 改成 2，看万花筒怎么变。
