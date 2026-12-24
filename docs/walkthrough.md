# 分阶段源码导读：跟着 11 个提交读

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

> 后续的文档提交只增加 `README.md`、`docs/`；最后几笔里对代码的修改都记在对应的小节里。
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

阅读路线建议：**2 → 3 → 4 → 5 → 6 → 7** 是“算法主干”；**8 → 9 → 10 → 11** 是“把它做成产品并验证”。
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
  方向 = `forward + right·kcx + up·kcy`，起点沿未归一化方向前移 `0.1` 后再归一化；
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
- `scene/library.rs`：原版的 6 个 `.scn` 从 `D:\biancheng\SmallptGPU-v2.0\scenes` 逐字节复制，
  用 `include_str!("../../scenes/…")` 编进程序；附中文 `title`、`short_title`（按钮用）、`blurb`；
  `complex.scn` 共 783 球、1 灯；
- 默认场景 = `cornell`。

**先读**：`parser.rs` 的 `parse_scene`（每一步错误怎么附行号）→ `library.rs` 的 `BUILTIN_SCENES` →
测试 `all_builtin_scenes_parse_with_expected_sizes`（当前版本已扩到 14 个场景）。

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
- 注释中解释：为什么漫反射没有俄罗斯轮盘赌、为什么直接光采样里没有 `1/π`、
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

1. **`render/shader.wgsl` 顶部**：`GpuSphere`（48B）、`GpuCamera`（64B）、`Globals`（48B）与
   五个 binding。注意 `vec3<f32>` 的 16 字节对齐与后面的标量刚好互补；文档里把偏移写成了表。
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

## 12. 文档提交（本文件所在）

- 重写 `README.md`：特性、截图、快速开始、鼠标/键盘表、项目结构、测试/验收/性能、
  已知边界、许可与致谢；
- 新增 `docs/architecture.md`：模块图、坐标系、算法伪代码、GPU 缓冲布局表、时序图、
  与原版 C++ 对照表、测试地图与扩展指南；
- 新增本导读与 `docs/images/` 的缩小截图、2048 spp 的康奈尔盒成图；
- 修一处 rustdoc 链接警告（`history.rs` 里指向私有常量的链接）。

**验收**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、
`cargo doc --no-deps`、`cargo run --release --example gui_qa` 全绿。

---

## 读完之后可以试试的练习

1. **改一个数值**：把 `EPSILON` 改成 `0.1`，观察康奈尔盒玻璃球附近的变化；为什么原版选 0.01？
2. **加一盏灯**：在「球体」页选中一个球，把自发光从 `0` 调到 `12`，再暂停后观察 `SampleLights`
   遍历次数翻倍对噪点/速度的影响。
3. **证明 `cos2t` 分支**：在 CPU `radiance` 的 REFR 分支临时加计数器，验证全内反射不消耗随机数、
   也不改变 `last_bounce_was_specular`。
4. **写一个新场景**：用 `#` 注释记录你的光路假设，加载后在 `C` 的 CPU 对照与 GPU 画面间比较。
5. **扩展题**：给 783 个球加一个均匀网格/BVH，并让 `GpuSphere` 缓冲新增加速结构；
   或者把「多设备负载均衡」以原版的性能指数思路做回来（会是一组新的提交）。
