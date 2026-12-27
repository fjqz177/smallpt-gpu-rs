# 内置场景来源

这份文档回答一个容易被界面里的「原版」二字搞混的问题：**每个内置场景到底是谁写的？**
结论是：18 个内置场景里，10 个来自 Kevin Beason 本人的材料（`smallpt.cpp` 的 1 个 +
`extraScenes.txt` 的 8 个场景 + vista 的声明对照 1 个），另外 6 个来自 David Bucciarelli
的 SmallptGPU / SmallptGPU2——那是 Kevin 主页 Ports 栏里链接的**社区 OpenCL 移植项目**；
接着 1 个是 Károly Zsolnai-Fehér 的 **smallpaint 绘画感场景**（2026-12-20 官方公开仓库）；
最后 1 个是本项目为演示 **Quad 有限平面与矩形面光源**原创的示例。

## 总览

| 来源分组（`BuiltinOrigin`） | 数量 | 作者 / 项目 | 内置 id |
|---|---:|---|---|
| `BeasonSmallpt` | 1 | Kevin Beason，`smallpt.cpp` 自带的原始 Cornell Box | `smallpt_cornell` |
| `BeasonExtraScenes` | 9 | Kevin Beason，`extraScenes.txt`：7 个按声明求值的场景、按站点图重建的 `vista`、vista 声明对照 `vista_declaration` | `sky`, `nightsky`, `island`, `vista`, `overlap`, `wada`, `wada2`, `forest`, `vista_declaration` |
| `BucciarelliSmallptGpu` | 6 | David Bucciarelli，SmallptGPU v1.6 / SmallptGPU2 v2.0 分发包 | `cornell`, `simple`, `caustic`, `caustic3`, `cornell_large`, `complex` |
| `ZsolnaiSmallpaint` | 1 | Károly Zsolnai-Fehér，smallpaint 的 `smallpaint_painterly.cpp` | `smallpaint` |
| `ProjectQuadDemo` | 1 | 本项目原创，演示 Quad 图元与矩形面光源 | `quad_cornell` |

界面上，当前场景标题下、场景卡片的悬停提示里都会显示对应分组（如
「Kevin Beason · extraScenes.txt」或「David Bucciarelli · SmallptGPU（社区移植）」）。
`src/scene/library.rs` 的 `BuiltinOrigin` 是这些分组在代码里的唯一来源。

## Kevin Beason 本人的场景（10 个内置条目）

Kevin 的主页 <http://www.kevinbeason.com/smallpt/> 提供两份「作者原文」：

1. **`smallpt.txt` / `smallpt.cpp` 自带的 Cornell Box**。原版 99 行 smallpt.cpp 的 `spheres[]`
   就是 9 个球：半径 1e5 的四面墙、16.5 的镜面球与玻璃球、半径 **600** 的顶灯（圆心
   y = 681.6 − .27 = 681.33，发光 12），以及 `.999` 的镜面/玻璃颜色。相机在
   `(50, 52, 295.6)`，方向 `normalize(0, -0.042612, -1)`，视口缩放 0.5135 rad，射线前移
   `d * 140`。本项目把它编为 **`smallpt_cornell`**（「smallpt 原版 · 康奈尔盒」）。
2. **`extraScenes.txt`（Kevin Beason, 2008-12-04）** 的 8 个场景声明：
   `sky` / `nightsky` / `island` / `vista` / `overlap` / `wada` / `wada2` / `forest`。
   原文是 C++ 表达式 + 球体；本项目按 double 求值后写成 `.scn` 的 f32 数值，并保留了
   原版相机与视口缩放。`sky` 的源码注释写着 “Idea stolen from Picogen … by
   phresnel/greenhybrid”，那是**灵感来源**的致谢，声明本身仍在 Kevin 的 extraScenes 里。
   `island` 也有 “Inspired by cover of …” 的灵感注释——不等于来自别的项目分发文件。

### vista 的两个内置条目

`extraScenes.txt` 里的 **vista 声明** 和 Kevin 站点上的
**[vista.png 参考图](../references/kevin-beason/vista.png)** 不是同一版
（详见 [architecture.md](architecture.md) §4.5.2）：

| id | 是什么 | 值/来源 |
|---|---|---|
| `vista` | 站点参考图的暮色版（22 球，无前景玻璃装饰球；水面仍由折射材质球表示） | 按 [vista.png](../references/kevin-beason/vista.png) 反推的较早版本重建：太阳发光 ×2、天空发光 ×1/3、草地 ×3、去掉前景玻璃装饰球与灌木（水面仍是折射材质） |
| `vista_declaration` | 当前 `extraScenes.txt` 的声明原版（24 球，蓝灰天空） | 逐字按声明求值 |

两张卡都属于 `BeasonExtraScenes` 分组；这是两份 Kevin 官方材料互相矛盾留下的版本对照。

### smallptGPU-Py 不是 Kevin 的声明

