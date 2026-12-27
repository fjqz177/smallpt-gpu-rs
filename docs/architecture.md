# 架构与数据流

本文回答三个问题：**代码分成哪几层、一帧画面如何从按键走到像素、原版 C++ 的每个概念现在住在哪里。**
如果你想按提交顺序跟着读代码，请看 [walkthrough.md](walkthrough.md)。

## 1. 设计目标

| 目标 | 在代码里的体现 |
|---|---|
| 先能看懂，再谈性能 | 手写 `Vec3` 而不是引入重型数学库；CPU 参考实现与原版 `Radiance` 逐句对应；WGSL 与 `cpu.rs` 同构并带中文注释 |
| 算法忠实 | 显式模式保留 `EPSILON = 0.01`，经典模式恢复原版 `1e-4`（逐球自交保护）与 2×2 子像素 clamp；7 次表面交互、漫反射无俄罗斯轮盘赌、玻璃菲涅耳概率、直接光采样公式、发光门控也保留 |
| 现代、少依赖 SDK | `wgpu` 计算着色器（WGSL）取代 OpenCL C；`eframe / egui` 取代 GLUT |
| 可验证 | CPU/GPU 同种子对拍；逐项布局断言；真实窗口的自动截图验收；手动性能探针 |
| 结构清晰 | 共享内核（`math → camera/rng/sampling → scene → render`）单向依赖；`app` 通过 `ui::draw` 调度界面并接收 `Action`，界面不直接管理 GPU 资源 |
| 安全 Rust | crate 级 `#![forbid(unsafe_code)]`；无 `unsafe`；用 `bytemuck` 安全地把普通结构体当字节用 |

## 2. 模块地图

> 读图：箭头表示调用或数据流。`app.rs` 是唯一总调度；`ui/*.rs` 只负责画界面与收集操作，具体行为由应用层实现；最下面的内核不依赖 egui / wgpu。

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ main.rs · 启动入口：安装日志 / panic 兜底 · 窗口参数与图标 · run_native      │
│ 配套  logging.rs 运行日志 · windowing.rs 默认窗口 · branding.rs 品牌图标     │
└───────────────────────────────────────┬──────────────────────────────────────┘
                                        │ 创建 SmallptApp
┌───────────────────────────────────────▼──────────────────────────────────────┐
│ 应用  app.rs · SmallptApp：状态机 / Action / sync_after_ui / 自适应帧调度    │
│ 状态  Scene · RenderSettings · EditHistory · NavigationController · GPU      │
│ 协作  ├─ history.rs      整份 Scene 快照 · 撤销/重做 · 显式手势分组          │
│       ├─ navigation.rs  相机手势 · 固定锚点 · 经 render::cpu 求交取深度      │
│       └─ export.rs      PNG8 / PNG16 / HDR · 后台编码 · 原子写盘             │
└──────────────────┬────────────────────────────────────────┬──────────────────┘
                   │ 调用 ui::draw，收集 Action             │ 上传 / 提交 / 读回
┌──────────────────▼──────────────────┐  ┌──────────────────▼──────────────────┐
│ 界面  ui/*.rs · egui                │  │ 渲染  render::gpu · wgpu 30         │
│ top_bar · left_panel                │  │ 资源 / 管线 / 帧预算                │
│ right_panel · viewport              │  │ 显示纹理 / 读回 / 延迟释放          │
│ dialogs · logs                      │  │ shader.wgsl（内嵌源码）             │
│ theme · widgets                     │  │ accumulate + present                │
│ 只画界面 / 收集 Action              │  │ 显式 / 经典 / smallpaint            │
└──────────────────┬──────────────────┘  └──────────────────┬──────────────────┘
                   │                                        │
                   └────────────────────┬───────────────────┘
                                        │ 共享模型 / 算法 / 显示约定
┌───────────────────────────────────────▼──────────────────────────────────────┐
│ 内核  纯 Rust：不依赖 egui / wgpu，不持有 GPU 资源                           │
│ math.rs · camera.rs · rng.rs · sampling.rs                                   │
│ scene/{mod,parser,library}.rs：Sphere + Quad · .scn · 18 个内置场景          │
│ render::cpu：CPU 参考实现 / 求交拾取 / 对照快照                              │
│ render::tonemap：Clamp / Reinhard / ACES + 显示编码                          │
│ 追踪语义：显式 SmallptGPU / 经典 smallpt / smallpaint 绘画感                 │
└──────────────────────────────────────────────────────────────────────────────┘
```

一帧主线（在 `ui::draw` 内推进）：`handle_shortcuts → 画各面板并收集 Action → apply_action → sync_after_ui → render_step`；完整时序见 §6.2，GPU 侧批次调度见 §5.4。

**当前能力速览：**

- **追踪语义**：`Scene::tracing_mode` 选择显式 SmallptGPU、经典 smallpt 或 smallpaint 绘画感；`render::cpu` 与 `shader.wgsl` 各有一份对应实现，CPU 版还承担对拍、拾取和参考快照（§4.5、§4.6）。
- **几何**：`scene` 同时保存 `Sphere` 与有限面积 `Quad`，两者一起参与求交、发光体索引和直接光采样，GPU 上传为 `GpuSphere` / `GpuQuad`；对象编辑器目前仍只编辑球体（§4.7）。
- **相机与导航**：`camera.rs` 只存姿态与镜头；环顾、平移、推拉、环绕和按住键移动属于 `navigation.rs` 的 `NavigationController`，它经 CPU 求交取深度/支点，并通过显式分组把整段手势合并为一步撤销（§6.4、§6.5）。
- **导出**：`app.rs` 从 GPU 读回像素，`export.rs` 在后台线程编码 8 位 PNG、16 位 PNG 或 Radiance `.hdr`（保存 `read_display_linear` 的线性显示值，未应用 EV、最终色调映射与 Gamma；经典模式已含子像素 clamp），再以同目录临时文件 + rename 原子落盘（读回口径见 §5.5）。

| 层 | 文件 | 职责 | 不做什么 |
|---|---|---|---|
| 数学 | `math.rs` | `Vec3`、`Ray`、RGB 颜色运算、`Pod` 布局 | 不知道相机、场景、GPU |
| 相机 | `camera.rs` | `Camera`（位置/偏航/俯仰/旧式平面缩放）、`CameraBasis`、像素→射线、纯姿态操作与实际 FOV 换算 | 不保存注视点/支点，不拥有像素缓冲 |
| 导航 | `navigation.rs` | `NavigationController`：手势锁定、固定深度/锚点/显式支点、导航尺度、按住移动、撤销分组；经 `render::cpu::intersect_scene` 求交取深度与支点 | 不依赖 egui、不接触 GPU、不把会话状态写进场景或 `.scn` |
| 随机与采样 | `rng.rs`、`sampling.rs` | PCG 哈希、种子混合、均匀球面 / 余弦半球采样 | 不调用光线求交 |
| 场景 | `scene/{mod,parser,library}.rs` | `Sphere` + 有限面积 `Quad`、材质、相机数据、`.scn` 解析、18 个内置场景与 `TracingMode` 三种语义 | 不做求交、不接触 GPU |
| 渲染 | `render/{cpu,gpu,tonemap}.rs`、`render/shader.wgsl` | `cpu`：参考实现 / 求交拾取 / 对照快照；`gpu`：资源、管线、帧预算与读回；`shader.wgsl` 与 CPU 同构；`tonemap`：色调映射与显示编码 | 不懂 egui 控件 |
| 应用 | `app.rs` | `SmallptApp`：状态机、`Action`、同步、动作处理、自适应批次与后台导出调度 | 不写布局代码 |
| 应用服务 | `history.rs`、`export.rs` | 整份 `Scene` 快照撤销/重做（含显式手势分组）；PNG8 / PNG16 / HDR 编码、后台线程与原子写盘 | 不接触 egui 与 GPU 资源 |
| 界面 | `ui/*.rs` | `top_bar`、`left_panel`、`right_panel`、`viewport`、`dialogs`、`logs`、`theme`、`widgets`：只负责画与收集操作 | 不直接创建/销毁 GPU 资源；行为由 `app.rs` 实现 |
| 入口 | `main.rs`、`lib.rs` | 窗口参数、模块导出 | 业务逻辑都在库里 |
| 启动配套 | `logging.rs`、`windowing.rs`、`branding.rs` | 应用内环形日志、按屏幕比例计算并居中默认窗口、解码内嵌品牌图标 | 不接触场景与渲染资源 |

## 3. 坐标系、相机与像素

- 世界空间：右手系，**+Y 朝上**，相机默认朝 **−Z**。
- 图像坐标：**左上角原点**，行优先（`index = y * width + x`）。原版 GLUT 用左下角原点，
  这里等价地把 `y` 方向取反：`kcy = 0.5 - (y + 0.5 + jitter_y) / height`。
- 运行时相机是一台**自由相机**：`origin`（位置）、`yaw_degrees`、`pitch_degrees`、
  `plane_scale`（原版成像平面缩放，弧度）和界面不直接编辑的 `ray_start_offset`（默认 0.1）。
  旧 `.scn` 的 `camera ox oy oz tx ty tz` 只在 [`Camera::new`] 里用 `target - origin` 求一次
  朝向，不保存 `target`；环绕支点、推拉锚点与平移深度都属于应用层的导航会话，不属于相机。
  方向与基向量每次按需派生：

```text
forward = (-sin(yaw)·cos(pitch), sin(pitch), -cos(yaw)·cos(pitch))
right   = normalize(forward × Y)        // forward 正对 ±Y 时改用 forward × Z 兜底
up      = right × forward

成像平面：right_plane = right * (width * plane_scale / height)
          up_plane    = up    * plane_scale

像素内抖动 jx, jy ∈ [-0.5, 0.5]（渲染时随机；拾取时为 0）
kcx = (x + 0.5 + jx) / width  - 0.5
kcy = 0.5 - (y + 0.5 + jy) / height
dir = forward + right_plane * kcx + up_plane * kcy
ray.direction = normalize(dir)
ray.origin = camera.origin + ray.direction * camera.ray_start_offset   // 默认 0.1；extraScenes 多为 140
```

**原版视场公式的提醒**：`fov_rad` 被直接用作整个成像平面的高度缩放
（`up.length() = plane_scale`），而不是先取 `tan(fov/2)` 计算半高。像素的平面坐标
`kcx, kcy ∈ [-0.5, 0.5]`，因此成像平面全高为 `plane_scale`、半高为 `plane_scale / 2`；
垂直 FOV 按 `2·atan(plane_scale / 2)` 换算。这是 SmallptGPU 的历史写法，我们为了保真照搬，
标称 45° 对应的实际垂直视场是 `2·atan(0.7854/2) ≈ 42.9°`。内部字段 `plane_scale` 仍保存这个旧式缩放；
`.scn` 的 `fov <度>` 仍换算成 `plane_scale = radians(fov)`。界面不再把它误叫实际 FOV：

```text
实际垂直 FOV = 2 * atan(plane_scale / 2)
实际水平 FOV = 2 * atan(plane_scale * width / height / 2)
设置实际垂直 FOV 时：plane_scale = 2 * tan(垂直 FOV / 2)
```

默认旧式 45° 在面板显示 42.9°，`quad_cornell` 的 47.465378 显示 45.0°，
`smallpaint` 的 114.59156 显示 90.0°；渲染仍使用同一个 `plane_scale`，因此显示语义修正
不会改变出图。`.scn` 没有写回功能；若以后增加保存，规范锚点应写 `position + forward`，
旧式 `fov` 写 `plane_scale.to_degrees()`。

**extraScenes 的相机**：Kevin Beason 原版 smallpt 的相机在 `(50,52,295.6)`、视口缩放
`0.5135 rad`，并把每条相机射线写成 `Ray(cam.o + d*140, d.norm())`。这行 C++ 的实参
求值顺序没有写死；GCC 会先执行 `d.norm()`，所以官方构建实际沿**归一化方向**前移 140。
`extraScenes` 的 `.scn` 用可选行 `fov 29.421383` 还原 `0.5135 rad`（f32 的 `to_radians`
会精确回到 0.5135），用 `offset 140` 设置 `ray_start_offset`，原点仍是 `(50,52,295.6)`
（`overlap` 例外：[作者主页的参考图](../references/kevin-beason/overlap.png) 对应默认 0.1；
`offset 140` 会让射线起点落入场景中唯一的玻璃球内部）。
`CameraBasis::ray` 与 WGSL `camera_ray` 都先归一化 `dir`，再乘 offset：如果先乘未归一化的
`dir`，画面顶部像素的起点会被推到 y≈81.95，越过 y≈81.6 的天花板，形成最上方约四行的
白带（`smallpt_cornell_top_camera_rays_start_below_the_ceiling` 钉住这个回归）。
该偏移打包进 `GpuCamera.origin.w`。
其中 wada 依赖这个偏移把射线起点放进前端玻璃球内部；原有的 6 个 SmallptGPU 场景与 `quad_cornell` 省略 `offset`，使用缺省 0.1（`overlap` 也显式写 0.1）。

## 4. 共享的路径追踪算法

CPU 的 `render::cpu::radiance` 与 WGSL 的 `radiance` 是同一段伪代码的两种书写：

```text
radiance(ray, rng):
    total = 0; throughput = (1,1,1); last_bounce_was_specular = true; depth = 0
    loop:
        if depth > 6: return total                    # MAX_DEPTH = 6 → 最多 7 次表面命中
        hit = intersect_scene(ray)                   # 从后往前扫球，严格 < 才替换
        if miss: return total                         # 背景为黑
        p = ray.at(t); n = normalize(p - center)
        nl = n if dot(n, ray.d) < 0 else -n          # 朝向入射光线的法线
        if emission 任一通道 > 0:                     # 发光体
            if last_bounce_was_specular:
                total += throughput * emission * abs(dot(n, ray.d))
            return total
        match material:
          DIFF (0):
            last_bounce_was_specular = false
            throughput *= color
            total += throughput * sample_lights(p, nl, rng)
            ray = (p, sample_cosine_hemisphere(nl, rng))
          SPEC (1):
            last_bounce_was_specular = true
            throughput *= color
            ray = (p, d - 2·dot(n,d)·n)
          REFR (2):
            last_bounce_was_specular = true
            reflected = d - 2·dot(n,d)·n
            eta = 1/1.5 (进入玻璃) 或 1.5 (离开)
            cos2t = 1 - eta²·(1 - ddn²)
            if cos2t < 0: 全内反射 → throughput *= color; ray = reflected
            else:
                transmitted = normalize(d·eta - n·kk)
                fresnel = r0 + (1-r0)·c⁵;  p_reflect = 0.25 + 0.5·fresnel
                以 p_reflect 概率选反射，否则透射（各除以自身概率）
                throughput *= color * 对应权重
        depth += 1
```

上面是默认的 SmallptGPU 显式光采样语义（以及 `radiance` 的写法）。`tracer smallpt`
的经典语义见 §4.5，其中经典模式的玻璃分支概率与权重有一处只为降低方差、期望不变的改动；
`tracer smallpaint` 的绘画感 bug 语义见 §4.6，它不是无偏估计。

### 4.1 关键常量与规则

| 名称 | 值 | 来源 / 说明 |
|---|---|---|
| `EPSILON` | `0.01` | SmallptGPU 显式模式的最近根下限、阴影射线 `len - EPSILON` |
| `CLASSIC_EPSILON` | `1e-4` | 原版 `smallpt.cpp` 的 `Sphere::intersect` 阈值；普通球的经典求交用，见 §4.5.6 |
| `CLASSIC_MAX_DEPTH` | `1024` | 经典 smallpt 的安全深度上限；只在失控路径上截断，防止玻璃全内反射无限循环拖垮 CPU/GPU |
| `MAX_DEPTH` | `6` | 原版 `if depth > 6 return`；`depth=0..=6` → 最多 7 次命中 |
| 玻璃折射率 | 1.5（外部 1.0） | 原版写死 |
| Gamma | 2.2 | 默认值；界面上可调 |
| 曝光 EV | 0.0 | 新增的显示参数 |
| DIFF 的俄罗斯轮盘赌 | **无** | 原版为 SIMT 效率删除；我们保留此行为 |
| 玻璃的随机选择（显式模式） | 有 | `P_reflect = 0.25 + 0.5·Re`，两个分支分别除以概率；经典模式见 §4.5 |
| 发光计入条件 | 仅当 `last_bounce_was_specular` | 相机直看光源、镜面/折射之后看到光源才计入；漫反射命中发光体不加（它的贡献由直接光采样负责） |

### 4.2 直接光采样（`sample_lights`）

对每个发光图元（`emission` 任一通道 > 0；先球体，后 Quad）：

1. 用 `sample_uniform_sphere(rng)` 在单位球面均匀取方向 `unit`（两次 `rng_next_f32`）；
2. 灯面点 `q = center + radius·unit`，`to_light = q - hit_point`，`distance = |to_light|`；
3. `direction = to_light / distance`；`wo = dot(direction, unit)`：若 `wo > 0` 说明选在灯背面，跳过；
4. `wi = dot(direction, normal)`：若 `wi <= 0` 跳过（背面或切线）；
5. 若 `is_occluded(hit_point, direction, distance - EPSILON)` 跳过；
6. 否则贡献 `emission · (4π·radius² · wi · wo / distance²)`。

`4πr²` 是整颗发光球的面积，`sample_lights` 按均匀面积 PDF 取样并直接把该面积乘进贡献。
严格按 Lambert BRDF `albedo/π` 与均匀面积 PDF 推导，在吞吐量已经乘入 `albedo` 之后，
球灯的几何因子应为 `4r²`（即 `4πr²/π`）；当前实现沿用 SmallptGPU 原版保真写法，仍直接乘
`4πr²` 而不再除以 `π`，因此相对该推导多一个 `π` 因子，并不是 `π` 抵消。这是有意保留的
保真取舍，不要顺手改实现或系数。

对发光 Quad（双面发光）：先消耗两次随机数 `(s, t)` 均匀取参数点
`q = origin + s·u + t·v`（面积 PDF = `1/|u×v|`），再检查可见性，贡献
`emission · |u×v| · wi · |dot(direction, unit_normal)| / distance²`。严格按同一套
Lambert BRDF 与面积 PDF 推导，吞吐量已经含 `albedo` 后，面积因子应为 `|u×v|/π`；这里同样
沿用原版保真写法，直接乘整个面积 `|u×v|` 而没有除以 `π`，相对推导多一个 `π` 因子。
这里用 `abs` 是因为 Quad 两面都发光，具体实现见 §4.7。

### 4.3 随机数与两条路径的「顺序契约」

原版为每个像素维护并写回一对 MWC 种子。本版把随机数变成**纯函数的种子混合 + 每样本局部
PCG 流**，不需要种子缓冲：

```text
pixel_index = y * width + x
state = pcg_hash(seed ^ pcg_hash(pixel_index ^ 0x9E3779B9) ^ pcg_hash(sample_index + 0x85EBCA6B))
Rng.next_u32: state = state*747796405 + 2891336453;
              word = ((state >> ((state >> 28) + 4)) ^ state) * 277803737;
              return (word >> 22) ^ word
Rng.next_f32: (next_u32() >> 8) as f32 * 2^-24        // [0, 1)
```

**要使 CPU 与 GPU 对拍通过，两边必须按完全相同的顺序消耗随机数**（下面默认语义；
`tracer smallpt` 的顺序见 §4.5；`tracer smallpaint` 在两次抖动后只抽一次 `next_u32`
作为 Halton 起始下标，见 §4.6）：

1. 显式模式：每个样本先 `next_signed()` 两次 → `(jitter_x, jitter_y)`；
2. 进入 `radiance`；
3. `sample_lights` 只遍历发光图元（先球体后 Quad）；每盏球灯消耗 2 次
   （`sample_uniform_sphere`），每盏 Quad 灯消耗 2 次（`next_f32` 各一次）；
4. DIFF 的余弦半球采样消耗 2 次；
5. REFR 仅在 `cos2t >= 0` 时消耗 1 次（选择反射/透射）；全内反射不消耗随机数；
6. `SPEC` 不消耗随机数。

同一份顺序在 `src/rng.rs`、`src/sampling.rs`、`src/render/cpu.rs`、
`src/render/shader.wgsl` 里都写有提醒注释。数值上 CPU 与 GPU 的三角函数/幂函数误差、
以及 GPU 的乘法/归一化舍入会让极少数「恰好贴着阈值」的路径选择分叉——所以对拍验收采用
统计指标而非逐位相等（实测见第 7 节）。

### 4.4 相对原版的修正与升级

| 项目 | 原版 | 本版 |
|---|---|---|
| `viszero` | 检查 `v.x == 0` 两次（应查 x/y/z），z-only 发光被当黑 | `Sphere::is_emissive` 检查任一分量 > 0，并有回归测试 |
| `dp == 0` 法线 | `sign(0)=0` → `nl` 为零向量 | `if cos_in < 0 { n } else { -n }` |
| 随机数状态 | 每像素持久化 MWC 种子缓冲，结果受调度顺序影响 | 纯函数 `seed_for_pixel` + 局部 PCG 流；同种子完全可复现 |
| 累积缓冲 | 每像素 `Vec3` 均值的运行平均 | `vec4<f32>`：xyz 总和、w 计数；`present` 负责平均（数学等价、切换显示设置不丢样本）。经典模式每像素 4 个 `vec4` 子像素槽，见 §4.5.6 |
| 像素坐标 | 左下角原点（GLUT） | 左上角原点，与 PNG / egui 贴图一致 |
| 采样调度 | 前 20 帧每帧一个样本，之后时间预算递增；多设备分块 | 单 GPU，`render_samples(k)` 自适应帧预算；暂停中编辑 1 样本预览 |
| 显示 | 写死 Gamma 2.2，`toInt` | 默认 Clamp + 2.2 与原版等价；另可选 Reinhard / ACES、EV 曝光 |
| 场景文件 | `fscanf` + 简单报错 | 严格解析 + 行号中文报错 + 空行/`#` 注释 + 内嵌内置场景 |

默认语义下 `max depth`、`EPSILON`、相机起点偏移、45° 平面缩放、玻璃 IOR、直接光采样、
`last_bounce_was_specular` 发光门控这些**保真项均未改动**。

### 4.5 经典 smallpt 语义（`tracer smallpt`）

作者的 extraScenes 是为**原版 smallpt** 写的，因此 `.scn` 的可选头部行
`tracer smallpt` 会选择另一条同构实现：CPU 的 `radiance_classic_smallpt` 与 WGSL 的
`radiance_classic`。不写该行或写 `tracer gpu` 时，仍走上面 §4 的
SmallptGPU 显式光采样语义。当前内置场景中，6 个 SmallptGPU 场景与 `quad_cornell`（共 7 个）
使用这套默认显式模式；9 个 `BeasonExtraScenes` 条目（7 个按声明求值的场景、vista 声明对照
`vista_declaration`、按站点图重建的 `vista`）与 `smallpt_cornell` 共 10 个使用 `tracer smallpt`，
`smallpaint` 使用 `tracer smallpaint`。经典语义的区别：

- 不做直接光采样（不调用 `sample_lights`，也不消耗它的随机数）；
- 命中发光体后**不**按 `last_bounce_was_specular` 门控：`total += throughput * emission`
  （没有余弦因子），然后继续按材质弹射；这正是原版 `obj.e + f.mult(radiance(...))`；
- 漫反射仍按余弦半球采样；
- 没有 `MAX_DEPTH = 6` 硬上限：每次命中先 `depth += 1`，超过 5 后以 `p = max(color)` 做
  俄罗斯轮盘——存活时 `throughput *= color / p` 继续，失败时返回 `throughput * emission`；
  另有一个远高于正常路径的 `CLASSIC_MAX_DEPTH = 1024` 保险丝：玻璃 `color = 1` 时轮盘
  `p = 1` 永不失败，贴着临界角进入玻璃球的折射光若被数值误差判成 `cos2t < 0`（全内反射），
  会在球内沿对称弦无限反弹；CPU 与 WGSL 都在 `depth >= 1024` 时返回当前累计值。
- 玻璃仍用 `GLASS_IOR = 1.5` 与同一套 Snell / 菲涅耳公式。上游 `smallpt.cpp` 在 `depth ≤ 2`
  时同时求反射、透射两条分支，按 `Re`、`Tr = 1 - Re` 加权相加；`depth > 2` 时才以
  `P = 0.25 + 0.5·F` 抽一次随机数选择，并分别乘 `Re/P`、`Tr/(1-P)`。本项目 `ClassicSmallpt`
  不用递归或分支栈，在**所有深度**都抽一次以 `clamp(F, 0, 1)`（`F` 即真实菲涅耳反射率）
  为反射概率的单分支，两分支权重均为 1。每个深度上的期望都与上游一致，但浅层也从双分支
  加权改成重要性采样、深层更换了采样概率，方差不同；这一统一写法消除了原版深层 `P`
  分支在 `overlap` 中反复乘以透射权重造成的萤火虫（原因与实测见 §4.5.4）。
  `ExplicitLights` 才在所有深度沿用 `P` 选分支，并按概率做除法权重补偿。

随机数顺序在 CPU 与 WGSL 之间仍逐项一致：经典模式先用两次随机数做 §4.5.6 的 tent
抖动（`r = 2u; dx = r<1 ? √r−1 : 1−√(2−r)`；y 同理），再进入 `radiance_classic`；
`depth > 5` 先抽一次轮盘，DIFF 抽两次（余弦半球），REFR 在 `cos2t >= 0` 时抽一次
选择分支，SPEC 不抽。`overlap` 的 64×48×4 spp CPU/GPU 对拍在本机
relative L1 ≈ 3.9e-4、相关 0.999979；wada2 那种全镜面万花筒对浮点舍入极敏感，
对拍刻意选了稳定的 overlap（见 §7）。

`.scn` 还有可选行 `fov <度>`（缺省 45）、`tracer gpu|smallpt|smallpaint`（缺省 gpu；`smallpaint` 同时选择原生小画家约定）、`offset <距离>`
（缺省 0.1），均可按任意顺序写在 `camera` 与 `size` 之间；不写这些行的文件语义完全不变。
`size n` 后还可跟一行 `quads m`（缺省 0），随后写 `n` 行 `sphere` 与 `m` 行 `quad`（见 §4.7）。

#### 4.5.1 对齐原版 double 的 float-float 求交

原版 smallpt 的 `Sphere::intersect` 用 `double`，而 SmallptGPU 的 `SphereIntersect` 用
`float`。extraScenes 里有半径 1e4~1e5 的巨大球：按单位方向假设写成的
`b*b - op.dot(op) + rad*rad` 三个约 1e10
的数相减后只剩 1e5 量级，f32 的 24 位尾数会丢掉大量有效位。实测 sky 1024×768×1024 spp：
朴素 f32 相当于 C++ 改用 float + 同一算法，地面系统性少蓝约 4/255（平均 RGB
`[102.33,87.32,107.52]` 对 double 基准 `[101.83,88.09,111.52]`）；只要把 `intersect` 改回
double 就完全消失。

因此 `tracer smallpt` 专用一条高精度求交：CPU 的 `Df`（float-float，约 48 位尾数）与
`intersect_sphere_precise` / `intersect_scene_precise`，WGSL 有逐句对应的 `Df`、
`intersect_sphere_precise` / `intersect_scene_precise`。用 TwoSum 保存和误差、用
`mul_add` / `fma` 保存积误差，并刻意保持 (s, e) 的未规范化（lazy）表示。**WGSL 的
重结合许可**（规范允许实现重新结合浮点运算）会让 NVIDIA 驱动把 `a - (s - (s - a))`
这种 TwoSum 补偿项代简成 0；所以 WGSL 的 `df_guard` 把中间值异或一个「运行时恒 0、
但编译期未知」的值，阻止优化器化简。**这个零不能来自 uniform padding**：早期把零
放在 `globals._pad2`，真实窗口里偶发整个画面变成随样本累积的巨型球自交条纹；与
`df_guard(x) { return x; }` 的成图几乎一致，重采样不消失、重启进程才恢复。现在零值
放在 binding 6 的只读存储槽，每条路径开头读入 `var<private> df_zero` 后复用；存储读
不能被当作编译期常量，实测同一 UI 流程 10/10 次不再退化。回归测试
`gpu_classic_smallpt_keeps_float_float_precision_in_render` 在 320×240×64 下钉住
显示均值（正常约 113.8/255，守卫被去掉时约 151.6/255）。
与官方 double 基准的均值差 ≤0.3/255；64×48×4 spp 的
`gpu_and_cpu_agree_for_classic_sky_with_huge_spheres` 在稳定根与 tent 采样修复后实测
`relative_l1 ≈ 4.00e-4`、相关 0.999999。

判别式只是第一步：如果随后仍在 f32 里算 `(b−√D)/a`，在半径 1e5 的巨型球上会把两个 ~1e5
的数相减到只剩 ~0.01 的误差，恰好骗过 `EPSILON`，使漫反射后的下一次弹射再次命中同一颗
墙球，并在 `smallpt_cornell` 上形成同心环（不是物理“牛顿环”）。CPU 与 WGSL 现在都用
`(b+√D)(b−√D)=a·c` 的稳定根：起点在球内（`c<0`）且 `b<0` 时取 `c/(b−√D)`；
球内 `b≥0` 时 `(b+√D)/a` 本来就是同号相加；球外（`b>0`）的近根取 `c/(b+√D)`，
小于阈值时再试远根。**不能对球内一律用 `c/(b−√D)`**：玻璃球内 `c≈0` 时
`b−√D` 自己也会相消，会把玻璃折射算坏。回归测试
`precise_classic_intersection_keeps_smallpt_walls_on_the_surface` 用 960×720 的
`smallpt_cornell` 墙球像素钉住该精度——旧 f32 相消公式的 t 会偏约 0.008。
两次稳定根里的除法都会经过 `refined_div`：WGSL 的 f32 除法允许约 2.5 ULP 误差，
NVIDIA 上实测与 CPU 的 IEEE 除法差 1 ULP，用一次 FMA 残差修正把它拉回正确舍入值。
当前 CPU/GPU 对拍（64×48×4）：overlap `relative_l1 ≈ 3.88e-4`、相关 0.999979；
sky `relative_l1 ≈ 4.00e-4`、相关 0.999999；96 spp 的 vista 云层平均约 0.050/255。

**只有经典 smallpt 语义用 float-float**：显式 SmallptGPU 模式（上述 7 个内置场景）仍是原版
OpenCL 的 f32 语义，便于教学对照，并保留 `EPSILON = 0.01`。经典模式恢复原版
`smallpt.cpp` 的 `CLASSIC_EPSILON = 1e-4`，但只对普通球使用；从上一命中点出发时，
对上一颗球单独保留 0.01 自交保护（见 §4.5.6）。直接全局改成 1e-4 会让巨型球的
f32 命中点量化误差重新变成自交环，且 CPU/GPU 的舍入方向不同会使 sky / vista 对拍
从亚 0.1% 误差恶化到 30% 量级——回归测试同时钉住“接缝另一侧的球命中”和“上一颗球被保护”。

#### 4.5.2 官方 vista 图与 extraScenes.txt 声明互相矛盾

[Kevin 主页的 vista.png](http://www.kevinbeason.com/smallpt/vista.png)
（[本地副本](../references/kevin-beason/vista.png)）是暮色粉天空、没有前景玻璃装饰球和灌木；
而 [extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt) 里的 vista 声明
（蓝灰天空、含一颗半径 30 的透明球）渲染出来是另一个画面。逐项试算可复现官网图：
太阳发光 ×2、天空发光 ×1/3、草地颜色 ×3，并去掉半径 30 的前景玻璃装饰球与半径 8 的灌木；
重建版的水面仍由折射材质球表示。256 spp 下与官方图平均绝对误差约 1.9/255，只剩采样噪声；
相同声明的 Rust 结果与独立 C++ double 基准一致。
这说明站点图来自更早的一版场景，两份官方材料本身有冲突。本节与 §4.5.4 用到的原作者成图
统一保存在 [`references/kevin-beason/`](../references/README.md)，来源、SHA-256 与使用边界
见 [references/README.md](../references/README.md)。

内置场景的处理：`scenes/vista.scn` 按站点参考图重建（22 球，暮色）；另一个内置
`scenes/vista_declaration.scn` 逐字保留 extraScenes.txt 的声明原版（24 球）。`overlap`
继续按站点参考图用 `offset 0.1`（原版 main 的 140 会让画面出现大块黑色）。

#### 4.5.3 内置场景的作者/来源分组（`BuiltinOrigin`）

18 个内置场景分为五组，`BuiltinScene.origin` 是唯一数据源，界面标题下、卡片悬停
和文档都用它（详细证据与逐项表见 [scenes.md](scenes.md)）：

| 分组 | 数量 | 来源 |
|---|---:|---|
| `BeasonSmallpt` | 1 | `smallpt_cornell`：Kevin Beason `smallpt.cpp` 的 `spheres[]` 原文（灯半径 600、`.999` 镜面、`fov 0.5135 rad`、`offset 140`） |
| `BeasonExtraScenes` | 9 | 7 个按 `extraScenes.txt` 声明求值的场景、vista 声明对照 `vista_declaration`，以及按站点参考图重建的 `vista` |
| `BucciarelliSmallptGpu` | 6 | `cornell`、`simple`、`caustic`、`caustic3`、`cornell_large`、`complex`——David Bucciarelli 的 SmallptGPU v1.6 / SmallptGPU2 v2.0 分发包自带 `.scn` |
| `ZsolnaiSmallpaint` | 1 | `smallpaint`——Károly Zsolnai-Fehér 的 smallpaint 绘画感场景（2010；2026-12-20 官方 GitHub 归档，MITNC-1.0） |
| `ProjectQuadDemo` | 1 | `quad_cornell`——本项目原创的 Quad 有限平面示例：8 块墙面/地面/天花板边框 + 1 块齐平的矩形面光源 + 2 个球，不属于任何原作者材料 |

**SmallptGPU/SmallptGPU2 不是 Kevin 的声明**：它们由 David Bucciarelli 编写，是基于
smallpt 的社区 OpenCL 移植，Kevin 的 smallpt 主页在 Ports 栏链接它们。两个官方分发包
都含同样 6 个场景；本仓库这 6 个 `.scn` 与分发包逐字节一致（逐文件 SHA-256 已比对）。
因此默认排在第一位、叫「康奈尔盒」的 `cornell` 是 **SmallptGPU 改版**（相机 z=205.6、
灯半径 7、镜面颜色 .9、显式光采样），不是 `smallpt.cpp` 自带的原版 Cornell Box；
原版由新加的 `smallpt_cornell` 提供（相机 z=295.6、灯半径 600、.999 镜面，
`tracer smallpt`）。

`smallptGPU-Py`（旧文档写 smallpt-gpu-py）是本仓库作者 fjqz177 的 Python/OpenCL 移植版，
用于行为参照，既不是 Kevin 的原文也不属于 Ports 栏；作者页上的 tokaspt、BSGP、
JavaScript/Haskell/Swift 移植没有内置场景进入本软件。smallpaint 自 2026-12-20 有官方
GitHub 仓库后新增了第 17 个内置场景 `smallpaint`（见 §4.6），它不是 smallpt 的移植；
第 18 个 `quad_cornell` 是本项目为演示 Quad 与矩形面光源原创的示例（来源标注为
`ProjectQuadDemo`，与原作者材料分开）。

#### 4.5.4 overlap 的持久噪点：玻璃分支权重与萤火虫

`overlap` 的相机在半径 300 的镜面球内，半径 150 的玻璃球里又包着一颗半径 28 的发光球。
经典语义不做直接光采样，光只能靠随机路径反复穿过玻璃、经镜面球反弹后撞到灯。上游在
`depth ≤ 2` 时同时求反射、透射，按 `Re`/`Tr` 加权，没有 `P` 的除法权重；到 `depth > 2`
才用 `P_reflect = 0.25 + 0.5·Re` 选分支并除以所选概率。正是这条深层随机分支在近法线入射
（`Re ≈ 0.04`）时产生反射 `0.148`、透射 `1.315` 两个权重。一条路径在镜面球与玻璃球之间
来回反弹时会反复取到透射分支，使 throughput 乘上多个 `1.315`；超过 5 次命中后俄罗斯轮盘又用
`p = max(color) = 0.93`，存活时 `color / p ≈ 1`，不再用 `0.93` 的反照率衰减来压住权重。
结果是大片像素几乎全为 0、极少数样本值达到 10~50 的重尾：修复前 128×96×32768 spp 的
两个独立种子渲染，显示像素 RMSE 仍有 13.74/255，8.78% 的像素最大通道差大于 32。

本项目 `ClassicSmallpt` 因统一为单分支迭代，在所有深度都以 `clamp(Re, 0, 1)` 为反射概率，
反射/透射分支权重都为 1。它在深层与上游 `P` 估计器期望相同，但改用 `F` 作采样概率、方差
不同；在浅层则把上游的双分支加权和改成同样无偏的随机重要性采样，方差也与上游不同。
相对修复前本项目全深度沿用 `P` 的版本，期望仍相同（仍是无偏蒙特卡洛估计），但玻璃分支不再贡献 `P` 的除法权重方差；
同样的 32768 spp 测试降到 RMSE 1.70/255，最大通道差大于 32 的像素为 0。修复后多用 8 倍
样本时 RMSE 从 4.77 降到 1.70（约 2.8×，符合 `1/√N`）。显式 SmallptGPU 模式的 `radiance`
才在所有深度保留原版 `P` 公式，`overlap` 使用的只是 `radiance_classic`。

#### 4.5.5 `normalize` 的 1 ulp 与山湖云层暗带

`vista_declaration` 的云由互相重叠的漫反射球组成。拖动中键改变视角后，GPU 云层上会出现
一条只随视角移动的暗带，同一相机、同一种子的 CPU 参考没有；换种子后暗带仍在。根因不是
场景几何，而是**把归一化后的 f32 方向当成严格单位向量求交**：

- `normalize()` 后的 `d·d` 常是 `1 ± 1 ulp`；球面二次方程写成 `b² - (op·op - r²)` 等于
  偷偷令 `a = d·d = 1`。云在约 2160 单位外，其中 `op² ≈ 4.8e6`，`a` 的 1e-7 相对误差
  会把 ~919 的判别式改变约 0.1，再经 `t = b - √disc` 放大成 0.003~0.01 的交点径向误差。
- 交点因此可能落到球面内侧。漫反射弹射从该点沿外法线半球出发，同一颗球的 `t_far`
  变成 0.01 量级并大于 `EPSILON`，求交把它误当成一次新的表面命中；此时 `nl` 翻向球内，
  路径被反复困住，形成暗带。CPU/GPU 的 `normalize()` 舍入方向不同，所以 GPU 明显、CPU
  参考只有较轻的整体偏差；提高 `EPSILON` 只是掩盖症状。

CPU 与 WGSL 的 `intersect_sphere` / `intersect_sphere_precise` 因此都改用保留二次项系数的
完整公式：`a = d·d, b = op·d, c = op·op - r²`，`t = (b ± √(b² - a·c)) / a`。
显式模式的 `EPSILON = 0.01`、球体几何和路径追踪语义都不变；单位方向场景下与原公式数学等价。
`sphere_intersection_keeps_hit_points_on_the_surface_when_direction_is_not_exactly_unit`
钉住径向误差；`gpu_and_cpu_agree_for_classic_vista_cloud_without_self_hit_band` 在这台机器的
RTX 4060 / Vulkan 上，以截图相机跑 960×720×96 spp：云层 2675 像素的平均通道差
0.054/255、最大 1.33/255（修复前 768 spp 云层平均差 7.7/255，集中成暗带）。

#### 4.5.6 原版康奈尔盒：天花板接缝白线与亮灯边缘锯齿

`smallpt_cornell` 的 960×720×1024 spp GPU 探针同时复现了两处偏差；它们都不是场景数据
需要“美化”，而是经典模式没有完整复刻原版 `smallpt.cpp`：

- **墙缝白线**：房间是 6 颗互相重叠的巨型球，背墙与天花板在接缝附近只隔约 0.005。
  像素 `(500,159)` 的样本 27 在背墙上的命中点 `(54.28588, 81.563354, 0.008392334)`
  离天花板球面只约 0.0046；下一颗球是天花板（index 5），不是背墙自己。旧实现让
  经典模式沿用 `EPSILON = 0.01`，于是这次真实命中被当成自交丢掉，射线穿出房间后
  撞到半径 600、伸到室外的灯球（index 8）。CPU 逐样本追迹里该像素 5.63% 的高亮样本
  由 `[背墙 2 → 灯 8 → 天花板 5 → 灯 8 …]` 贡献，均值比上下相邻行亮约 1.6 倍。
  原版 `Sphere::intersect` 的 `eps` 是 **1e-4**，所以现在用 `CLASSIC_EPSILON = 1e-4`
  求交；同时因为本项目的命中点坐标仍存成 f32（巨型球坐标 1e5 处 1 ulp ≈ 0.0078），
  从命中点出发时只对**上一颗球**保留 0.01 自交保护，其余球（包括接缝另一侧的相邻墙）
  按 1e-4 正常命中。`intersect_scene_precise_guarded` / `intersect_scene_precise`
  （WGSL）逐句对应；若把全部球都改成 1e-4，巨型球的量化自交环会回来，并让 sky /
  vista 的 CPU/GPU 对拍从 0.1% 量级恶化到 30%。
- **亮灯边缘锯齿**：白椭圆是半径 600、发光 12 的球从天花板（y=81.6）下方露出的一小块，
  其轮廓是灯与天花板的交线。旧 `present` 先对整像素平均再按 1 截白，12 倍亮度使
  覆盖率只要超过 1/12 的像素就全白，边缘只剩不到 1 像素的灰度过渡。原版
  `smallpt.cpp` 用 **2×2 子像素 + tent 抖动**：每个像素分 4 个互相重叠的 tent 采样层，
  各自累积后**先 clamp 到 [0,1]，再四个子像素平均**。本版经典模式现在完全照此处理：
  `sample_index % 4` 固定选 `(sx,sy)`，先消耗两次 RNG 得到 `tent_jitter` 偏移
  `(sx+0.5+dx)/2−0.5`（y 同理），每像素 4 个 `vec4` 累积槽；`present` 对每个子像素均值
  clamp 到 [0,1]，再按路径数加权平均。路径数相同时这就是原版的四等分平均；
  渐进渲染未凑满 4 的倍数时按计数加权，避免前几步忽明忽暗。`read_display_linear()`
  与 CPU 的 `render_reference_display` / `render_reference_parallel_display` 共用这条曲线，
  `present` 在子像素平均之后才做 EV、色调映射与 Gamma。

修复后同一探针的接缝行回到与相邻行一致的亮度（18,285 spp 下不再有白线），灯的
上边缘从“直接 255”变成 210→255 的两级灰度过渡；960×720×18,285 spp 的成图与
`references/kevin-beason/result_25k.png` 的轮廓和抗锯齿一致。回归测试：
`classic_epsilon_keeps_the_ceiling_seam_closed_without_self_hits`、
`classic_subpixels_clamp_their_means_before_averaging`、
`classic_sampling_cycles_four_subpixel_slots_and_keeps_explicit_jitter_unchanged`、
`gpu_classic_display_clamps_subpixels_and_matches_cpu_display_reference`、
`gpu_rebuilds_accumulation_layout_when_tracing_mode_changes`。

### 4.6 smallpaint 绘画感语义（`tracer smallpaint`）

2026-12-20，Károly Zsolnai-Fehér 把 2010 年的教学渲染器
[smallpaint](https://github.com/twominutepapers/smallpaint) 放上了 GitHub。它的
`smallpaint_painterly.cpp` 因为一个「美丽的 bug」得到油画般的笔触；README 点名前两条，
但在原来的代码里，未归一化方向还会引发第三个重要后果。本版把这套行为完整地保留成
第三种 [`TracingMode::SmallpaintPainterly`]：`tracer smallpaint` 的 `.scn` 走原版原生
约定，普通 smallpt 场景从界面切入时走 §4.6.4 的通用兼容规则。它**不是**无偏的路径
追踪，也不改动默认两种 smallpt 语义。

#### 4.6.1 场景怎么迁进来

`scenes/smallpaint.scn` 是原版 `smallpaint_painterly.cpp` 的 10 个图元：3 颗小球
（镜面/玻璃/漫反射）、6 个白/红/绿平面、1 颗半径 `0.0001`、发光 120 的点光源。原版
把 x 轴当竖直方向、相机在原点看向 `-Z`；场景旋转成项目的 `+Y` 朝上
（`X=原 y, Y=原 -x, Z=原 z`），颜色、半径、坐标关系逐项保留。6 个平面没有对应的
场景格式，因此用中心在房间外、半径 10000 的巨型球近似；原图是 900×900 正方形，旧式
FOV 刻度 `fov 114.59156`（2 rad）在正方形下对应原版 `tan(π/4)=1` 的 90° 水平视场
（默认 960×720 时垂直仍是 90°，水平会宽出约 1/3；想对齐原作构图可改成 900×900），
`offset 0`。

smallpaint 原版的 `Plane::intersect` 与方向长度无关；但如果把墙做成球、又套用原版
「方向是单位向量」的球面求交，非单位方向会让巨型球的行为完全偏离原平面。因此
`smallpaint_intersect_scene` / WGSL 的 `smallpaint_intersect_scene` 在**原生约定**
（`Scene.smallpaint_native == true`）下对半径 ≥ 1000 的球改用切平面：
`n = -normalize(center)`、`n·p + (|center|-radius) = 0`，法线直接取 `n`；其余球仍走
原版球面求交。阈值规则只属于原生 smallpaint（其它模式及兼容模式都按球面求交），是
「球体格式承载原版平面场景」的桥。

#### 4.6.2 刻意保留的采样错误

1. **两个 Halton 维度变成同一条对角线。** 原版 `hal.number(0,2); hal2.number(0,2);`
   对两个维度都从 base 2、下标 0 开始，而且每次漫反射同步 `next()`。于是
   `u1 == u2`，`hemisphere(u1,u2)` 的二维低差异序列退化成一条曲线。CPU 的
   `radical_inverse_base2`（[`src/sampling.rs`](../src/sampling.rs)）与 WGSL 同名函数
   都用 `reverseBits(index) / 2³²` 生成同一个值。
2. **半球样本没有转进法线坐标系，也不归一化。** 原版 `hemisphere` 返回局部 +Z 半球里
   的单位向量，随后直接 `ray.d = N + hemisphere(...)`。这一方向既不围绕 N 旋转，也
   不再单位化；`cost = ray.d·N` 被原样当权重。
3. **非单位方向让原版求交「假命中」。** 原版 `Sphere::intersect` 的
   `b = 2(op·d), disc = b²-4c, t=(-b±√disc)/2` 偷偷假设了 `a=d·d=1`。正常的相机射线
   在构造时归一化过，所以平时没事；但 bug #2 绕过了构造函数。`|d|>1` 时判别式会被
   `b²` 放大，本来不穿过球的射线也会得到正根——半径 0.0001 的点光源因此被「命中」很多次，
   形成大片亮斑。原版 `Sphere::normal` 的 `(p−c)/r` 也不再是单位法线，后续反射/折射
   同样被扭曲。本版 CPU 的 `smallpaint_intersect_sphere` 与 WGSL 版逐句保留这些公式
   （包括 `t > 1e-4`）。
4. **路径规则也照抄。** 不做直接光采样；任何命中都先加 `emission × 2`（没有吞吐量门控，
   递归的每一层都加）；漫反射权重是 `cost × color × 0.1`（魔法系数 0.1）；镜面
   不乘物体颜色；玻璃永远只折射（IOR 1.9，没有菲涅耳选择，无透射解直接结束）；
   硬上限 20 次表面命中，没有俄罗斯轮盘赌。原版递归改成带 `weight` 的迭代循环，权重
   语义等价。

#### 4.6.3 可复现的改动与显示

原版 `#pragma omp parallel for ... firstprivate(hal, hal2)` 的 Halton 状态会跨像素/
样本一直累积，结果随线程调度漂移；本版在每样本开头只抽一次 `rng.next_u32()` 作为
Halton 起始下标（相机抖动已经先消耗两次），每次漫反射 `wrapping_add(1)`。这样保留了
「同一 base-2 序列、两个坐标永远相等、逐层推进」的核心，又让 CPU 与 GPU 的 RNG 顺序
一致、同种子可复现。原版用 double、本版用 f32，所以不承诺逐像素复刻原图。64×48×4 spp
的 CPU/GPU 对拍 `gpu_and_cpu_agree_for_smallpaint_painterly_statistically` 实测
relative L1 ≈ 7.48e-5、相关 0.999998；其它回归见 `smallpaint_*` 单元测试。
因此这是**可复现的近似改编**而不是逐像素复制：原版每线程跨样本持久推进的 Halton 相位
被换成了每样本 PCG 起点，笔触的具体形态会不同；保留的是「相关维度 + 该 bug 族」的机制。
相机抖动仍是项目统一的像素中心 ±0.5 px（原版是 `RND/700` 的 NDC 偏移），
远平面初值用 `1e20`（原版 `1e9`）；这些是保持本项目随机数契约的轻微改编。

原版对浮点通道做 0–255 的截断后直接 `(int)` 写进 PPM，没有色调映射。本版的累积仍走
同一条 `vec4(xyz 总和, w 计数)` 单槽路径（只有经典模式用 4 个子像素槽），但
**原生** smallpaint 在返回前除以 `SMALLPAINT_DISPLAY_DIVISOR = 255`，把原作的 0–255
换成 0–1：右侧点「原作显示（Gamma 1.0）」会设为 Clamp / EV 0 / Gamma 1.0，此时显示
几乎就是原作的直接截断观感（只差 8 位量化的舍入方式）；留着默认 Gamma 2.2 也能看，
只是更亮更粉。兼容模式的输出与自动倍率见 §4.6.4。渲染器只改当前
`scene.tracing_mode`（以及兼容倍率），因此仍由 `history.track` → `sync_after_ui` 统一
清累积/重建布局，撤销也可恢复。

同一轮还修正了 CPU `render_reference_display` 的一个既有显示口径问题：之前它对
**所有**模式都先 `clamp` 每个槽的均值。非经典模式只有一个槽，这会把 >1 的均值提前
压到 1，导致 CPU `C` 快照的 Reinhard / ACES 与 GPU `present`（先 tone map、最后
clamp）不一致。现在只有经典 smallpt 走「子像素先 clamp 再按计数平均」，显式与
smallpaint 直接返回 raw mean；新增 `display_reference_does_not_preclamp_non_classic_modes`
和 `gpu_smallpaint_display_matches_cpu_for_clamp_and_reinhard` 回归测试
（Clamp / Reinhard 的平均差约 0.03/255、最大 1/255）。

**许可边界。** smallpaint 衍生部分遵循上游的 MITNC-1.0（MIT + NO CLAUDE）而非本项目
的纯 MIT，详见 [`LICENSES/README.md`](../LICENSES/README.md)。由于原版把「bug」本身当作
教学材料，这里的 fidelity 目标就是保留错误；报告「画面不符合真实光照」不是缺陷。

#### 4.6.4 通用绘画感：让普通 smallpt 场景也能用

原版 smallpaint 的亮度和观感依赖它的 0–255 量纲：材质颜色 6–12、发光 120、漫反射
权重带 0.1。普通 smallpt 场景是 0–1 反照率、发光按显式光采样标定、相机常在巨型房间
球内部。把原生内核直接套上去会同时出四种问题：漫反射每层暗 10 倍；房间内侧的球面
法线朝外导致 `N+local` 指离房间；把巨型球当切平面会改坏真实曲面房间/天空；最后再
÷255 又让本来就是 0–1 的量纲再暗 255 倍。所以从界面把普通场景切到 smallpaint 时，
`Scene.smallpaint_native == false` 会进入**通用绘画感兼容**：

- **几何**：半径 ≥ 1000 的巨型球改用真正的球面求交（CPU / WGSL 的
  `intersect_sphere_precise`，带 `a=d·d`），不再用切平面；半径 < 1000 的小球保留原版
  `a=1` 假命中公式；遍历仍是 `smallpaint_intersect_scene`。
- **法线**：把 `(hit-center)/radius` 归一化（兼容模式必须归一化，否则假命中的非单位
  法线会让 `cost×color` 权重涨到数百万；island 实测）；漫反射分支再把单位法线翻向
  入射光（`normal·ray.d >= 0` 则取负），镜面/折射继续使用原几何法线的符号判断进出介质。
- **权重与发光**：漫反射倍率从 0.1 改为 1.0，其余（`emission×2`、镜面不染色、IOR 1.9
  的无菲涅耳玻璃、硬深度 20、不采样光源）沿用 smallpaint 内核。
- **亮度标定**：输出不再 ÷255，而乘 `Scene.smallpaint_compat_scale`。该值由
  `SmallptApp::fit_smallpaint_compat_scale` 在切模式 / 点「适配亮度」时用低分辨率 CPU
  预采样估计：普通场景 48×36×2 spp，重球场景 24×18×1；算 raw 均值 `m` 后取
  `scale = clamp(0.45^gamma / m, 1e-4, 1e4)`（按 Clamp 假设，目标为当前 Gamma 下平均
  显示亮度约 0.45，和原版 smallpaint 截图的整体亮度对齐）。它作为普通 `Scene` 字段
  进入撤销历史，GPU 通过 `GpuGlobals.smallpaint_compat_scale` 读取。只有切模式与
  「适配亮度」会重算；改 Gamma/颜色/种子后可以再点一次。

兼容 CPU/GPU 64×48×4 spp 的 `gpu_and_cpu_agree_for_smallpaint_compat_on_cornell` 实测
relative L1 ≈ 2.2e-2、相关 0.985（均值 1.37118 对 1.37257）——阈值比原生 smallpaint 松，
因为非单位方向与假命中把 f32 舍入差放大成少量路径分叉。CPU 的
`smallpaint_compat_all_other_builtin_scenes_are_lit_after_scale_fit` 验证每个其它内置
场景在自动倍率后都有限且均值对齐到目标。**这是实验性兼容**：玻璃/镜面配置（例如
wada 镜厅）与 smallpaint 的折射规则并不匹配，观感和稳定性会因场景而异。

#### 4.6.5 原生 smallpaint 场景只允许 smallpaint 语义

`smallpaint_native == true` 的场景（内置 `smallpaint` 与任何 `tracer smallpaint` 的
`.scn`）只适配 [`TracingMode::SmallpaintPainterly`]，不能把三种追踪器当成对任意场景都
可互换的选项。以 `scenes/smallpaint.scn` 为例，材质颜色是 4–12、发光 120、点光源半径
0.0001；把它切到 [`TracingMode::ClassicSmallpt`] 后：

- 经典模式用 `p = max(color)` 做俄罗斯轮盘。这些颜色让 `p > 1` 恒成立，轮盘不会终止，
  几乎每条路径都走到 `CLASSIC_MAX_DEPTH = 1024` 保险丝；原本约十次表面命中的小场景
  因此慢了约两个数量级。
- 经典模式不做直接光采样，而随机弹射几乎不可能命中半径 0.0001 的点光源，画面均值
  接近或等于 0；切到显式光采样虽会在 7 次命中内结束，但同样因点光源面积与 0–255
  量纲不匹配而几乎全黑。

实测（RTX 4060 Laptop / Vulkan，960×720，每像素 1 样本，同种子）：原版 smallpt 约
496 ms、显示均值 0/255；smallpaint 约 2 ms、均值 118/255。因此把原生 smallpaint
场景切到另外两种模式不是可用的教学对比。

`Scene::supports_tracing_mode(mode)` 是这条规则的唯一判定：原生 smallpaint 场景只返回
`SmallpaintPainterly` 可用，普通场景三者均可用。右侧按钮按它禁用；即使有代码绕过界面
调用 `SmallptApp::set_tracing_mode`，也会被同一判定拦截并给出 Toast 与日志，不会改
追踪模式或清空累积。想体验显式光采样/原版 smallpt，请先载入普通 smallpt 场景
（它们仍可随时切到 smallpaint 通用绘画感）。回归测试
`native_smallpaint_scene_only_supports_smallpaint_tracer` 钉住判定，真实窗口 QA 在
smallpaint 原生场景点击被禁用的「原版 smallpt」并断言追踪器与 Gamma 均未变化。

### 4.7 有限面积平面（Quad）与矩形面光源

`Scene.quads: Vec<Quad>` 与球体并存。一个 Quad 用 `origin` 和两条边向量
`edge_u`、`edge_v` 定义：`P(s,t) = origin + s·edge_u + t·edge_v`，`s,t ∈ [0,1]`。
法线 `N = edge_u × edge_v`（长度就是面积），渲染时总是翻向入射光，所以是**双面**
图元；可以拼出房间、方块或矩形面光源。`.scn` 在 `size n` 后允许一行可选的
`quads m`（缺省 0），随后写 `n` 行 `sphere` 与 `m` 行
`quad ox oy oz ux uy uz vx vy vz er eg eb cr cg cb material`。解析器用 f64 检查两条边
不共线，并拒绝给 Quad 指定折射材质 2（无限薄平面没有明确的内外）；Manhattan 场景
的反射/折射球完全不受影响。

**统一图元下标。** 球体是 `0..sphere_count`，Quad 是
`sphere_count..sphere_count + quad_count`；`Hit.index`、`Scene::emissive_indices()` 与
GPU 的 `light_indices` 都使用这一套编号。显式与经典语义按统一 id 从大到小检查
（先倒序 Quad、再倒序球体），严格 `<` 才替换，因此同距离时统一 id 大者胜出；旧场景
没有 Quad 时遍历顺序与原来逐位一致。smallpaint 语义保持「球体正序、Quad 正序」，同距离
取小 id。经典模式的 `previous_hit` 同样用统一下标：射线刚离开的图元用 0.01 自交保护，
其余用 `1e-4`。

**求交。** 射线先与无限平面求交，再把命中点相对 `origin` 投影到两条边向量上，解
Gram 方程得到 `(s,t)` 并检查 `[0,1]` 边界；`s,t` 恰好落在边上也算命中。CPU 的
`intersect_quad_with_epsilon` 与 WGSL 的 `intersect_quad` 逐句对应（同样的除法与边界
判断，显式模式 `EPSILON=0.01`、经典 `CLASSIC_EPSILON`、smallpaint `1e-4`）。Quad 没有
原版 smallpaint 的「单位方向假设」球面公式，三种语义都用标准求交与单位法线；smallpaint
的绘画感 bug 仍作用在漫反射采样与权重上。

**直接光采样。** 发光 Quad 与发光球共用 §4.2 的 `sample_lights`：按 `emissive_indices()`
的顺序（球先、Quad 后）遍历，每盏灯各消耗两次随机数；Quad 用两次 `next_f32` 取 `(s,t)`，
面积 PDF 为 `1/area`，估计量是 `Le · area · wi · |wo| / distance²`。显式语义下命中发光
Quad 仍遵循 `last_bounce_was_specular` 门控；经典语义照旧不门控、不乘余弦；smallpaint
照旧累计 `emission × 2`。

## 5. GPU 后端（wgpu 30 + WGSL）

`src/render/gpu.rs` 里的 `GpuRenderer` 拥有全部 GPU 资源和同步逻辑。

### 5.1 绑定组（group 0）与缓冲

| binding | WGSL 名字 | 资源 | 大小 / 格式 | usage |
|---:|---|---|---|---|
| 0 | `globals: Globals` | uniform buffer | 64 B | `UNIFORM \| COPY_DST` |
| 1 | `camera: GpuCamera` | uniform buffer | 64 B | `UNIFORM \| COPY_DST` |
| 2 | `spheres: array<GpuSphere>` | storage buffer（只读） | 48 B × N（至少分配 1 个占位） | `STORAGE \| COPY_DST` |
| 3 | `accumulation: array<vec4<f32>>` | storage buffer（读写） | 显式与 smallpaint 16 B × W×H；经典 64 B × W×H（2×2 四槽） | `STORAGE \| COPY_SRC \| COPY_DST` |
| 4 | `display_texture` | storage texture | `rgba8unorm`，W×H，`write` | `STORAGE_BINDING \| TEXTURE_BINDING \| COPY_SRC` |
| 5 | `light_indices: array<u32>` | storage buffer（只读） | 4 B × L（发光图元的统一下标，升序；至少 1 个占位） | `STORAGE \| COPY_DST` |
| 6 | `df_zero_source: array<u32>` | storage buffer（只读） | 1 个 u32，创建后写 0 | `STORAGE \| COPY_DST` |
| 7 | `quads: array<GpuQuad>` | storage buffer（只读） | 80 B × Q（至少分配 1 个占位） | `STORAGE \| COPY_DST` |

工作组分片固定为 `@workgroup_size(8, 8, 1)`，主机派发
`(ceil(W/8), ceil(H/8), 1)`；边界线程直接 `return`。两条 compute pipeline
（`accumulate`、`present`）共用同一份 `BindGroupLayout` 与同一个 `BindGroup`。
`light_indices` 由 `Scene::emissive_indices()` 在上传场景时算好：直接光采样只遍历这些
下标，不必每条漫反射弹射都扫一遍全部几何找灯（complex.scn 是 783 个球、1 盏灯）。
下标升序与 CPU「遍历全部球、跳过不发光的」消耗随机数的顺序一致，所以对拍不受影响。
`upload_scene` 发现 `tracing_mode` 变化时会重建 `accumulation_buffer`（单槽 ↔ 四槽）；
分辨率变化时 `resize` 也按当前模式分配，切场景不会把旧布局的计数当成新布局来读。

### 5.2 结构体布局（测试用 `offset_of!` 与编译期断言钉死）

**`GpuSphere` = 48 B**（WGSL `vec3<f32>` 的 16 字节对齐空位刚好由后面的标量填满）

| 偏移 | Rust 字段 | WGSL 字段 |
|---:|---|---|
| 0 | `center: Vec3` | `center: vec3<f32>` |
| 12 | `radius: f32` | `radius: f32` |
| 16 | `emission: Vec3` | `emission: vec3<f32>` |
| 28 | `material: u32` | `material: u32`（0/1/2） |
| 32 | `color: Vec3` | `color: vec3<f32>` |
| 44 | `_pad: f32` | `_pad: f32` |

**`GpuCamera` = 64 B**：`origin`、`forward`、`right`、`up` 各一个 `vec4<f32>`（偏移 0/16/32/48）。
`origin.w` 是 `ray_start_offset`（默认 0.1，extraScenes 多为 140）；其余 `w` 不用。`right` / `up`
已按 3 节的平面公式缩放好，向量本身不是单位长度。

**`GpuQuad` = 80 B**（五个 `vec3<f32>`，每个后面的标量填满对齐空位）：

| 偏移 | Rust 字段 | WGSL 字段 |
|---:|---|---|
| 0 | `origin: Vec3` | `origin: vec3<f32>` |
| 12 | `_pad0: f32` | `_pad0: f32` |
| 16 | `edge_u: Vec3` | `edge_u: vec3<f32>` |
| 28 | `material: u32` | `material: u32`（0/1） |
| 32 | `edge_v: Vec3` | `edge_v: vec3<f32>` |
| 44 | `_pad1: f32` | `_pad1: f32` |
| 48 | `emission: Vec3` | `emission: vec3<f32>` |
| 60 | `_pad2: f32` | `_pad2: f32` |
| 64 | `color: Vec3` | `color: vec3<f32>` |
| 76 | `_pad3: f32` | `_pad3: f32` |

**`GpuGlobals` = 64 B**：

| 偏移 | 字段 | 含义 |
|---:|---|---|
| 0 | `width: u32` | 渲染宽度 |
| 4 | `height: u32` | 渲染高度 |
| 8 | `sphere_count: u32` | 逻辑球体数（≤ 缓冲容量） |
| 12 | `sample_index: u32` | 本批第一个样本编号（从 0 起） |
| 16 | `seed: u32` | 用户随机种子 |
| 20 | `samples_to_add: u32` | 本批每像素新增样本数（`present` 时为 0） |
| 24 | `tone_map: u32` | 0 Clamp / 1 Reinhard / 2 ACES |
| 28 | `exposure_ev: f32` | 曝光（EV） |
| 32 | `gamma: f32` | Gamma（≥ 0.05） |
| 36 | `tracing_mode: u32` | 0 SmallptGPU 显式光采样 / 1 原版 smallpt 语义 / 2 smallpaint 绘画感 |
| 40 | `light_count: u32` | `light_indices` 里的条目数（发光图元个数） |
| 44 | `smallpaint_native: u32` | 1 = 原生 smallpaint（切平面墙、0.1 倍率、÷255）；0 = 通用绘画感兼容 |
| 48 | `smallpaint_compat_scale: f32` | 兼容模式的亮度倍率（见 §4.6.4；原生模式忽略） |
| 52 | `quad_count: u32` | 逻辑 Quad 数（≤ 缓冲容量） |
| 56 | `_pad4: u32` | 对齐留白，恒写 0 |
| 60 | `_pad5: u32` | 对齐留白，恒写 0；结构总共 64 B（WGSL vec4 对齐） |

对应的 Rust/WGSL 结构在 `src/render/gpu.rs` 与 `src/render/shader.wgsl` 顶部，两侧字段顺序
必须一致；`gpu_struct_layouts_match_the_wgsl_contract` 测试逐字段检查偏移。

### 5.3 两个入口

```text
@compute @workgroup_size(8,8,1) accumulate(gid):
    if gid 越界: return
    idx = gid.y * width + gid.x
    if globals.tracing_mode == 1:              // 经典：每像素 4 个 vec4 槽
        for k in 0..globals.samples_to_add:
            s = globals.sample_index + k
            rng = Rng(seed_for_pixel(globals.seed, idx, s))
            ray = classic_camera_ray(gid.x, gid.y, s, &rng)  // 2×2 子像素 + tent 抖动
            color = radiance_classic(ray.origin, ray.direction, &rng)
            slot = idx * 4 + (s & 3)
            accumulation[slot] += vec4(color, 1.0)          // xyz 总和, w 计数
    else:                                      // 显式 / smallpaint：单槽
        acc = accumulation[idx]
        for k in 0..globals.samples_to_add:
            s = globals.sample_index + k
            rng = Rng(seed_for_pixel(globals.seed, idx, s))
            jx = rng_next_signed(&rng); jy = rng_next_signed(&rng)
            ray = camera_ray(gid.x, gid.y, jx, jy)
            color = globals.tracing_mode == 2
                    ? radiance_smallpaint(ray.origin, ray.direction, &rng)
                    : radiance(ray.origin, ray.direction, &rng)
            acc = vec4(acc.xyz + color, acc.w + 1.0)
        accumulation[idx] = acc

@compute @workgroup_size(8,8,1) present(gid):
    if gid 越界: return
    if globals.tracing_mode == 1:
        weighted = 0; weight = 0
        for slot in idx*4 .. idx*4+4:
            mean = accumulation[slot].xyz / accumulation[slot].w
            weighted += clamp(mean, 0, 1) * accumulation[slot].w
            weight += accumulation[slot].w
        color = weighted / max(weight, 1.0)    // 先逐子像素 clamp，再平均
    else:
        color = accumulation[idx].xyz / max(accumulation[idx].w, 1.0)
    per channel: exposed = max(value, 0) * exp2(exposure_ev)
                 tone map → clamp(0,1) → pow(·, 1/gamma)
    textureStore(display_texture, (x,y), vec4(encoded, 1.0))
```

显示纹理是**非 sRGB 的 `Rgba8Unorm`**：着色器写进去的已经是显示编码后的颜色（等价于原版
`toInt = pow(clamp(x), 1/2.2) * 255 + 0.5`）。egui 的 `register_native_texture` 也要求
`Rgba8Unorm`。这样的分工让「切换色调映射」只需要重跑 `present`，累积缓冲完全不动。

### 5.4 一帧的调度（自适应帧预算）

```text
UI 交互 / 快捷键 → apply_action() → sync_after_ui() → render_step() → 请求重绘
```

`sync_after_ui` 中决定重置的条件：`pending_scene_upload || 尺寸变化 || 种子变化`。
重置会调用 `gpu.set_scene(scene, width, height)`（必要时自动重建尺寸相关资源并换贴图），
清空累积与 `render_time`，`next_batch = 1`；随后若 `running` 为真则继续；
若之前已完成目标 → 自动重启；若之前是暂停 → 只补 1 个样本的预览。
仅色调映射/曝光/Gamma 变化时调用 `gpu.set_tone_mapping(...)`，不重置样本。

`render_step` 每个界面帧提交**一批**样本（一次 `render_samples(k)`，内部依次跑
`accumulate` 和 `present`，然后 `queue.submit` + `device.poll(wait)` 等待完成）：

```text
budget      = clamp(frame_budget_ms, 2, 60)      // 默认 12 ms
measured    = max(last_batch_ms, 0.05)
scale       = clamp(budget / measured, 0.5, 4.0)
next_batch  = round(next_batch * scale).clamp(1, 512)
```

若设置了 `target_samples > 0`，本批样本数会被剩余量截断，达到目标后自动 `running = false`。
暂停时如 `pending_single_step` 为真，只调用一次 `render_samples(1)` 并保持暂停。
`render_time` 只累计 `render_samples` 的墙钟耗时（含提交与等待），所以界面显示的
“平均吞吐 = samples_per_pixel × pixels ÷ render_time”是 GPU 实际计算吞吐。

### 5.5 显示纹理与读回

- 首次创建与每次分辨率变化：新建累积缓冲、显示纹理及 `TextureView`，重建 `BindGroup`，
  用 `render_state.renderer.write().register_native_texture(device, view, FilterMode::Linear)` 注册为
  egui `TextureId`。旧的 `TextureId` 不立即释放——当前帧的绘制命令可能还引用它——而是放入
  `deferred_texture_frees`，到下一帧开头再 `free_texture`。同理，`registered_size` 与
  `gpu.size()` 比较决定是否重新注册。
- `read_accumulation()` 把所有子像素槽合并后返回逐像素 `Vec<[f32;4]>`（xyz 总和、
  w 仍等于总 `sample_count()`），是**未做 2×2 子像素 clamp** 的原始总和，用于对拍与
  教学观察。`read_display_linear()` 返回和 `present` 同一口径的逐像素线性显示值：
  显式与 smallpaint 的单槽模式直接平均、保留未截断值；经典模式先逐子像素均值 clamp 到 [0,1]
  再按计数加权平均。两条路径都尚未应用 EV、最终色调映射与 Gamma。16 位 PNG 使用这组值再走
  与屏幕一致的显示编码；HDR 直接保存这组线性显示值，未应用 EV、最终色调映射与 Gamma。
  因此它们不是未截断的 scene-linear 辐射亮度；若需要 scene-linear 数据，应另从累积缓冲读回
  原始总和与计数（`read_accumulation`），或新增专用读回接口。
- `read_display_rgba8()` 从显示纹理拷贝到缓冲。`copy_texture_to_buffer` 要求
  `bytes_per_row` 是 256 的倍数，所以先按 256 对齐读回带填充的行，再剥掉行尾填充得到紧致的
  RGBA8 字节，交给 `export::save_rgba_png` 写 PNG。17×13 的测试专门覆盖了行填充。

### 5.6 为什么没有「种子缓冲」也没有「每像素颜色缓冲」？

原版需要 `colors[workAmount]`（平均颜色）和 `seeds[workAmount*2]`，每帧更新后还要从设备
拷回像素数组再显示。现在：累积缓冲留在显存里（`present` 直接写显示纹理），种子的“状态”
只是 `(seed, pixel_index, sample_index)` 三个数的纯函数。于是重置只需清空累积，
调度可以只提交 `sample_index`，CPU/GPU 的随机数顺序也更容易对齐。

## 6. 应用状态、界面与图像导出

### 6.1 `SmallptApp` 的状态分区

| 分组 | 字段（举例） | 说明 |
|---|---|---|
| 场景与历史 | `scene`, `pristine`, `scene_source`, `history`, `selected_sphere` | `pristine` 是加载时快照，用于「已修改」、还原场景/视角；`history` 自动跟踪编辑 |
| 渲染设置 | `settings: RenderSettings`（宽高、种子、色调映射、EV、Gamma、帧预算） | 数值编辑直接改这些字段 |
| 运行状态 | `running`, `target_samples`, `pending_single_step`, `pending_scene_upload`, `next_batch`, `render_time` … | `render_step` 与 `sync_after_ui` 读写 |
| GPU | `gpu: GpuRenderer`, `render_state`（eframe 的 wgpu 状态）, `texture_id` | 尺寸变化时重注册贴图 |
| 界面局部 | `help_open`, `about_open`, `log_open`, `log_level`, `log_search`, `log_auto_scroll`, `focus_mode`, `toast`, `error`, `cpu_preview` | 纯 UI 状态（日志窗口的筛选与滚动偏好也在这里） |

### 6.2 一帧的时序

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户 / egui 事件
    participant A as SmallptApp
    participant H as EditHistory
    participant G as GpuRenderer
    participant S as egui 绘制

    U->>A: 按键 / 指针 / 控件编辑（直接改 scene、settings）
    A->>A: handle_shortcuts(ctx)（相机按住键、选球、撤销等）
    A->>S: 画 top_bar / left_panel / right_panel / viewport，收集 Action
    A->>A: apply_action()（打开文件、保存 PNG、切换场景…）
    A->>H: track(scene)
    H-->>A: 变了？→ pending_scene_upload = true
    A->>G: set_scene(...) / set_tone_mapping(...)（只在需要时）
    A->>A: sync 后：可能重注册贴图并延迟释放旧 TextureId
    A->>G: render_step()：按自适应批大小 render_samples(k)
    G-->>S: accumulate → present 更新显示纹理
    A->>A: 弹窗 / 帮助 / Toast
    A-->>U: request_repaint()（渲染中持续出帧）
```

> 实现顺序上，`dialogs::show` 在 `sync_after_ui` 之后、`render_step` 之前调用；
> 上图把 `render_step` 放在 GPU 同步之后就是为了表达「本帧 UI 结束时推进采样」。
> 若渲染完成/暂停且没有输入，不会请求重绘，因此暂停时几乎不占 CPU。

### 6.3 Action 与同步

需要复合行为的操作都被枚举成 `Action`（如 `LoadBuiltin`、`RequestOpenScene`、`RequestSavePng`、
`Undo/Redo`、`ResetSamples`、`ToggleRunning`、`StepSample`、`FocusSelected`、`RerollSeed`、
`OpenCpuPreview`、`ToggleFocusMode`、`OpenHelp/OpenAbout/OpenLog`、`Quit`）。
**简单数值编辑不经过 Action**——egui 控件直接改 `scene` / `settings`，而 `sync_after_ui`
用 `Scene ==` 自动发现变化，统一做「记历史 → 上传 GPU → 清累积」。
这避免了「某控件忘了调用 notify」这类经典 bug。
右侧「路径追踪器」的三个选项调用 `SmallptApp::set_tracing_mode`（不新增 Action）：
设置 `scene.tracing_mode`；若从普通场景进入 smallpaint 兼容模式，还会用 CPU 低分辨率
预采样把亮度倍率写回 `scene.smallpaint_compat_scale`（§4.6.4），因此同一次 `history.track`
会把它和模式切换一起记入撤销。`gpu.upload_scene` 发现 `tracing_mode` 从经典 4 槽变到
1 槽时会重建累积缓冲，从显式/绘画感切到经典时反之；倍率/原生标志通过 `Globals` 上传。
「载入 smallpaint 原作场景」走 `LoadBuiltin`；原生的「原作显示（Gamma 1.0）」只改
`settings.tone_map / exposure_ev / gamma`，不丢样本；兼容模式的「适配亮度」只重算倍率。

### 6.4 撤销 / 重做

`history.rs` 保存整份 `Scene` 快照（球多也只有几十 KB）。每帧 `track(scene, now)`：
若与上次快照不同：距上次变化 > 450 ms 就压入撤销栈（上限 64 步）；否则并入当前连续编辑；
新的编辑清空重做栈。`undo/redo` 用 `mem::replace` 交换当前场景并把另一份压入相反栈。
`sync_after_ui` 会把撤销后的场景当作普通改动同步给 GPU。

相机拖拽与按住键移动由明确的开始/结束驱动，连续滚轮则按最近一次滚轮输入的墙钟时间判断
0.35 s 空闲窗口：超时后的下一次同步会把旧组收尾，新的滚轮输入也会直接开启新组；
它们都通过 `NavigationController` 的分组 ID 调用 `track_grouped`，而不是靠 450 ms 编辑合并窗口
猜边界：组内只把快照更新到当前场景供 GPU 同步，不立即动撤销/重做栈；
`end_group` 在整段手势结束时压入组前快照，`cancel_group` 则丢弃整组
（右键取消不会留下撤销步骤，也不会清掉已有重做分支）。手势结束后的普通编辑与组
不会因为间隔短而被误合并；`undo/redo` 遇到未结束的分组会先收尾再交换快照。

### 6.5 鼠标导航与键盘快捷键

`ui/viewport.rs` 只收集鼠标意图与画 HUD/支点；所有导航规则集中在 `src/navigation.rs`
的 `NavigationController`。它不属于 `Scene`，也不进撤销快照或 `.scn`。

**自由相机 + 显式环绕：**

- **中键拖动 = 环顾**：只改偏航/俯仰，位置不动；水平、竖直拖动都按屏幕方向取反
  （向右拖视线右转、向上拖视线抬高）。方向键提供同样的键盘替代。
- **Shift+中键 = 平移**：位置沿屏幕平面移动；按下瞬间取一次中心命中深度 `d`，
  `world_per_point = plane_scale * d / 显示图像高度`，整次手势固定不变。中心打空时用
  导航参考尺度 `S` 兜底，不再使用旧 `|target - origin|`。
- **Ctrl+中键 / 滚轮 / 触控板捏合 = 推拉**：沿视线朝世界空间锚点 `dolly_toward`，
  只改位置，不改朝向或字节里的 FOV；倍率仍夹在 `0.1..=10`。连续滚轮共用
  `dolly_anchor`，锚点只在相机未被其它动作改变时复用；缩出外壳再反向滚仍能沿原路
  穿回室内。`Shift+滚轮` 是屏幕平面内的上下平移。
- **Alt+中键按在可见表面 = 显式环绕**：按下时从光标发 CPU 射线，命中的最近表面点
  作为 `orbit_pivot`；位置与朝向绕该点做刚性旋转，俯仰仍限制在 ±89°，画面显示支点
  标记。空处按下不会开始，提示用户按在物体表面；没有持久 `target` 可绕。
- **WASD / QE**：`W/S` 沿含俯仰的视线飞行，`A/D` 沿水平右轴侧移，`Q/E` 沿世界 Y；
  `Shift` 3 倍速。基础速度 `0.12 * S * 移动速度倍率`，逐帧移动拆成不超过 1/120 s 的
  等长子步，因此相同真实时间在 30/60/144 FPS 下位移一致。`S` 在场景载入时取中心
  真实命中深度，打空则取有限几何包围盒对角线 1/4（至少 1），取景中不随命中变化。

**手势与撤销分组：** 拖动类型在按下时锁定（`Alt > Shift > Ctrl > 无`），之后即便按住/松开
其它修饰键也不会切换到另一动作；平移到深度、推拉锚点、环绕支点在整次手势中固定。
中键拖动中按右键会恢复按下前的整台相机并取消该组撤销；长拖动、连续滚轮和按住键移动各自通过
`NavigationController::history_group()` 合并为一步撤销。滚轮组记录最近一次输入的 `Instant`：
`handle_shortcuts` 把当前墙钟传给 `navigation.tick`，`sync_after_ui` 负责提交收尾；暂停且界面
没有重绘时虽然不会后台出帧，但下一次帧或新滚轮输入会按墙钟发现空闲已超过 0.35 s，绝不会把
两段间隔过长的滚动错误合并。
`EditHistory::track_grouped` 在组内只确认当前快照、不立刻写撤销/重做栈；`end_group`
才压入一步，`cancel_group` 丢弃整组。没有显式分组的滑条编辑继续用 450 ms 合并窗口。

**相机面板与表达：** 右侧「相机」显示位置、偏航/俯仰、实际垂直 FOV、只读水平 FOV、
鼠标灵敏度和移动速度倍率；不再显示可编辑的“注视点”。FOV 读写经 `Camera` 的
`vertical_fov_degrees / set_vertical_fov_degrees` 换算，内部 `plane_scale` 保持原版公式。
导航偏好只影响操作，不进入 `Scene`、不触发重采样。

左侧拾取、右键菜单（`FocusSelected` 等走 `Action`）、`Home`/`F`、弹窗与文件快捷键保持
原职责；`F` 用 `Camera::look_at` 一次性朝向球心，并把位置放到球心沿当前观察方向、距球心 `clamp(3.2R, 3.0, 800.0)` 处，不会留下目标点。
若 `ctx.egui_wants_keyboard_input()`（正在文字输入）、有弹窗或按住 `Ctrl/Alt`，键盘导航
让路并释放按住键组。`handle_shortcuts` 每帧先 `tick` 并在焦点离开时释放按键，避免卡键。
焦点切换快捷键特意选了 `Ctrl+B` 而不是 `Tab`——`Tab` 会被 egui 用于控件焦点导航，
会把「场景」菜单按钮变成键盘焦点，随后 Space 会误开菜单（这是 QA 截图发现的真实问题）。

### 6.6 主题、字体与小部件

- 色板、`Visuals`、字号、间距集中在 `ui/theme.rs`；各面板主要引用语义常量（`ACCENT`、`TEXT_MUTED` 等）。
  主字号使用 `theme::font` 的六档（CAPTION 11 / SMALL 12 / BODY 13 / EMPHASIS 14 / TITLE 18 /
  DISPLAY 22），但并非所有控件只使用这六档：等宽 `TextStyle::Monospace` 为 12.5，chip 为 12.0，
  keycap 与日志行使用等宽 11.5 等专用例外。`install()` 中 `Heading` 映射到 DISPLAY，`Body` 与
  `Button` 映射到 EMPHASIS，`Small` 映射到 CAPTION，`Monospace` 映射到 12.5；而显式正文与小字
  常用 BODY(13) 与 SMALL(12)，因此默认 `TextStyle` 与显式标注并非逐档对齐。角色上
  `section_title` 使用 EMPHASIS，普通页面/弹窗标题常用 TITLE，关于窗口的大标题使用 DISPLAY。
- 中文字体不打包：`main.rs` 设置 `system_font_fallback: true`，eframe 通过
  DirectWrite / CoreText / fontconfig 按缺字回退加载系统字体；拉丁字符仍用 egui 自带字体。
- `ui/widgets.rs` 提供 `section_title`、`pill`、`card`、`paint_chip`、`primary_button`、`keycap`、
  `shortcut_row`、千位格式 `thousands`、耗时/吞吐格式化、三轴 `DragValue` 行 `vec3_row`。
- 视口不用 `egui::Image` 控件，而是自己算等比缩放后的图片矩形并用 `Painter::image` 绘制，
  这样像素坐标 ↔ 屏幕坐标的换算、HUD 标签与瞄准圈共用同一套坐标系。

### 6.7 CPU 参考对照快照

按 `C` 或菜单「渲染 → CPU 参考对照（低分辨率快照）」触发 `build_cpu_preview`：
按当前宽高比缩小（普通场景最长边 240、球数 >100 时 144），普通 4 spp、复杂 1 spp，
直接调用 `render::cpu::render_reference_parallel`（按行分片、与单线程版逐位相同），再用当前的色调映射/曝光/Gamma 编码为
`ColorImage`，`ctx.load_texture` 后用普通 `Window` 显示。它阻塞 UI 的时间很短
（本机三原色球 240×180×4 约 13 ms），并明确标明“仅教学对照”；场景、显示设置或种子变化时
旧快照被丢弃。这也是用视觉方式再次确认 CPU 与 GPU 的算法同构。

### 6.8 应用内日志与启动窗口

- **无控制台单 exe**：`main.rs` 顶部 `#![cfg_attr(windows, windows_subsystem = "windows")]`，
  Windows 加载器不再给 exe 配控制台窗口；`log` 仍照常工作，只是目的地换成了
  `logging.rs` 的进程内环形缓冲。
- **图标的两条通道**：`assets/app-icon.svg` 是康奈尔盒主题源稿；`build.rs` 用
  `winresource` 把 16–256px 七尺寸的 `app-icon.ico` 编译进 exe，负责资源管理器、桌面
  快捷方式看到的图标；`branding::window_icon()` 解码同一视觉的 512px PNG，经
  `ViewportBuilder::with_icon` 设置打开后的窗口、任务栏与 Alt-Tab 图标。顶栏通过
  `branding::load_texture()` 引用同一枚 PNG（不额外引入 egui 图片加载器），
  `examples/gui_qa.rs` 也复用 `window_icon()`。
  只设置其中一条，exe 与窗口图标就会不一致或回退成默认图标。
- **日志存储**：`logging::install()` 只装一次全局 logger，用 `env_filter` 解析 `RUST_LOG`
  （默认 `warn,smallpt_gpu_rs=info`，所以 wgpu 的启动细节只留 warning/error）。每条记录
  保存本地时间（jiff `HH:MM:SS.mmm`）、级别、去掉 crate 前缀的模块路径和消息；最多
  `MAX_ENTRIES = 2000` 条，超限丢最旧。界面每帧调用 `snapshot()` 取快照：缓冲自上次
  没有变化时返回的是同一份 `Arc`（不再逐帧克隆 2000 条），条目在写入时就把「模块 + 消息」
  折叠成小写搜索文本，`clear()` 清空并作废快照。`ui/logs.rs` 的普通 `egui::Window` 支持 4 档级别筛选、关键字搜索
  （消息/模块）、自动滚动（`ScrollArea::stick_to_bottom`）、复制显示项、清空；列表用
  `show_rows` 虚拟化，只排版可见的几十行（消息单行截断，悬停看全文）；`F12`
  或「帮助 → 运行日志…」开关，Esc 关闭。日志不落盘、不向 stdout/stderr 输出
  （启动失败与 panic 是例外，见 `append_fatal_log`）。
- **窗口默认几何**：`windowing::initial_inner_size(monitor_w, monitor_h)` 是纯函数，
  客户区宽高都取显示器的 85%，并用 `MIN_WINDOW_WIDTH/HEIGHT = 1024×640` 托底；
  `centered_outer_position()` 按**外框**尺寸居中（标题栏不会把视觉中心带偏）。
  `apply_default_geometry(cc)` 在 `eframe` 的 creator 回调里、第一帧显示前读取
  `current_monitor()` 的逻辑尺寸（物理像素 ÷ `window.scale_factor() × egui zoom`），
  用刚创建的窗口「外框−客户区」估装饰厚度，再发 `ViewportCommand::InnerSize` 与
  `OuterPosition`。eframe 本来就会隐藏窗口直到第一帧画完，所以不会先闪占位尺寸；
  拿不到显示器信息时退回 `NativeOptions::centered + 1480×920` 占位。`main.rs` 的
  占位尺寸不再是实际默认值，只作回退。

## 7. CPU 参考实现与对拍

- `render::cpu` 暴露：`intersect_sphere` / `intersect_scene` / `intersect_sphere_precise` /
  `intersect_scene_precise`（`Hit { t, index }`）/ `is_occluded` / `sample_lights` /
  `radiance` / `sample_pixel_radiance` / `render_reference` / `render_reference_parallel` /
  `render_reference_display` / `render_reference_parallel_display`。前两个 `render_reference*`
  返回未做子像素 clamp 的原始平均；后两个是显示口径（经典模式先逐子像素 clamp 再平均）。
- 界面用它做**画面拾取**：把点击位置换成像素中心射线，调用 `intersect_scene` 取最近图元；若为球体则选中并切到对象页，若为 Quad 则清除选择并提示对象编辑器只支持球体，空处则清除选择。
  这是选中球体的唯一依据，与 GPU 渲染解耦。
- `render_reference(scene, w, h, samples, seed)` 返回逐像素**平均线性辐射亮度**；
  先样本后像素的循环顺序与 GPU 每次 dispatch 的样本编号一致。
- 对拍测试 `gpu_and_cpu_agree_for_cornell_statistically`：64×48、4 spp、seed 2026，
  CPU 逐像素求和，GPU 读回累积缓冲的 xyz 总和，统计：
  - `relative_l1 = Σ|gpu − cpu| / Σ|cpu| ≈ 3.11×10⁻⁴`
  - 亮度 Pearson 相关 `≈ 0.999999`
  - 每样本平均亮度 `1.79100`（GPU）对 `1.79078`（CPU）；约 0.55% 像素落在 2% 相对误差之外
    （典型是阈值附近的路径分叉与极小数值，属浮点差异）。
  - 断言阈值放宽为 `relative_l1 < 0.02` 且 `corr > 0.99`，为不同 GPU 的超越函数实现留余量。
- 其他 GPU 测试：同种子两次渲染的累积缓冲逐元素相等、换种子后变化、增加样本时累积 xyz
  非减且 w 递增、清空后全 0 且显示纯黑、`set_tone_mapping` 不改累积、17×13 非对齐显示
  读回与 CPU `encode_rgb8` 差 ≤2、空场景、十八个内置场景逐个冒烟渲染；overlap 的经典语义
  CPU/GPU 对拍（本机 64×48×4：relative L1 ≈ 3.88e-4、相关 0.999979）；sky 的巨型球经典对拍
  （relative L1 ≈ 4.00e-4、相关 0.999999，同时验证 WGSL 的 `Df`、`df_guard` 与逐球自交保护）；
  `smallpt_cornell` 的经典显示口径对拍（32×24×8：GPU `read_display_linear`、CPU
  `render_reference_display` 与显示纹理平均差 0.002/255，且约 1/3 像素被子像素 clamp 改变）；
  在显式 1 槽 ↔ 经典 4 槽之间切换并继续采样、三盏灯之间夹着不发光球的多光源对拍
  （relative L1 ≈ 9e-5、相关 0.999999），专门钉住 `light_indices` 的顺序；接缝与 tent 采样的
  单元回归测试见 §4.5.6。smallpaint 的 64×48×4 spp 对拍（relative L1 ≈ 7.48e-5、相关
  0.999998）覆盖原生分支的假命中、权重、法线长度与 Halton 起点顺序；cornell 的兼容
  smallpaint 对拍（relative L1 ≈ 2.2e-2、相关 0.985）覆盖归一化法线、真实巨型球求交与
  `smallpaint_compat_scale` 的 GPU 传递；CPU 还遍历所有其它内置场景验证自动倍率后有限
  且均值对齐目标。

## 8. 与 C++ 原版的对应表

| 原版（SmallptGPU2 仓库） | 本版（Rust） | 备注 |
|---|---|---|
| `smallptGPU.cpp`（main/GLUT 初始化） | `src/main.rs` + `src/app.rs` | 窗口/日志/启动 |
| `renderconfig.h/.cpp`（`RenderConfig`、场景读取、设备设置、时间预算、负载均衡） | `src/app.rs` + `scene/parser.rs` + `render/gpu.rs` | 状态机取代全局 `config`；单 GPU，自适应预算 |
| `camera.h` + `UpdateCamera` | `src/camera.rs` | 含轨道/平移/推拉/俯仰夹紧 |
| `vec.h` | `src/math.rs` | `Vec3` + `Ray`；`bytemuck::Pod` |
| `geom.h`（Sphere/Refl/Ray） | `src/scene/mod.rs` | `Material` 枚举 + 解析 |
| `rendering_kernel.cl` 的 `SphereIntersect`/`Intersect`/`IntersectP`/`SampleLights`/`Radiance` | `render/cpu.rs` 与 `render/shader.wgsl` | 两套同构实现 |
| `rendering_kernel.cl` 的 MWC `GetRandom` + `seeds` 缓冲 | `rng.rs` + WGSL `seed_for_pixel` | 无状态哈希 + 每样本局部流 |
| `RadianceGPU` 的累积与 `toInt` | `shader.wgsl` 的 `accumulate` + `present` | 总和/计数 vec4；色调映射 |
| `renderdevice.h/.cpp`（context/queue/kernel/buffers/thread/barriers） | `render/gpu.rs` | wgpu 设备由 eframe 提供；主线程同步提交 |
| `displayfunc.h/.cpp`（GLUT 窗口/HUD/键盘） | `src/ui/*` + `app::handle_shortcuts` | 全新布局与交互 |
| `displayfunc` 的多设备负载可视化（`k`/`n`/`m`/`v`/`b`/`l`） | — | 选型明确不做；可在架构上扩展 |
| `p` 写 P3 PPM（从底向上） | `Ctrl+S` rfd 对话框 → 主线程 `read_display_rgba8` → 工作线程 `export::encode_png` + `write_atomically`，每帧 `poll_png_save` 轮询 | 写出当前显示画面 RGBA8；编码不卡 UI，先在同目录写 `.<目标文件名>.tmp` 再 rename：失败时目标保持原样、不产生截断文件，写或 rename 失败都会尽力清理临时文件，清理本身失败时才可能残留隐藏的 `.tmp` |
| `scenes/*.scn` | `scenes/*.scn` + `scene/library.rs` | 仅 SmallptGPU 自带的 6 个 `.scn` 与分发包逐字节一致；其余 12 个为改写、重建或新增，来源见 §4.5.3 与 scenes.md；全部经 `include_str!` 内嵌 |
| `README.txt` 里的键位 | `ui/dialogs.rs` 帮助表 + README | 重新设计，见 6.5 / README |

### 8.1 原版里值得在课堂上点出来的几处

1. **「万物皆球」**：房间的墙和地板其实是半径 10000 的球面。地球大小的球在相机附近看起来
   就像平面；代价是包围整个房间的球求交依然要走一遍同样的球体公式。
2. **漫反射不掷俄罗斯轮盘赌**：`rendering_kernel.cl` 里 `// Removed Russian Roulette in order
   to improve execution on SIMT`。路径上限固定 7 次命中，靠 `throughput` 颜色衰减自然变暗。
3. **`last_bounce_was_specular` 初始为 1**：所以相机直接命中发光体时会乘 `|cos|` 计入发光；
   如果第一次命中是漫反射，就交给 `SampleLights` 的直接光采样，避免重复计算。
4. **直接光采样遍历所有发光球**：原版没有光源列表，每条漫反射弹射都要扫一遍全部球；
   `complex.scn` 只有一个光源、783 个球，而**阴影射线**的遮挡测试仍要对全部球求交——
   这才是该场景原先约 65 ms/样本的主因。本版在 GPU 侧加了 `light_indices` 缓冲（§5.1）
   省掉「找灯」的那一遍扫描，求交也只读球心与半径（960×720 实测降到约 28 ms）；但遮挡
   测试刻意保留朴素遍历：这是保真项，BVH 是扩展题。
5. **原始 `viszero`**：`(v).x == 0.f) && ((v).x == 0.f) && ((v).z == 0.f)`，第二个 x 本应是 y。
   这个 bug 在本版已修正并写入测试（`emissive_check_uses_all_three_channels`）。

## 9. 测试地图与扩展指南

| 关注点 | 测试所在模块 | 代表测试 |
|---|---|---|
| 数学 | `math.rs` | `vec3_has_the_expected_gpu_friendly_layout` |
| 相机/导航 | `camera.rs`、`navigation.rs` | `basis_matches_original_fov_and_aspect_scaling`、`actual_fov_round_trips_through_legacy_plane_scale`、`legacy_origin_target_pair_maps_to_the_same_rendering_basis`、`middle_look_changes_orientation_but_keeps_position_fixed`、`quad_cornell_middle_drag_looks_around_instead_of_orbiting_the_room_center`、`pan_uses_one_fixed_scale_for_the_whole_gesture`、`explicit_orbit_requires_a_surface_and_cancels_back_to_start`、`held_keys_move_the_same_distance_at_different_frame_rates`、`wheel_input_after_an_idle_gap_starts_a_new_group_without_intermediate_ticks` |
| 随机/采样 | `rng.rs`、`sampling.rs` | `pcg_hash_matches_an_independent_python_implementation`、`cosine_hemisphere_mean_points_along_the_normal` |
| 场景解析 | `scene/parser.rs`、`scene/library.rs` | 错误行号与文本、18 个内置场景的球数/Quad 数/灯数/fov/追踪语义、`BuiltinOrigin` 来源分组、旧文件默认值、Quad 退化与折射拒绝 |
| CPU 算法 | `render/cpu.rs` | `sphere_intersection_returns_the_near_positive_root`、`quad_intersection_is_bounded_two_sided_and_rejects_misses`、`quad_blocks_shadow_rays_and_emits_via_area_sampling`、`direct_light_sampling_is_zero_when_light_is_blocked`、`smallpaint_naive_sphere_intersection_creates_false_hits_for_non_unit_rays`、`smallpaint_compat_mode_on_cornell_is_lit_after_scale_fit` |
| GPU/CPU 对拍 | `render/gpu.rs` | `gpu_and_cpu_agree_for_cornell_statistically`、`gpu_and_cpu_agree_for_quad_cornell_statistically`、`gpu_and_cpu_agree_for_classic_quad_cornell_statistically`、`gpu_and_cpu_agree_for_smallpaint_painterly_statistically`、`gpu_and_cpu_agree_for_smallpaint_compat_on_cornell`、`gpu_classic_depth_cap_stops_glass_tir_trap`、`gpu_display_texture_uses_the_same_tonemap_as_cpu_reference`、`gpu_display_matches_cpu_for_all_tonemaps_ev_and_gamma` |
| 导出/历史 | `export.rs`、`history.rs`、`ui/widgets.rs` | `exports_rgba_pixels_as_a_readable_png`、`atomic_write_cleans_up_temp_file_when_rename_onto_directory_fails`、`format_duration_rounds_to_tenths_before_splitting_minutes_and_seconds`、`rapid_changes_inside_the_window_coalesce_into_one_step`、`explicit_group_coalesces_a_long_gesture_into_one_undo_step`、`cancelling_a_group_restores_nothing_and_keeps_existing_history` |
| 真实窗口验收 | `examples/gui_qa.rs`、`app.rs::qa_screenshot_tracker_requires_every_callback_and_reports_failures` | 20 个状态的注入事件与截图；关键节点断言含右键菜单开关、显式模式切换、Undo/Redo；截图回调失败/超时或断言失败均返回非零（见 README） |
| 启动/日志 | `logging.rs`、`windowing.rs` | 2000 条环形缓冲、85% 尺寸、外框居中、副屏偏移 |
| 性能 | `render/gpu.rs::gpu_benchmark_probe`（ignored） | 打印各场景/批大小的耗时与吞吐 |

### 9.1 添加一个内置场景

1. 把 `.scn` 放进 `scenes/`（格式：`camera`、可选的 `fov` / `tracer` / `offset`、`size n`、
    可选的 `quads m`、`n` 行 `sphere` 与 `m` 行 `quad`）。不写可选行时就是原来的
    45°、显式光采样与 0.1 起点前移；
2. 在 `scene/library.rs` 的 `BUILTIN_SCENES` 加一项（`id`、`title`、`short_title`、`origin`、
   `blurb`、`include_str!`），并为它填写合适的 `BuiltinOrigin`；
3. 跑测试并同步固定数量与来源断言：把 `BUILTIN_SCENES` 的数组长度从 18 改为新总数，向
   `EXPECTED` 增一行，更新 `builtin_origins_keep_author_and_community_projects_apart` 的分组期望，
   并同步界面/文档中的场景计数；`library.rs` 会检查它可解析。`render/cpu.rs` 的亮度和
   有限性测试是手工列表，可按场景类型把新 id 加进对应测试
   （如 `glass_and_complex_scenes_render_finite_values`）；
   `gpu.rs` 的全场景冒烟测试会自动覆盖所有 `BUILTIN_SCENES`；
4. 界面场景网格按 2 列布局自动排列（当前 18 个排成 9 行；场景页有滚动区）；

### 9.2 添加一种材质 / 改算法

改一个材质至少需要同步四处：`Material` 枚举与 `.scn` 代码、`render/cpu.rs` 的 `match`、
`shader.wgsl` 的 `material` 分支、以及一个覆盖它的 CPU/GPU 对拍场景。随机数**调用顺序**
必须两边一致（见 4.3）；新增消耗随机数的分支记得先写进注释与对拍测试。
已支持的图元是球体与有限面积 Quad。若要继续加三角形/任意网格与 BVH，需要再增加
存储布局、CPU/GPU 求交、`.scn` 格式与解析器；可参照 Quad 这条路径扩展。

### 9.3 调试建议

- `RUST_LOG=debug` 可以让 wgpu/eframe 的适配器选择与驱动日志也进入应用内「运行日志」
  （默认只收本 crate 的 info 与其它 crate 的 warn/error；日志不再输出到终端）。
- 着色器校验失败时，wgpu 会在 `create_shader_module` 处报错并带 WGSL 行列号；改完
  `shader.wgsl` 先跑 `cargo test gpu_and_cpu_agree -- --nocapture`。
- 想观察统计数字可跑 `cargo test gpu_benchmark_probe --release -- --ignored --nocapture`。
- 界面改动后重跑 `gui_qa`：脚本的点击位置从上一帧的布局矩形推导（视口图片矩形、
  「场景」页签、场景卡片都记在 `SmallptApp::layout_rects`，由 ui 层每帧写入），镜面球按
  `CameraBasis::project` 投影到球心，不需要同步维护坐标。脚本在关键状态节点用 `qa_snapshot`
  断言状态（含右键菜单开/关、切回显式光采样和末尾 Ctrl+Z / Ctrl+Y），失败会 panic；但并非每次
  注入都有断言，部分步骤仍靠截图人工核对，保存、打开等原生文件对话框交互尚未纳入自动 QA。
  截图回调由 `QaScreenshotTracker` 汇总，窗口等全部回调完成后才关闭；保存失败、等待超时或断言
  失败都会让进程返回非零。窗口仍固定 1480×920 逻辑尺寸并关闭 `clamp_size_to_monitor_size`，
  以免截图随显示器漂移。新增控件时把它记进 `LayoutRects`，新增交互步骤时补一条断言并重跑，
  同时人工核对截图。