- **smallpt-gpu-py**（仓库名 [fjqz177/smallptGPU-Py](https://github.com/fjqz177/smallptGPU-Py)，
  旧文档写作 “smallpt-gpu-py”）是**本仓库作者 fjqz177 自己**的 Python/OpenCL 移植版，
  用来做行为参照。它既不是 Kevin Beason 的原文，也不在 Kevin 主页的 Ports 栏里；
  内置场景没有从它引入。
- Kevin 主页的 **Ports** 栏还列出 tokaspt、BSGP port、JavaScript port、Haskell port、
  smallpaint、Swift port 等社区实现。除 smallpaint 外，这些项目**没有**内置场景；
  唯一进入内置库的社区衍生项目是下一节的 SmallptGPU 系列。smallpaint 在 2026-12-20
  由原作者公开了 GitHub 官方仓库后，本版新增了它的一个场景（见下一节）。

## David Bucciarelli 的 SmallptGPU / SmallptGPU2（6 个）

页面 <http://davibu.interfree.it/opencl/smallptgpu/smallptGPU.html>（SmallptGPU v1.6）与
<http://davibu.interfree.it/opencl/smallptgpu2/smallptGPU2.html>（SmallptGPU2 v2.0）都写明
“Written by David Bucciarelli… based on Kevin Beason's Smallpt”。Kevin 的 smallpt 主页在
**Ports** 栏把它列为 “smallptGPU and smallptGPU2 by David Bucciarelli are OpenCL
implementations based on smallpt.”——它属于开源社区衍生项目，不是原作者声明的场景。

两个分发包都自带同样 6 个 `.scn` 文件，和本仓库的六个内置场景**逐字节相同**：

| 内置 id | 文件夹里的原文件 | 与 SmallptGPU v1.6 / v2.0 |
|---|---|---|
| `cornell` | `scenes/cornell.scn` | 相同 |
| `simple` | `scenes/simple.scn` | 相同 |
| `caustic` | `scenes/caustic.scn` | 相同 |
| `caustic3` | `scenes/caustic3.scn` | 相同 |
| `cornell_large` | `scenes/cornell_large.scn` | 相同 |
| `complex` | `scenes/complex.scn` | 相同 |

它们是 David 的 SmallptGPU 工程自带的示例场景（不是 `smallpt.cpp` / `extraScenes.txt` 的
原文）。`complex.scn` 可由包里的 `scene_build_complex.pl` 生成；其余场景没有单独署名。

核对用的原始压缩包（2026-12-26 从上面的作者页面下载）：

| 文件 | SHA-256 |
|---|---|
| `smallptgpu-v1.6.tgz` | `165f879af67f3b7ac25831a66844bf943d94f028eb6fd567b063b7ca62131504` |
| `smallptgpu-v2.0.tgz` | `e3c2c2d1fe7ed9996b548192691d2cfdc86164eee83b10c30b0c74fd3b275f4d` |
| `extraScenes.txt` | `843be2acd42745fdd05fd026b4528c46d8215db49b8eff4b5fa65af13d8d0c7c` |
| `smallpt.txt` | `43fcaca577824073f2ab384c0aa0fda5acdd57b6dee5041bdaa1d99a37f69fa1` |

## Károly Zsolnai-Fehér 的 smallpaint（1 个）

`smallpaint` 来自 [twominutepapers/smallpaint](https://github.com/twominutepapers/smallpaint)
的 `smallpaint_painterly.cpp`（2010 年写成，2026-12-20 由作者首次发到 GitHub）。
它是 TU Wien Rendering 课程的另一条教学渲染器支线，**不是** smallpt 的移植，也不是
上面「社区贡献」里 Lucas Franca 的 Rust 版。仓库里的 `smallpt_fixed.cpp` 是去掉采样 bug
后的版本，本版没有引入它。

原场景由 3 颗小球（镜面、玻璃、漫反射）、6 个平面（红/绿侧墙与白色房间）、1 颗半径
0.0001 的点光源组成，相机在原点看向 −Z。移植这个场景时本项目还用球体近似平面，所以：

- 颜色、半径、相机与材质照抄 `smallpaint_painterly.cpp`；
- 原版平面换成切平面相同的半径 10000 巨型球（中心在房间外、法线朝房间里）；
- 原版把 x 轴当竖直方向，本场景旋转成项目的 +Y 朝上（X=原 y、Y=原 −x、Z=原 z）；
- 用旧式 FOV 刻度 `114.59156°`（2 rad）在正方形画面下还原原版 90° 水平视场；`offset 0`
  （默认 960×720 保持垂直 90°、横向更宽）。

`tracer smallpaint` 会让 smallpaint 内核把半径 ≥ 1000 的「墙球」按切平面求交和取法线，
其它球仍用原版假设单位方向的球面公式。**这是有意保留的 bug 模式**，不是无偏路径追踪：
两个 Halton 维度完全相关、半球样本不旋转也不归一化，非单位方向还会让球面求交产生
几何上不存在的假命中——半径 0.0001 的点光源能贡献大片亮斑，就是这些错误共同造成的。
从界面把任意普通 smallpt 场景切到 smallpaint 时，会走
[architecture.md](architecture.md) §4.6.4 的「通用绘画感」兼容：巨型球还原成真正球面、
法线翻向入射光、漫反射倍率改 1.0，并自动预采样一个亮度倍率（右侧「适配亮度」可重算）；
它保留同一个采样 bug，但不同场景的观感会不同。原景的亮度设置与点击方式（「原作显示
（Gamma 1.0）」）见 §4.6 与 [README](../README.md)。

许可是 **MITNC-1.0（MIT + NO CLAUDE）**，不是纯 MIT；全文与覆盖文件见
[`LICENSES/README.md`](../LICENSES/README.md)。

## 本项目原创的 Quad 有限平面示例（1 个）

`quad_cornell`（「有限平面康奈尔盒 · Quad」）**不是任何原作者提供的场景**，而是本项目
为验证新增的有限面积平行四边形图元与矩形面光源原创的 Cornell 风格示例。它的构图参考
Henrik Wann Jensen 主页上的两球 Cornell box 系列（左右红/蓝墙、镜面球与玻璃球、顶部
面光源），但几何与参数是本项目用 Quad 重新搭建的，**不声称逐项复刻**那张成图：

- 房间是 120×100×120 的开放式盒子，由 8 块双面结构 Quad（地板、后墙、左红墙、右蓝墙与围出灯口的 4 块天花板边框）拼成，正面不封口；
- 顶部 50×40 的发光 Quad 是矩形面光源，与天花板齐平且不重叠（避免天花板紧贴灯面产生 `1/d²` 近场萤火虫），显式光采样按面积均匀取点；
- 两颗半径 20 的球分别是镜面球（颜色 `0.7`）与玻璃球（项目固定 IOR `1.5`）；
- 相机在房间外 `(0, 50, 205)`，用 `fov 47.465378` 把项目的旧式平面缩放换算成约 45° 垂直视场；
- 文件用 `size 2` 声明两颗球，再用新增的 `quads 9` 声明九个 Quad（8 块结构 + 1 块灯）；这是本项目 `.scn` 的
  可选扩展语法（见 [architecture.md](architecture.md) §4.7）。

Quad 是双面图元，两面都能散射与发光；解析器只允许漫反射（0）或镜面（1），拒绝折射材质（2）
——无限薄的单层平面没有明确的内外，玻璃请继续用封闭球体表示。Quad 目前只参与渲染，
对象编辑器仍只编辑球体。

## 最容易搞混的一对：名叫 cornell 的默认场景

默认打开、排第一的 **`cornell`（「康奈尔盒 · SmallptGPU 版」）不是** `smallpt.cpp` 原版！
它来自 SmallptGPU 的 `scenes/cornell.scn`，被 David 改过相机、灯和镜面参数。原版由
`smallpt_cornell` 单独提供。关键差别：

| 参数 | `cornell`（SmallptGPU） | `smallpt_cornell`（Kevin smallpt.cpp） |
|---|---|---|
| 相机位置 | `(50, 45, 205.6)` | `(50, 52, 295.6)` |
| 视口缩放 | 旧式 45° 平面缩放（默认） | 0.5135 rad（`fov 29.421383`） |
| 射线前移 | 0.1 | 140 |
| 顶灯半径 | 7 | 600 |
| 顶灯圆心 y | 66.6 | 681.33 |
| 镜面 / 玻璃颜色 | 0.9 | 0.999 |
| 追踪语义 | 显式光采样（SmallptGPU） | `tracer smallpt`（原版 smallpt） |

所以之前文档里孤立的「原版 / 原版场景」的说法不再使用：「原版」现在要么明确指
**Kevin Beason 的 smallpt/extraScenes 原文**，要么明确指 **SmallptGPU 自己的分发包**。
旧文档把 `SmallptGPU2 的 6 个场景` 写成 “原版 SmallptGPU 场景” 容易被读成 Kevin 的场景；
本次已改成「David Bucciarelli · SmallptGPU（社区移植）」，并在界面、README、
[architecture.md](architecture.md) 同步。

## 对照用的原作者成图

[`references/kevin-beason/`](../references/README.md) 保存了 2026-12-26 从 Kevin Beason 主页
原样下载的 9 张成图：首页主图 `result_25k.png`（原版 `smallpt.cpp` 康奈尔盒）和 More Scenes
的 `sky` / `nightsky` / `wada` / `island` / `wada2` / `vista` / `overlap` / `forest`。
它们只用于还原对照，不是本项目的产物，也不参与构建或测试。逐文件来源、SHA-256 与
使用边界见 [references/README.md](../references/README.md)。
