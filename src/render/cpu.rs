//! CPU 参考路径追踪器：与 WGSL 内核逐句对应的一份「教科书版」实现。
//!
//! 这份实现不追求快，只追求**能对着原版 C++ / OpenCL 代码逐行读懂**。
//! 它同时承担三件事：
//!
//! 1. 教学：所有公式都在这里用 Rust 写清楚，并配上中文注释；
//! 2. 测试：GPU 版的结果会与它做逐像素/统计对照；
//! 3. 参考：界面拾取、导航求交与 CPU 对照快照都会调用它。
//!
//! # 整体流程（一次 `radiance` 调用 = 一条从相机出发的光路）
//!
//! 下面以默认的 [`TracingMode::ExplicitLights`]（SmallptGPU 语义）为例；经典 smallpt 与
//! smallpaint 的分支差异见后文以及 `docs/architecture.md` §4.5、§4.6。
//!
//! ```text
//! 相机射线
//!     │
//!     ▼
//! 与场景求最近交点（Sphere / Quad）
//!     │
//!     ├─ 未命中───────────────────────────▶ 返回累计颜色（背景为黑）
//!     │
//!     ▼
//! 命中发光体？
//!     ├─ 是（上次为镜面弹射）─────────────▶ 计入 emission 后返回
//!     ├─ 是（否则）───────────────────────▶ 直接返回
//!     │
//!     ▼ 否
//! 按材质继续传播
//!     ├─ DIFF 漫反射──────────────────────▶ 直接光采样 + 余弦半球弹射
//!     ├─ SPEC 镜面────────────────────────▶ 沿镜像方向继续
//!     └─ REFR 玻璃────────────────────────▶ 按菲涅耳概率选反射 / 折射
//!     │
//!     ▼
//! 重复，直到未命中 / 命中发光体 / 超过深度上限
//! ```
//!
//! # 与原版 SmallptGPU 的对应关系
//!
//! | 本文件 | 原版 `rendering_kernel.cl` |
//! |---|---|
//! | [`intersect_sphere`] | `SphereIntersect` |
//! | [`intersect_scene`] | `Intersect` |
//! | [`is_occluded`] | `IntersectP` |
//! | [`sample_lights`] | `SampleLights` |
//! | [`radiance`] | `Radiance` |
//! | [`sample_pixel_radiance`] | `RadianceGPU` 中从生成相机射线到 `Radiance` 的那一段 |
//! | [`render_reference`] | 外层多帧累积循环（原版由 `RenderConfig::Execute` 驱动） |
//!
//! # 刻意保留的原版设计
//!
//! - 交点距离下限 [`EPSILON`] = 0.01；
//! - 一条光路最多处理 7 次表面交互（`depth = 0..=6`），之后直接返回；
//! - **漫反射不掷俄罗斯轮盘赌**（原版为了 SIMT 效率删掉了它），
//!   只有折射时的「反射还是透射」用菲涅耳概率做选择；
//! - 漫反射命中时先做一次**直接光采样**（遍历所有发光图元：先球体，后 Quad），
//!   颜色乘进路径吞吐量之后再加；
//! - 发光只在「上一次是镜面弹射」时计入：相机直视光源、镜面反射看到光源、折射后看到光源；
//!   漫反射命中发光体不加，因为它的贡献已由直接光采样覆盖。
//!
//! 以上是默认的 [`TracingMode::ExplicitLights`]（SmallptGPU 语义）。`tracer smallpt`
//! 的 extraScenes 改用 [`TracingMode::ClassicSmallpt`]：没有直接光采样、发光不门控、
//! 超过 5 次命中后用俄罗斯轮盘、没有 7 次硬上限；实现见 `radiance_classic_smallpt`。
//! `tracer smallpaint` 使用 [`TracingMode::SmallpaintPainterly`]，复刻原作的采样 bug，
//! 实现见 `radiance_smallpaint_painterly`。

use std::f32::consts::PI;
use std::thread;

use crate::camera::CameraBasis;
use crate::math::{Ray, Vec3};
use crate::rng::{Rng, seed_for_pixel};
use crate::sampling::{
    radical_inverse_base2, sample_cosine_hemisphere, sample_uniform_sphere,
    smallpaint_correlated_hemisphere,
};
use crate::scene::{Material, Quad, Scene, Sphere, TracingMode};

/// 光线与表面相交时允许的最近距离，沿用原版的 `EPSILON 0.01`。
///
/// 比它更近的交点会被忽略，用来避免「光线刚离开表面就撞到自己」造成的自相交噪点。
pub const EPSILON: f32 = 0.01;

/// Kevin Beason 原版 `smallpt.cpp` 在 `Sphere::intersect` 里写的自交阈值 `eps = 1e-4`。
///
/// 经典模式必须用这个更小的阈值：巨型墙球相交处，贴着接缝的漫反射命中点离相邻墙只有
/// 0.01 以下（典型样本约 0.0046～0.008），用显式模式的 `EPSILON = 0.01` 会把真正的下一面墙当成
/// 自交丢掉，射线随后穿出房间命中室外灯球，在天花板与墙的交线上留下一条白缝。
pub const CLASSIC_EPSILON: f32 = 1.0e-4;

/// 经典 smallpt 的保险丝深度上限。
///
/// 经典语义没有原版 `MAX_DEPTH = 6` 硬上限，靠俄罗斯轮盘终止；但玻璃的
/// `color = 1` 时 `p = max(color) = 1`，轮盘永远不会失败。数值上贴着临界角的
/// 折射光一旦在玻璃球内部被算成 `cos2t < 0`（全内反射），就会沿对称弦无限
/// 反弹，CPU 卡死、GPU 触发设备丢失。这个上限远高于正常路径的深度，只在
/// 这类失控路径上截断并返回当前累计值；CPU 与 WGSL 用同一个值。
pub const CLASSIC_MAX_DEPTH: u32 = 1024;

/// 经典 smallpt 的每像素子像素数：原版是 2×2，共 4 个各自独立累积的 tent 采样层。
pub const CLASSIC_SUBPIXEL_COUNT: usize = 4;

/// 原版的内层循环条件是 `if (depth > 6) return`：
/// `depth` 从 0 开始，所以最多处理 `depth = 0..=6` 共 7 次表面命中。
pub const MAX_DEPTH: u32 = 6;

/// 玻璃的折射率（原版写死 `nt = 1.5`，外部介质 `nc = 1.0`）。
pub const GLASS_IOR: f32 = 1.5;

/// smallpaint 原作递归的硬上限：`if (depth >= 20) return`。
pub const SMALLPAINT_MAX_HITS: u32 = 20;
/// smallpaint painterly 版写死的折射率（`params["refr_index"] = 1.9`）。
pub const SMALLPAINT_IOR: f32 = 1.9;
/// smallpaint 自己的 `eps = 1e-4`（平面与球求交共用）。
pub const SMALLPAINT_EPSILON: f32 = 1.0e-4;
/// 半径不小于这个值的球体在原生 smallpaint 模式里按「房间平面」处理。
///
/// smallpaint 原作的墙是六个平面；内置
/// `scenes/smallpaint.scn` 用半径 10000 的巨型球近似它们。若沿用原版「假设方向是
/// 单位向量」的球面求交，巨型球并不会等价于平面（未归一化的方向会得到完全不同
/// 的判别式）。因此原生 smallpaint 内核（`smallpaint_native`）把半径 ≥ 1000 的球
/// 换成它的切平面来求交与取法线，正好还原原版 `Plane::intersect` / `Plane::normal`
/// 的语义。smallpaint 兼容模式对巨型球改用高精度球面求交；普通 smallpt 路径仍走
/// 它们原本的球面求交。
pub const SMALLPAINT_PLANE_RADIUS: f32 = 1000.0;
/// 原版每命中一次都把 `emission` 乘 2 加到当前路径结果里；没有独立的发光门控，
/// 但祖先漫反射权重仍会参与。本迭代实现等价地写成
/// `total += weight * emission * 2`（`weight` 对应原版递归返回后乘上的权重）。
pub const SMALLPAINT_EMISSION_SCALE: f32 = 2.0;
/// 原版漫反射权重里的魔法系数：`cost * color * 0.1`。
pub const SMALLPAINT_DIFFUSE_SCALE: f32 = 0.1;
/// 原版直接把 0–255 的浮点值写进 PPM；本项目的显示管线从 `[0, 1]` 开始，所以统一除以 255。
/// Gamma 调成 1.0 并使用 Clamp 色调映射时，显示结果与原作的直接截断输出只差 8 位量化
/// 的舍入方式（本项目 +0.5，原版直接截断，通常 ≤1 级）。
pub const SMALLPAINT_DISPLAY_DIVISOR: f32 = 255.0;

/// 「光线打到了哪个图元、距离多远」。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// 沿射线方向的距离参数 `t`。
    pub t: f32,
    /// 统一图元下标：`[0, spheres.len())` 是球体，之后是 `scene.quads`。
    ///
    /// 先球后 Quad 的顺序让旧场景（没有 Quad）的下标完全不变，也方便界面判断
    /// 一次拾取命中的是不是可编辑的球体。
    pub index: usize,
}

/// CPU 路径追踪里对「命中图元」的轻量引用，统一取材质/发光/法线。
#[derive(Clone, Copy, Debug)]
enum SurfaceRef<'a> {
    Sphere(&'a Sphere),
    Quad(&'a Quad),
}

impl<'a> SurfaceRef<'a> {
    #[inline]
    fn from_hit(scene: &'a Scene, index: usize) -> Self {
        let sphere_count = scene.spheres.len();
        if index < sphere_count {
            Self::Sphere(&scene.spheres[index])
        } else {
            Self::Quad(&scene.quads[index - sphere_count])
        }
    }

    #[inline]
    fn emission(self) -> Vec3 {
        match self {
            Self::Sphere(sphere) => sphere.emission,
            Self::Quad(quad) => quad.emission,
        }
    }

    #[inline]
    fn color(self) -> Vec3 {
        match self {
            Self::Sphere(sphere) => sphere.color,
            Self::Quad(quad) => quad.color,
        }
    }

    #[inline]
    fn material(self) -> Material {
        match self {
            Self::Sphere(sphere) => sphere.material,
            Self::Quad(quad) => quad.material,
        }
    }

    #[inline]
    fn is_emissive(self) -> bool {
        match self {
            Self::Sphere(sphere) => sphere.is_emissive(),
            Self::Quad(quad) => quad.is_emissive(),
        }
    }

    /// 单位几何法线；球面法线由球心指向命中点，Quad 法线恒定。
    #[inline]
    fn normal(self, hit_point: Vec3) -> Vec3 {
        match self {
            Self::Sphere(sphere) => (hit_point - sphere.center).normalize(),
            Self::Quad(quad) => quad.normal(),
        }
    }
}

/// 求一条射线与单个球面的最近正交点（射线方程见函数体注释）。
///
/// 推导：设球心 `c`、半径 `r`、`op = c - o`，射线上点为 `o + t·d`。
///
/// ```text
/// a = d·d，b = op·d，c = op·op - r²
/// |o + t·d - c|² = r²
/// a·t² - 2·b·t + c = 0
/// t = (b ± sqrt(b² - a·c)) / a
/// ```
///
/// 这里**不假设 `d` 已精确归一化**。`normalize()` 后的 f32 方向长度仍可能差 1 ulp；
/// 对几百到几千单位远的交点，这点平方长度误差会让交点沿半径偏出约 `t·ulp`，
/// 掠射时甚至达到百分之几——刚弹走的射线会被误判成再次击中同一颗球。
/// 保留二次项系数 `a = d·d` 才能让交点真正落回球面。
///
/// 先试较小的根（从外面进入球体），它不大于 `EPSILON` 时再试较大的根
/// （可能是相机/光线从球体内部射出）。两个根都不行就返回 `None`。
/// 这个形式同时覆盖了外→内、内→外、相切与未命中，无需分情况。
#[inline]
pub fn intersect_sphere(sphere: &Sphere, ray: &Ray) -> Option<f32> {
    let op = sphere.center - ray.origin;
    let direction_len_sq = ray.direction.length_sq();
    if direction_len_sq <= 0.0 {
        return None;
    }
    let b = op.dot(ray.direction);
    let c = op.length_sq() - sphere.radius * sphere.radius;
    let discriminant = b * b - direction_len_sq * c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();

    let t_near = (b - root) / direction_len_sq;
    if t_near > EPSILON {
        return Some(t_near);
    }
    let t_far = (b + root) / direction_len_sq;
    if t_far > EPSILON { Some(t_far) } else { None }
}

/// 求一条射线与有限面积平行四边形的最近正交点。
///
/// 设四边形 `P(s, t) = origin + s·u + t·v`（`s, t ∈ [0, 1]`），平面法线
/// `N = u × v`（长度就是面积）。先求射线与无限平面的交点，再解 Gram 方程
/// 得到局部坐标 `(s, t)` 并检查边界。四边形是双面的，`N` 朝哪一侧都能命中。
/// 与 WGSL 的 `intersect_quad` 逐句对应，`epsilon` 是最近交点下限。
#[inline]
fn intersect_quad_with_epsilon(quad: &Quad, ray: &Ray, epsilon: f32) -> Option<f32> {
    let normal_area = quad.normal_area();
    let denominator = normal_area.dot(ray.direction);
    if denominator == 0.0 {
        return None;
    }
    let t = normal_area.dot(quad.origin - ray.origin) / denominator;
    if t.is_nan() || t <= epsilon {
        return None;
    }

    let point = ray.at(t);
    let relative = point - quad.origin;
    let uu = quad.edge_u.length_sq();
    let uv = quad.edge_u.dot(quad.edge_v);
    let vv = quad.edge_v.length_sq();
    let determinant = uu * vv - uv * uv;
    if determinant.is_nan() || determinant <= 0.0 {
        return None;
    }
    let ru = relative.dot(quad.edge_u);
    let rv = relative.dot(quad.edge_v);
    let s = (vv * ru - uv * rv) / determinant;
    let local_v = (uu * rv - uv * ru) / determinant;
    if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&local_v) {
        return None;
    }
    Some(t)
}

/// 显式 / SmallptGPU 语义下的 Quad 求交（最近交点下限为 [`EPSILON`]）。
#[inline]
pub fn intersect_quad(quad: &Quad, ray: &Ray) -> Option<f32> {
    intersect_quad_with_epsilon(quad, ray, EPSILON)
}

/// 用两个 `f32` 表示一个更宽尾数的小数（float-float / double-float）。
///
/// 原版 smallpt 的球体求交用 `double`（约 53 位尾数），而 SmallptGPU 的
/// `SphereIntersect` 用 `float`。`tracer smallpt` 的 extraScenes 里全是半径
/// 一万到十万的巨型球——`b*b - op.dot(op) + rad*rad` 里三个约 1e10 的数相减，
/// f32 只有 24 位尾数，抵消误差会达到数百，足够让掠射光线的交点距离偏掉
/// 千分之几。实测这会让 sky 的地面系统性少蓝约 4/255，金属球也会偏色。
///
/// 这里把和/积的舍入误差留在 `lo` 里（TwoSum / TwoProduct），等价于把关键
/// 表达式以约 48 位尾数求值。WGSL 没有 f64，`shader.wgsl` 里有一份逐句对应的
/// `Df` 实现；**供 `tracer smallpt` 以及 smallpaint 兼容模式对半径 ≥ 1000 球的
/// 高精度球面求交使用**。显式光采样模式仍保留原版 SmallptGPU 的 f32 语义。
#[derive(Clone, Copy, Debug)]
struct Df {
    hi: f32,
    lo: f32,
}

impl Df {
    #[inline]
    fn from_f32(value: f32) -> Self {
        Self { hi: value, lo: 0.0 }
    }

    /// Knuth 的 TwoSum：`hi + lo` 在数学上恰等于 `self + other`。
    ///
    /// 这里刻意**不做**常见 double-float 库的「重新归一化」步骤（`hi = s + e;
    /// lo = e - (hi - s)`）；保持 (s, e) 这种未规范化（lazy）的表示，后续的
    /// df_add / df_mul 仍然按同一套公式参与计算。仅靠 lazy 还不够：WGSL 允许
    /// 实现重新结合浮点运算，`shader.wgsl` 的 `df_guard` 会把中间值异或一个
    /// 编译期未知的 0 来阻止补偿项被代数化简掉。这个 0 由 binding 6 的只读存储槽
    /// `df_zero_source` 提供，在路径开头读入 `var<private> df_zero`；不能放回
    /// uniform padding（早期 `globals._pad2` 方案会偶发被驱动优化穿透，已废弃）。
    #[inline]
    fn add(self, other: Self) -> Self {
        let s = self.hi + other.hi;
        let bb = s - self.hi;
        let e = (self.hi - (s - bb)) + (other.hi - bb) + self.lo + other.lo;
        Self { hi: s, lo: e }
    }

    #[inline]
    fn sub(self, other: Self) -> Self {
        self.add(Self {
            hi: -other.hi,
            lo: -other.lo,
        })
    }

    /// 带误差项的乘法：`mul_add(a, b, -p)` 给出 `a*b` 的精确舍入余项。
    #[inline]
    fn mul(self, other: Self) -> Self {
        let p = self.hi * other.hi;
        let e = self.hi.mul_add(other.hi, -p) + self.hi * other.lo + self.lo * other.hi;
        Self { hi: p, lo: e }
    }

    #[inline]
    fn sq(self) -> Self {
        let p = self.hi * self.hi;
        let e = self.hi.mul_add(self.hi, -p) + 2.0 * self.hi * self.lo + self.lo * self.lo;
        Self { hi: p, lo: e }
    }
}

/// WGSL 的 f32 除法只保证约 2.5 ULP 误差（NVIDIA 上实测会与 CPU 的 IEEE
/// 除法差 1 ULP，足以让同种子 CPU/GPU 对拍走上不同路径）。用一次 FMA
/// 残差修正把商拉回正确舍入值；CPU 与 WGSL 必须使用完全相同的写法。
#[inline]
fn refined_div(numerator: f32, denominator: f32) -> f32 {
    let quotient = numerator / denominator;
    let residual = (-quotient).mul_add(denominator, numerator);
    quotient + residual / denominator
}

/// 与 [`intersect_sphere`] 相同的几何，但判别式用 float-float 计算；`epsilon` 是最近根下限。
///
/// 它用于经典 smallpt 语义，以及 smallpaint 兼容模式的巨型球求交：原版用 double，
/// 我们补回巨型球体上损失的精度。
/// 普通求交用原版的 `eps = 1e-4`；从上一命中点出发时，上一颗球单独用 0.01 挡住
/// f32 命中点量化造成的自交（见 [`CLASSIC_EPSILON`] 与 `intersect_scene_precise_guarded`）。
#[inline]
fn intersect_sphere_precise_with_epsilon(sphere: &Sphere, ray: &Ray, epsilon: f32) -> Option<f32> {
    let opx = Df::from_f32(sphere.center.x).sub(Df::from_f32(ray.origin.x));
    let opy = Df::from_f32(sphere.center.y).sub(Df::from_f32(ray.origin.y));
    let opz = Df::from_f32(sphere.center.z).sub(Df::from_f32(ray.origin.z));
    let dx = Df::from_f32(ray.direction.x);
    let dy = Df::from_f32(ray.direction.y);
    let dz = Df::from_f32(ray.direction.z);

    let b = opx.mul(dx).add(opy.mul(dy)).add(opz.mul(dz));
    let op_sq = opx.sq().add(opy.sq()).add(opz.sq());
    let radius = Df::from_f32(sphere.radius);
    let a = dx.sq().add(dy.sq()).add(dz.sq());
    let c = op_sq.sub(radius.sq());
    let discriminant = b.sq().sub(a.mul(c));
    let discriminant = discriminant.hi + discriminant.lo;
    if discriminant < 0.0 {
        return None;
    }

    let root = discriminant.sqrt();
    let b = b.hi + b.lo;
    let a = a.hi + a.lo;
    if a <= 0.0 {
        return None;
    }

    // 判别式有 Df 精度，但 b - √D 仍在 f32 里相减：在半径 1e5 的墙球上，
    // 两个约 1e5 的数抵消后误差可达 0.01，正好骗过 EPSILON，使下一次弹射再次
    // 命中同一颗球（GPU 上的同心环）。用 (b+√D)(b-√D)=a·c 改写成稳定根：
    // 球内且 b<0 时用 c/(b-√D)；球内且 b≥0 时 (b+√D)/a 本来就是同号相加；
    // 球外的近根用 c/(b+√D)。不能对球内一律用 c/(b-√D)：玻璃球内 c≈0 时
    // 分母 b-√D 也会相消，会把玻璃折射算坏。
    let c = c.hi + c.lo;
    if c < 0.0 {
        let t_out = if b < 0.0 {
            refined_div(c, b - root)
        } else {
            (b + root) / a
        };
        return (t_out > epsilon).then_some(t_out);
    }
    if b > 0.0 {
        let t_near = refined_div(c, b + root);
        if t_near > epsilon {
            return Some(t_near);
        }
        let t_far = (b + root) / a;
        if t_far > epsilon {
            return Some(t_far);
        }
    }
    None
}

/// 经典 smallpt 的精确球面求交，最近根下限为原版的 [`CLASSIC_EPSILON`]。
#[inline]
pub fn intersect_sphere_precise(sphere: &Sphere, ray: &Ray) -> Option<f32> {
    intersect_sphere_precise_with_epsilon(sphere, ray, CLASSIC_EPSILON)
}

/// [`intersect_scene`] 的经典 smallpt 版本：遍历顺序与 tie-break 相同，
/// 只把每颗球的求交换成 [`intersect_sphere_precise`]。
pub fn intersect_scene_precise(scene: &Scene, ray: &Ray) -> Option<Hit> {
    intersect_scene_precise_guarded(scene, ray, None)
}

/// 经典 smallpt 的最近命中；`previous_hit` 是当前射线出发时刚离开的图元统一下标。
///
/// 巨型墙球以 f32 坐标表示时，命中点 `ray.at(t)` 的坐标量化误差可达 0.004；若对所有球
/// 都用原版的 1e-4，下一跳可能因这一点误差再次“命中”同一颗球（CPU 与 GPU 的舍入
/// 方向还不同，会破坏对拍）。这里只对 `previous_hit` 保留显式模式的 0.01 自交保护，
/// 其他图元（例如接缝另一侧只隔着约 0.0046～0.008 的相邻墙）仍按原版 1e-4 正常命中。
///
/// 叠加 Quad 后仍按统一图元下标从大到小检查（先 Quad、后球体），严格 `<` 才替换，
/// 与 GPU 的遍历顺序保持一致；没有 Quad 的旧场景行为逐位不变。
fn intersect_scene_precise_guarded(
    scene: &Scene,
    ray: &Ray,
    previous_hit: Option<usize>,
) -> Option<Hit> {
    let mut best_t = 1.0e20_f32;
    let mut best_index = None;

    let sphere_count = scene.spheres.len();
    for (index, quad) in scene.quads.iter().enumerate().rev() {
        let unified = sphere_count + index;
        let epsilon = if previous_hit == Some(unified) {
            EPSILON
        } else {
            CLASSIC_EPSILON
        };
        if let Some(t) = intersect_quad_with_epsilon(quad, ray, epsilon)
            && t < best_t
        {
            best_t = t;
            best_index = Some(unified);
        }
    }

    for (index, sphere) in scene.spheres.iter().enumerate().rev() {
        let epsilon = if previous_hit == Some(index) {
            EPSILON
        } else {
            CLASSIC_EPSILON
        };
        if let Some(t) = intersect_sphere_precise_with_epsilon(sphere, ray, epsilon)
            && t < best_t
        {
            best_t = t;
            best_index = Some(index);
        }
    }

    best_index.map(|index| Hit { t: best_t, index })
}

/// 在场景所有球体与 Quad 中找最近的命中。
///
/// 按原版习惯**从后往前**遍历，只有严格更近（`t < best_t`）才替换；
/// 统一图元下标先球后 Quad，因此这里先倒序检查 Quad、再倒序检查球体：距离完全相同时
/// 会选统一下标更大的那个。没有 Quad 的旧场景与原来的球体倒序遍历完全一致。
pub fn intersect_scene(scene: &Scene, ray: &Ray) -> Option<Hit> {
    let mut best_t = 1.0e20_f32; // 与原版相同的「很远很远」初始值
    let mut best_index = None;

    let sphere_count = scene.spheres.len();
    for (index, quad) in scene.quads.iter().enumerate().rev() {
        if let Some(t) = intersect_quad(quad, ray)
            && t < best_t
        {
            best_t = t;
            best_index = Some(sphere_count + index);
        }
    }

    for (index, sphere) in scene.spheres.iter().enumerate().rev() {
        if let Some(t) = intersect_sphere(sphere, ray)
            && t < best_t
        {
            best_t = t;
            best_index = Some(index);
        }
    }

    best_index.map(|index| Hit { t: best_t, index })
}

/// 阴影射线检测：从 `ray.origin` 沿 `ray.direction` 走 `max_t` 距离之内有没有几何体？
///
/// 只要有任意交点距离 `d < max_t` 就返回 `true`。调用方传入的 `max_t` 通常是
/// 「到光源的距离减去 `EPSILON`」，避免把光源自己算成遮挡物。
pub fn is_occluded(scene: &Scene, ray: &Ray, max_t: f32) -> bool {
    let quad_blocks = scene
        .quads
        .iter()
        .any(|quad| matches!(intersect_quad(quad, ray), Some(d) if d < max_t));
    if quad_blocks {
        return true;
    }
    scene
        .spheres
        .iter()
        .any(|sphere| matches!(intersect_sphere(sphere, ray), Some(d) if d < max_t))
}

/// 直接光采样：在漫反射命中点 `hit_point` 处，对所有发光图元做一次蒙特卡洛估计。
///
/// 对每盏球形灯：
///
/// 1. 在灯的单位球面上**按面积均匀**取一个点 `unit`，得到灯面点 `c + r·unit`；
/// 2. 连一条从命中点到灯面点的阴影射线，方向记作 `direction`，长度记作 `distance`；
/// 3. `wo = -direction·unit` 是灯面法线与出射方向的余弦（背向命中点的半边要跳过）；
///    `wi = direction·normal` 是命中点法线与入射方向的余弦（背向光源的表面不加）；
/// 4. 若阴影射线没有被挡住，该灯贡献的辐射亮度为：
///
/// ```text
/// Le · (4π·r²) · wi · wo / distance²
/// ```
///
/// 其中 `4πr²` 是整颗球的表面积：在灯面上按面积均匀选点，PDF 为 `1/(4πr²)`。
/// 这里沿用原版 SmallptGPU 的保真口径，直接计入 `4πr²`、没有额外乘 `1/π`。
/// 如果严格按漫反射 BRDF `albedo/π` 与面积 PDF 推导，面积因子应为 `4r²`；
/// 当前写法相对该推导多保留一个 `π`，这是刻意保留的原版特征，不是 π 抵消。
///
/// 对每盏发光 Quad（双面发光）：
///
/// 1. 消耗两次 `[0, 1)` 随机数 `(s, t)`，在参数平面上均匀取出点
///    `origin + s·u + t·v`；面积 PDF 为 `1 / |u × v|`；
/// 2. `wo = |direction · unit_normal|`（双面都发光），`wi = direction · normal`；
/// 3. 可见时贡献 `Le · area · wi · wo / distance²`。与球灯相同，这里沿用显式
///    光采样的保真口径，直接计入 `area`、没有额外乘 `1/π`；严格按 `albedo/π`
///    与面积 PDF `1/area` 推导应为 `area/π`，当前同样多保留一个 `π`。
///
/// # 随机数顺序
///
/// 每一盏发光图元**无论之后是否被遮挡**都会先消耗两次随机数（取灯面点）。
/// 发光列表先球体、后 Quad，与 [`Scene::emissive_indices`] 的 GPU 顺序一致。
/// WGSL 版本必须按完全相同的顺序调用，否则两条路径的采样序列会对不上。
pub fn sample_lights(scene: &Scene, hit_point: Vec3, normal: Vec3, rng: &mut Rng) -> Vec3 {
    let mut result = Vec3::ZERO;

    for light in &scene.spheres {
        if !light.is_emissive() {
            continue;
        }

        let unit = sample_uniform_sphere(rng);
        let sphere_point = light.center + unit * light.radius;

        let mut direction = sphere_point - hit_point;
        let distance = direction.length();
        if distance <= 0.0 {
            // 退化保护：灯面点恰好落在命中点上。原版会在此产生除零；跳过即可。
            continue;
        }
        direction *= 1.0 / distance;

        let wo = direction.dot(unit);
        if wo > 0.0 {
            // 选到了灯背面（从灯内向外的那半面），对这位着色点不可见。
            continue;
        }
        let wo = -wo;

        let wi = direction.dot(normal);
        if wi <= 0.0 {
            // 着色点背对它，或者切线入射。
            continue;
        }

        let shadow_ray = Ray::new(hit_point, direction);
        if is_occluded(scene, &shadow_ray, distance - EPSILON) {
            continue;
        }

        let scale = 4.0 * PI * light.radius * light.radius * wi * wo / (distance * distance);
        result += light.emission * scale;
    }

    for light in &scene.quads {
        if !light.is_emissive() {
            continue;
        }

        let s = rng.next_f32();
        let t = rng.next_f32();
        let light_point = light.origin + light.edge_u * s + light.edge_v * t;
        let normal_area = light.normal_area();
        let area = normal_area.length();
        if area.is_nan() || area <= 0.0 {
            continue;
        }
        let light_normal = normal_area * (1.0 / area);
        let mut direction = light_point - hit_point;
        let distance = direction.length();
        if distance <= 0.0 {
            continue;
        }
        direction *= 1.0 / distance;

        let wo = direction.dot(light_normal).abs();
        if wo <= 0.0 {
            continue;
        }
        let wi = direction.dot(normal);
        if wi <= 0.0 {
            continue;
        }

        let shadow_ray = Ray::new(hit_point, direction);
        if is_occluded(scene, &shadow_ray, distance - EPSILON) {
            continue;
        }

        let scale = area * wi * wo / (distance * distance);
        result += light.emission * scale;
    }

    result
}

/// 计算一条光线的辐射亮度估计（不含相机抖动；相机射线由调用方生成）。
///
/// 返回值是 RGB 三通道的**线性空间**辐射亮度，还没有做伽马校正或色调映射。
/// 默认的 [`TracingMode::ExplicitLights`] 走 SmallptGPU 的显式光采样算法
/// （`radiance_explicit_lights`，对应 WGSL `radiance`）；[`TracingMode::ClassicSmallpt`]
/// 走 Kevin Beason 原版 smallpt 的经典语义（`radiance_classic_smallpt`，对应 WGSL
/// `radiance_classic`）；[`TracingMode::SmallpaintPainterly`] 复刻绘画感 bug
/// （`radiance_smallpaint_painterly`，对应 WGSL `radiance_smallpaint`）。
pub fn radiance(scene: &Scene, start_ray: Ray, rng: &mut Rng) -> Vec3 {
    match scene.tracing_mode {
        TracingMode::ExplicitLights => radiance_explicit_lights(scene, start_ray, rng),
        TracingMode::ClassicSmallpt => radiance_classic_smallpt(scene, start_ray, rng),
        TracingMode::SmallpaintPainterly => radiance_smallpaint_painterly(scene, start_ray, rng),
    }
}

/// SmallptGPU 的显式光采样路径追踪（本项目默认的语义）。
///
/// 返回时这条光路可能：没打中任何东西（背景黑）、打中发光体返回、
/// 或者弹射次数用完返回当前累积值。
///
/// 吞吐量 `throughput` 记录的是「光线走到这里为止，一路乘上的材质颜色与概率权重」。
/// 每命中一个表面就把它乘到 `throughput` 上；最终加到 `total` 里的所有光都要乘它。
fn radiance_explicit_lights(scene: &Scene, start_ray: Ray, rng: &mut Rng) -> Vec3 {
    let mut ray = start_ray;
    let mut total = Vec3::ZERO;
    let mut throughput = Vec3::ONE;

    // 初始为 true：相机直接看到光源时，要把发光加到画面里。
    let mut last_bounce_was_specular = true;
    let mut depth: u32 = 0;

    loop {
        // 原版：if (depth > 6) return。depth=0 处理相机第一次命中，最多到 depth=6。
        if depth > MAX_DEPTH {
            return total;
        }

        let Some(hit) = intersect_scene(scene, &ray) else {
            // 没有几何体就返回黑色（原版 simple/caustic 的「天空」就是黑背景）。
            return total;
        };
        let hit_point = ray.at(hit.t);
        let surface = SurfaceRef::from_hit(scene, hit.index);
        let normal = surface.normal(hit_point);

        // 原版：dp = dot(normal, ray.d)；nl = -sign(dp) * normal。
        // 我们改用 if 避免 dp == 0 时 sign 返回 0 把法线变成零向量（等价于更稳健的实现）。
        let cos_in = normal.dot(ray.direction);
        let nl = if cos_in < 0.0 { normal } else { -normal };

        // ---------- 发光体：只把它「看见」的情况计入画面 ----------
        if surface.is_emissive() {
            if last_bounce_was_specular {
                total += throughput * surface.emission() * cos_in.abs();
            }
            return total;
        }

        match surface.material() {
            // ---------- 漫反射 DIFF ----------
            Material::Diffuse => {
                last_bounce_was_specular = false;

                // 光线能量乘上表面颜色；之后不管直接光还是间接光都用新的吞吐量。
                throughput *= surface.color();

                // 1) 直接光采样：连向所有发光图元（先球体，后 Quad），降低「等随机弹射恰好撞到灯」的噪声。
                let direct = sample_lights(scene, hit_point, nl, rng);
                total += throughput * direct;

                // 2) 间接光：按余弦权重在法线半球内随机选一个新方向继续前进。
                let new_direction = sample_cosine_hemisphere(nl, rng);
                ray = Ray::new(hit_point, new_direction);
            }

            // ---------- 镜面反射 SPEC ----------
            Material::Specular => {
                last_bounce_was_specular = true;
                throughput *= surface.color();

                // 反射公式：d' = d - 2(d·n)n
                let new_direction = ray.direction - normal * (2.0 * normal.dot(ray.direction));
                ray = Ray::new(hit_point, new_direction);
            }

            // ---------- 理想电介质（玻璃）REFR ----------
            Material::Refractive => {
                last_bounce_was_specular = true;

                let reflected = ray.direction - normal * (2.0 * normal.dot(ray.direction));

                // into=true 表示射线从空气（折射率 1）进入玻璃（1.5）。
                let into = normal.dot(nl) > 0.0;
                let eta = if into { 1.0 / GLASS_IOR } else { GLASS_IOR };
                let ddn = ray.direction.dot(nl);
                let cos2t = 1.0 - eta * eta * (1.0 - ddn * ddn);

                if cos2t < 0.0 {
                    // 全内反射：没有透射解，只能反射。不额外乘概率权重。
                    throughput *= surface.color();
                    ray = Ray::new(hit_point, reflected);
                } else {
                    // 斯涅尔定律求透射方向。推导细节与原版一致。
                    let kk = (if into { 1.0 } else { -1.0 }) * (ddn * eta + cos2t.sqrt());
                    let transmitted = (ray.direction * eta - normal * kk).normalize();

                    // 菲涅耳反射率（Schlick 近似的形式，但 cos 用的是折射方向投影）。
                    let a = GLASS_IOR - 1.0;
                    let b = GLASS_IOR + 1.0;
                    let r0 = (a * a) / (b * b);
                    let c = 1.0 - (if into { -ddn } else { transmitted.dot(normal) });
                    let fresnel = r0 + (1.0 - r0) * c.powi(5);
                    let transmittance = 1.0 - fresnel;

                    // SmallptGPU 原版在显式模式下用「反射概率 P = 0.25 + 0.5·Re」
                    // 做俄罗斯轮盘赌，选中的分支除以对应概率，保证期望值不变。
                    let p_reflect = 0.25 + 0.5 * fresnel;
                    let reflect_weight = fresnel / p_reflect;
                    let transmit_weight = transmittance / (1.0 - p_reflect);

                    if rng.next_f32() < p_reflect {
                        throughput *= surface.color() * reflect_weight;
                        ray = Ray::new(hit_point, reflected);
                    } else {
                        throughput *= surface.color() * transmit_weight;
                        ray = Ray::new(hit_point, transmitted);
                    }
                }
            }
        }

        depth += 1;
    }
}

/// Kevin Beason 原版 smallpt 的路径追踪语义（迭代版，与 WGSL `radiance_classic` 一致）。
///
/// 和默认的 [`radiance_explicit_lights`] 相比，它刻意不调用 [`sample_lights`]：
/// - 命中发光体后**不**再按上一次弹射类型门控，而是像原版 `obj.e + f.mult(...)`
///   那样把 `throughput * emission` 直接相加（没有余弦因子），并且光路**继续**传播；
/// - 漫反射只做余弦半球弹射，靠随机路径自己撞到灯；
/// - 每次表面命中都先做俄罗斯轮盘：`depth`（从 1 起）超过 5 后，以 `p = max(f)`
///   的概率继续并令 `f /= p`，否则返回当前表面的 `throughput * emission`；
/// - 因此没有 [`MAX_DEPTH`] 的硬截断，路径可以继续很多次（只要轮盘让它活下来）。
///
/// 上游 smallpt.cpp 的玻璃分支按 `++depth` 区分：`depth ≤ 2` 同时计算反射、透射
/// 两条分支，并按菲涅耳反射率 `Re` 与透射率 `Tr` 加权求和（不抽随机数）；`depth > 2`
/// 才以 `P = 0.25 + 0.5·Re` 掷一次轮盘，并分别用 `Re/P`、`Tr/(1-P)` 补偿权重。
/// 本实现不区分这两档：每次玻璃命中都抽一次随机数，以真实菲涅耳反射率
/// `clamp(Re, 0, 1)` 作为概率选一条分支，两分支权重都等于 1。这样与上游各深度的
/// 估计器期望相同：相对上游浅层的双分支求和，它用一次重要性采样替代双分支展开
/// （少了重复追踪，但多一次选择方差）；相对上游深层的 P 轮盘，它消除了
/// `Re/P`、`Tr/(1-P)` 的额外权重方差，避免 `overlap` 中近法线透射权重反复放大
/// 形成的长尾萤火虫。显式 SmallptGPU 模式则在所有深度都使用 P 轮盘并补偿权重，
/// 不是“只复刻了原版浅层”。
///
/// 随机数消耗顺序与 WGSL 版本严格一致：`depth > 5` 先抽一次轮盘，DIFF 抽两次，
/// 玻璃在 `cos2t >= 0` 时抽一次选分支，SPEC 不抽。`extraScenes` 的八个场景用
/// `tracer smallpt` 选中这条语义。
fn radiance_classic_smallpt(scene: &Scene, start_ray: Ray, rng: &mut Rng) -> Vec3 {
    let mut ray = start_ray;
    let mut total = Vec3::ZERO;
    let mut throughput = Vec3::ONE;
    let mut depth: u32 = 0;
    let mut previous_hit: Option<usize> = None;

    loop {
        if depth >= CLASSIC_MAX_DEPTH {
            return total;
        }
        let Some(hit) = intersect_scene_precise_guarded(scene, &ray, previous_hit) else {
            return total;
        };
        previous_hit = Some(hit.index);
        let hit_point = ray.at(hit.t);
        let surface = SurfaceRef::from_hit(scene, hit.index);
        let normal = surface.normal(hit_point);
        let cos_in = normal.dot(ray.direction);
        let nl = if cos_in < 0.0 { normal } else { -normal };

        // 原版：f=obj.c；p=max(f)；if (++depth>5) 用 p 做俄罗斯轮盘。
        let mut f = surface.color();
        let p = f.x.max(f.y).max(f.z);
        depth += 1;
        if depth > 5 {
            if rng.next_f32() < p {
                f *= 1.0 / p;
            } else {
                return total + throughput * surface.emission();
            }
        }

        // 原版的 DIFF / SPEC / REFR 三个分支都以 obj.e 开头；没有余弦，也没有门控。
        total += throughput * surface.emission();

        match surface.material() {
            Material::Diffuse => {
                throughput *= f;
                let new_direction = sample_cosine_hemisphere(nl, rng);
                ray = Ray::new(hit_point, new_direction);
            }
            Material::Specular => {
                throughput *= f;
                let new_direction = ray.direction - normal * (2.0 * normal.dot(ray.direction));
                ray = Ray::new(hit_point, new_direction);
            }
            Material::Refractive => {
                let reflected = ray.direction - normal * (2.0 * normal.dot(ray.direction));
                let into = normal.dot(nl) > 0.0;
                let eta = if into { 1.0 / GLASS_IOR } else { GLASS_IOR };
                let ddn = ray.direction.dot(nl);
                let cos2t = 1.0 - eta * eta * (1.0 - ddn * ddn);

                if cos2t < 0.0 {
                    throughput *= f;
                    ray = Ray::new(hit_point, reflected);
                } else {
                    let kk = (if into { 1.0 } else { -1.0 }) * (ddn * eta + cos2t.sqrt());
                    let transmitted = (ray.direction * eta - normal * kk).normalize();
                    let a = GLASS_IOR - 1.0;
                    let b = GLASS_IOR + 1.0;
                    let r0 = (a * a) / (b * b);
                    let c = 1.0 - (if into { -ddn } else { transmitted.dot(normal) });
                    let fresnel = r0 + (1.0 - r0) * c.powi(5);
                    let p_reflect = fresnel.clamp(0.0, 1.0);

                    if rng.next_f32() < p_reflect {
                        throughput *= f;
                        ray = Ray::new(hit_point, reflected);
                    } else {
                        throughput *= f;
                        ray = Ray::new(hit_point, transmitted);
                    }
                }
            }
        }
    }
}

/// smallpaint（原版 painterly bug 版）的路径追踪内核。
///
/// 这不是一个正确的蒙特卡洛积分器，而是对 Károly Zsolnai-Fehér 的
/// `smallpaint_painterly.cpp` 的忠实复刻（2010；2026-12-20 官方公开）。和本项目另外
/// 两条语义相比，它刻意保留以下「错误」：
///
/// 1. **两个 Halton 维度共用同一个 base-2 序列**：局部半球的 `u1 == u2`，二维低差异
///    采样塌缩成一条对角线。这里用 PCG 给路径选一个起始下标，每次漫反射 +1（原因见
///    [`radical_inverse_base2`]）。
/// 2. **没有把半球样本转进法线坐标系**：`direction = normal + local`，直接相加；
///    也不归一化。小球的法线朝外、墙面巨型球的法线朝房间里，方向分布会随法线方向
///    扭曲成彩色笔触；后续的余弦权重、反射和折射都会继承这个偏差。
/// 3. **不使用直接光采样**：命中发光图元时累加 `weight * emission * 2`（递归的
///    每一层都加，`weight` 保留祖先漫反射权重），光路还会继续弹射；镜面不乘物体颜色、
///    玻璃永远只折射、没有菲涅耳选择。
/// 4. **硬深度 20**（原版 `if (depth >= 20) return`）；没有俄罗斯轮盘。
///
/// 权重 `weight` 是把原版递归改成迭代后的等价物：漫反射分支乘 `cost * color * 0.1`，
/// 镜面/折射分支保持权重不变。原生 smallpaint 的数值最终除以
/// [`SMALLPAINT_DISPLAY_DIVISOR`]，让默认显示管线可以直接使用；兼容模式不除 255，
/// 改为乘 `smallpaint_compat_scale`。把 Gamma 设为 1.0 并使用 Clamp 色调映射时，
/// 原生场景与原作直接写 PPM 的观感一致。
///
/// 原版逐线程持久的 Halton 状态会受 OpenMP 调度影响；本实现在每个样本开头只消耗
/// `rng.next_u32()` 作为 Halton 起始下标，之后不再消耗随机数，CPU/GPU 的消耗顺序一致。
/// 这是对上游 smallpaint 的衍生实现，许可见 `LICENSES/README.md`（MITNC-1.0）。
fn radiance_smallpaint_painterly(scene: &Scene, start_ray: Ray, rng: &mut Rng) -> Vec3 {
    let mut halton_index = rng.next_u32();
    let mut ray = start_ray;
    let mut total = Vec3::ZERO;
    let mut weight = Vec3::ONE;
    let mut depth = 0_u32;

    while depth < SMALLPAINT_MAX_HITS {
        let Some(hit) = smallpaint_intersect_scene(scene, &ray) else {
            break;
        };
        let hit_point = ray.at(hit.t);
        let surface = SurfaceRef::from_hit(scene, hit.index);
        // 原版的 Sphere::normal 是 (p - c) / r，不归一化；未归一化方向导致的「假命中」
        // 处 hit_point 根本不在球面上，normal 的长度也就不是 1。这里必须忠实保留。
        // Quad 没有对应的原版实现：这里使用标准单位法线，不做「假命中」修正。
        let normal = match surface {
            SurfaceRef::Sphere(object) => {
                if scene.smallpaint_native {
                    if object.radius >= SMALLPAINT_PLANE_RADIUS {
                        (-object.center).normalize()
                    } else {
                        (hit_point - object.center) / object.radius
                    }
                } else {
                    // 兼容模式只保留「假命中」，但不让假命中点的非单位法线把权重推爆；
                    // 球面几何法线统一归一化，折射分支仍要靠它的符号区分进入/离开介质。
                    ((hit_point - object.center) / object.radius).normalized_or_zero()
                }
            }
            SurfaceRef::Quad(_) => surface.normal(hit_point),
        };

        // 原版在进入任何材质分支之前都执行：clr += Vec(emission) * 2。
        // 这里用 weight 表达「祖先的漫反射权重」：原版递归在回溯时才乘这些权重，
        // 迭代写法在当前层把同一份权重乘给 emission 即可。
        total += weight * surface.emission() * SMALLPAINT_EMISSION_SCALE;

        match surface.material() {
            Material::Diffuse => {
                halton_index = halton_index.wrapping_add(1);
                let u = radical_inverse_base2(halton_index);
                let local = smallpaint_correlated_hemisphere(u);
                // 关键 bug：不转正交基，也不归一化。
                // 原版 smallpaint 的平面法线朝房间里、球面法线从球心朝外，天然面向入射光；
                // 普通 smallpt 场景的相机常在巨型房间球内部，原始法线背向房间，需要像
                // smallpt 的 `nl` 那样翻向入射方向（只影响通用兼容模式）。
                let diffuse_normal = if scene.smallpaint_native || normal.dot(ray.direction) < 0.0 {
                    normal
                } else {
                    -normal
                };
                let new_direction = diffuse_normal + local;
                let cost = new_direction.dot(diffuse_normal);
                let diffuse_scale = if scene.smallpaint_native {
                    SMALLPAINT_DIFFUSE_SCALE
                } else {
                    1.0
                };
                weight *= surface.color() * (cost * diffuse_scale);
                ray = Ray::new(hit_point, new_direction);
            }
            Material::Specular => {
                let cost = ray.direction.dot(normal);
                let reflected = ray.direction - normal * (2.0 * cost);
                // 原版反射分支里调用了 .norm()，但不乘物体颜色。
                ray = Ray::new(hit_point, reflected.normalize());
            }
            Material::Refractive => {
                // 照抄 smallpaint_painterly.cpp 的折射分支：没有菲涅耳选择，只走折射；
                // 无透射解时直接结束（连反射都不加）。n 被连续取了两次倒数，故意保留。
                let mut n = SMALLPAINT_IOR;
                let mut n_normal = normal;
                if n_normal.dot(ray.direction) > 0.0 {
                    n_normal = -n_normal;
                    n = 1.0 / n;
                }
                n = 1.0 / n;
                let cost1 = -n_normal.dot(ray.direction);
                let cost2 = 1.0 - n * n * (1.0 - cost1 * cost1);
                if cost2 <= 0.0 {
                    break;
                }
                let direction = ray.direction * n + n_normal * (n * cost1 - cost2.sqrt());
                ray = Ray::new(hit_point, direction.normalize());
            }
        }
        depth += 1;
    }

    if scene.smallpaint_native {
        total * (1.0 / SMALLPAINT_DISPLAY_DIVISOR)
    } else {
        // 通用绘画感：普通 smallpt 场景的显示线性值本来就是 0–1 量级，
        // 不能再除以 255；用界面的低分辨率预采样估出的倍率适配各场景亮度。
        total * scene.smallpaint_compat_scale
    }
}

/// smallpaint 原版的 `Sphere::intersect` 逐句翻译。
///
/// 原版的二次方程**假设射线方向是单位向量**，所以漏掉了 `a = d·d`：
/// `disc = b² − 4c`、`t = (−b ± √disc) / 2`。正常情况下 camera 会在 `Ray` 构造时
/// 归一化方向；但 smallpaint 的漫反射 bug 把 `ray.d = N + hemisphere(...)` 直接赋给
/// 已有射线、绕过了构造函数。于是 `|d|` 不再为 1，这套单位假设的求交会产生大量
/// 几何上并不存在的「假命中」——尤其把半径 0.0001 的点光源放大成画笔亮点。
/// 这个函数刻意保留同一套错误公式（以及 `t > 1e-4` 的阈值）。
#[inline]
fn smallpaint_intersect_sphere(sphere: &Sphere, ray: &Ray) -> Option<f32> {
    let op = ray.origin - sphere.center;
    let b = 2.0 * op.dot(ray.direction);
    let c = op.length_sq() - sphere.radius * sphere.radius;
    let discriminant = b * b - 4.0 * c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();
    let sol1 = -b + root;
    let sol2 = -b - root;
    if sol2 > SMALLPAINT_EPSILON {
        Some(sol2 * 0.5)
    } else if sol1 > SMALLPAINT_EPSILON {
        Some(sol1 * 0.5)
    } else {
        None
    }
}

/// 把大型「房间球」当作原版平面：`n = −normalize(c)`，`n·p + (|c| − r) = 0`。
///
/// 六个墙球的球心都在房间外，原点附近的房间一侧正是球的内侧；这个切平面与球面在
/// 房间中心附近相切，并且不受射线方向长度的影响——和原版 `Plane::intersect` 一样。
#[inline]
fn smallpaint_intersect_plane(sphere: &Sphere, ray: &Ray) -> Option<f32> {
    if sphere.radius < SMALLPAINT_PLANE_RADIUS {
        return None;
    }
    let normal = (-sphere.center).normalize();
    let offset = sphere.center.length() - sphere.radius;
    let denominator = normal.dot(ray.direction);
    if denominator == 0.0 {
        return None;
    }
    let t = -(normal.dot(ray.origin) + offset) / denominator;
    (t > SMALLPAINT_EPSILON).then_some(t)
}

/// smallpaint 版的最近命中：**从前往后**遍历（原版 `for x=0..size` + 严格小于，tie 取小下标），
/// 原生 smallpaint 的大球用切平面近似，兼容模式的大球用高精度球面求交，小球用原版
/// 那套单位方向的球面求交。随后再正序检查 Quad（统一图元下标更大），使用标准
/// 射线-平行四边形求交；旧场景没有 Quad 时顺序完全不变。
fn smallpaint_intersect_scene(scene: &Scene, ray: &Ray) -> Option<Hit> {
    let mut best_t = 1.0e20_f32;
    let mut best_index = None;
    for (index, sphere) in scene.spheres.iter().enumerate() {
        let hit = if sphere.radius >= SMALLPAINT_PLANE_RADIUS {
            if scene.smallpaint_native {
                smallpaint_intersect_plane(sphere, ray)
            } else {
                // 普通 smallpt 场景的巨型球是真实的曲面房间/天空/地形；兼容模式保留
                // 通用球面求交（含 a=d·d），不再套用「切平面近似」。
                intersect_sphere_precise(sphere, ray)
            }
        } else {
            smallpaint_intersect_sphere(sphere, ray)
        };
        if let Some(t) = hit
            && t < best_t
        {
            best_t = t;
            best_index = Some(index);
        }
    }
    let sphere_count = scene.spheres.len();
    for (offset, quad) in scene.quads.iter().enumerate() {
        if let Some(t) = intersect_quad_with_epsilon(quad, ray, SMALLPAINT_EPSILON)
            && t < best_t
        {
            best_t = t;
            best_index = Some(sphere_count + offset);
        }
    }
    best_index.map(|index| Hit { t: best_t, index })
}

/// 经典 smallpt 的 tent 滤波器抖动：输入两次随机数之一，返回 [-1, 1] 内的偏移。
///
/// 原版 `smallpt.cpp` 用 `r = 2·u`，前半段取 `√r−1`、后半段取 `1−√(2−r)`。
/// 概率密度是三角形（中间高、两端低），比均匀抖动更平滑地压住硬边。
fn tent_jitter(rng: &mut Rng) -> f32 {
    let r = 2.0 * rng.next_f32();
    if r < 1.0 {
        r.sqrt() - 1.0
    } else {
        1.0 - (2.0 - r).sqrt()
    }
}

/// 经典 smallpt 中，`sample_index` 落在 2×2 子像素的哪一格。
///
/// 下标安排：`0=(sx0,sy0)`、`1=(sx1,sy0)`、`2=(sx0,sy1)`、`3=(sx1,sy1)`。
/// 子像素只影响采样位置；每个样本完整追踪后只记入自己的那一格。CPU 与 WGSL
/// 必须使用同一个映射，否则同一 `sample_index` 的相机射线会不同。
fn classic_subpixel(sample_index: u32) -> u32 {
    sample_index & 3
}

/// 经典 smallpt 的相机抖动：2×2 子像素中心 + 原版的 tent 抖动。
///
/// 原版对每个像素的两个轴各分 2 个子区间（`sx` / `sy ∈ {0,1}`），
/// 在子区间内用 tent 抖动，再把这 4 个互相重叠的 tent 采样层各自累计、截断、平均。
/// 偏移先换算成相对像素中心的单元，再交给 [`CameraBasis::ray`]。
fn classic_pixel_jitter(sample_index: u32, rng: &mut Rng) -> (f32, f32) {
    let subpixel = classic_subpixel(sample_index);
    let sx = (subpixel & 1) as f32;
    let sy = ((subpixel >> 1) & 1) as f32;
    let dx = tent_jitter(rng);
    let dy = tent_jitter(rng);
    ((sx + 0.5 + dx) * 0.5 - 0.5, (sy + 0.5 + dy) * 0.5 - 0.5)
}

/// 一个样本属于哪个累积槽：非经典模式（显式与 smallpaint）只有一个槽；经典模式按
/// `sample_index % 4` 轮流进入 2×2 子像素槽。和 [`classic_subpixel`] 必须一致。
fn sample_slot(tracing_mode: TracingMode, sample_index: u32) -> usize {
    if tracing_mode == TracingMode::ClassicSmallpt {
        classic_subpixel(sample_index) as usize
    } else {
        0
    }
}

/// 对一个像素、一个样本做完整估计：先抖动像素生成相机射线，再追踪它。
///
/// # 随机数顺序（与 WGSL 对齐的契约）
///
/// 1. `pixel_index = y * width + x`；
/// 2. 用 `seed_for_pixel(seed, pixel_index, sample_index)` 初始化本样本的 `Rng`；
/// 3. 非经典模式先取两次 `next_signed()` 作为均匀抖动：显式模式随即进入 `radiance`；
///    smallpaint 模式在 `radiance_smallpaint_painterly` 开头再消耗一次 `next_u32()`
///    作为 Halton 起始下标，之后不再消耗随机数；
/// 4. 经典模式改用两次随机数做 `tent_jitter()`，再按 `sample_index % 4` 放进 2×2
///    子像素的对应中心；
/// 5. 之后的随机数全部交给 [`radiance`] 的弹射/采样流程。
///
/// 这个顺序是 CPU 与 GPU 能逐样本对照的基础，改任何一步都要同步改 `shader.wgsl`。
pub fn sample_pixel_radiance(
    scene: &Scene,
    basis: &CameraBasis,
    seed: u32,
    sample_index: u32,
    x: u32,
    y: u32,
) -> Vec3 {
    debug_assert!(x < basis.width && y < basis.height);
    let pixel_index = y * basis.width + x;
    let mut rng = Rng::new(seed_for_pixel(seed, pixel_index, sample_index));
    let (jitter_x, jitter_y) = if scene.tracing_mode == TracingMode::ClassicSmallpt {
        classic_pixel_jitter(sample_index, &mut rng)
    } else {
        let jitter_x = rng.next_signed();
        let jitter_y = rng.next_signed();
        (jitter_x, jitter_y)
    };
    let ray = basis.ray(x, y, jitter_x, jitter_y);
    radiance(scene, ray, &mut rng)
}

/// 每个像素的累积数据：四个子像素槽各自保存辐射亮度总和与路径数。
///
/// 非经典模式（显式与 smallpaint）只使用槽 0；经典 smallpt 模式四个槽都用。
/// 把槽分开，才能在显示时
/// 还原原版「每个子像素先 clamp 到 `[0, 1]`、再平均」的抗锯齿语义。
#[derive(Clone, Copy, Debug, PartialEq)]
struct PixelSlots {
    sums: [Vec3; CLASSIC_SUBPIXEL_COUNT],
    counts: [u32; CLASSIC_SUBPIXEL_COUNT],
}

impl Default for PixelSlots {
    fn default() -> Self {
        Self {
            sums: [Vec3::ZERO; CLASSIC_SUBPIXEL_COUNT],
            counts: [0; CLASSIC_SUBPIXEL_COUNT],
        }
    }
}

impl PixelSlots {
    fn add_sample(&mut self, slot: usize, color: Vec3) {
        self.sums[slot] += color;
        self.counts[slot] += 1;
    }

    /// 不做子像素 clamp 的普通线性平均，供 CPU/GPU 原始样本对拍使用。
    fn raw_mean(&self, samples: u32) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for channel_sum in self.sums {
            sum += channel_sum;
        }
        sum / samples as f32
    }

    /// 显示用线性平均：每个非空子像素先取均值并 clamp 到 `[0, 1]`，再按路径数加权平均。
    ///
    /// 这正是原版 smallpt 的 `c[i] += clamp(r, 0, 1) / 4` 在四个子像素样本数相同时
    /// 的等式；这里按路径数加权是为了在渐进渲染尚未凑满 4 的倍数时也不忽明忽暗。
    fn display_linear_mean(&self) -> Vec3 {
        let mut weighted = Vec3::ZERO;
        let mut weight = 0.0_f32;
        for slot in 0..CLASSIC_SUBPIXEL_COUNT {
            let count = self.counts[slot];
            if count == 0 {
                continue;
            }
            let mean = self.sums[slot] / count as f32;
            weighted += mean.clamp(0.0, 1.0) * count as f32;
            weight += count as f32;
        }
        weighted / weight.max(1.0)
    }
}

/// 用 CPU 参考实现完整渲染一张图，返回**逐像素的平均线性辐射亮度**（行优先、左上角原点）。
///
/// 这是「把每个样本估计加起来再除以样本数」的最朴素累积方式，**不做**经典模式的
/// 子像素 clamp；GPU 版 `read_accumulation()` 返回同样口径的总和与计数
/// （`xyz / w` 即原始平均），供对拍与教学用。
/// 需要和屏幕显示一致的线性结果（含 2×2 子像素 clamp）时用
/// [`render_reference_display`] 或 [`render_reference_parallel_display`]。
///
/// 这个函数是单线程的，只适合小图 / 教学 / 测试；交互式渲染由 GPU 负责。
/// 需要在界面上快速出一张 CPU 快照时用 [`render_reference_parallel`]，两者逐位相同。
pub fn render_reference(
    scene: &Scene,
    width: u32,
    height: u32,
    samples: u32,
    seed: u32,
) -> Vec<Vec3> {
    render_slots(scene, width, height, samples, seed, false)
        .into_iter()
        .map(|pixel| pixel.raw_mean(samples))
        .collect()
}

/// [`render_reference`] 的多线程版：按行分片交给可用线程，结果与单线程版**逐位相同**。
///
/// 为什么可以无锁并行：每个样本的值只由 `(seed, pixel_index, sample_index)` 三个数决定
/// （见 [`seed_for_pixel`]），像素之间互不依赖。于是 `std::thread::scope` 把输出缓冲
/// 切成几段，每个线程各写各的段即可，不需要任何同步。
///
/// 为什么还能逐位相同：浮点加法不满足交换律，所以这里刻意保持与单线程版一样的
/// 「样本外层、像素内层」顺序——每个像素都是按 `sample_index = 0, 1, 2, …` 依次累加，
/// 分片只改变「哪些像素由谁算」，不改变任何一个像素的加法序列。
///
/// 这是 CPU 参考实现里唯一一处「为了快而不够朴素」的代码；教学时请先读单线程版。
pub fn render_reference_parallel(
    scene: &Scene,
    width: u32,
    height: u32,
    samples: u32,
    seed: u32,
) -> Vec<Vec3> {
    render_slots(scene, width, height, samples, seed, true)
        .into_iter()
        .map(|pixel| pixel.raw_mean(samples))
        .collect()
}

/// 与屏幕显示口径一致的 CPU 参考图（线性空间、尚未做 EV / 色调映射 / 伽马）。
///
/// 只有经典 smallpt 场景会先对每个 2×2 子像素的均值 clamp 到 `[0, 1]`，再按路径数
/// 加权平均；显式与 smallpaint 模式没有子像素槽，结果与 [`render_reference`] 相同。
/// 这个区分很重要：如果先对整像素均值 clamp，Reinhard / ACES 的输入会被悄悄截掉，
/// 与 GPU `present`（先 tone map、最后 clamp）不一致。CPU 参考快照与 16 位 PNG / HDR
/// 导出都使用这个口径，才能和 GPU 显示纹理走同一条曲线。
pub fn render_reference_display(
    scene: &Scene,
    width: u32,
    height: u32,
    samples: u32,
    seed: u32,
) -> Vec<Vec3> {
    render_slots(scene, width, height, samples, seed, false)
        .into_iter()
        .map(|pixel| {
            if scene.tracing_mode == TracingMode::ClassicSmallpt {
                pixel.display_linear_mean()
            } else {
                pixel.raw_mean(samples)
            }
        })
        .collect()
}

/// [`render_reference_display`] 的多线程版；与单线程版逐位相同。
pub fn render_reference_parallel_display(
    scene: &Scene,
    width: u32,
    height: u32,
    samples: u32,
    seed: u32,
) -> Vec<Vec3> {
    render_slots(scene, width, height, samples, seed, true)
        .into_iter()
        .map(|pixel| {
            if scene.tracing_mode == TracingMode::ClassicSmallpt {
                pixel.display_linear_mean()
            } else {
                pixel.raw_mean(samples)
            }
        })
        .collect()
}

/// 单线程 / 按行并行共用的子像素槽累积核心。
fn render_slots(
    scene: &Scene,
    width: u32,
    height: u32,
    samples: u32,
    seed: u32,
    parallel: bool,
) -> Vec<PixelSlots> {
    let basis = reference_basis(scene, width, height, samples);
    let pixel_count = (width as usize) * (height as usize);
    let mut accumulation = vec![PixelSlots::default(); pixel_count];

    let workers = if parallel {
        thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get)
            .min(height as usize)
    } else {
        1
    };
    if workers <= 1 {
        // 先样本、后像素的循环顺序与 GPU「每次 dispatch 处理一个样本索引」一致。
        render_rows(scene, &basis, seed, samples, width, 0, &mut accumulation);
        return accumulation;
    }

    // 按行切块：每块 rows_per_chunk 行；最后一块可能更少，chunks_mut 会处理。
    let rows_per_chunk = (height as usize).div_ceil(workers);
    let pixels_per_chunk = rows_per_chunk * width as usize;
    thread::scope(|scope| {
        for (chunk_index, out) in accumulation.chunks_mut(pixels_per_chunk).enumerate() {
            let y_start = chunk_index * rows_per_chunk;
            scope.spawn(move || {
                render_rows(scene, &basis, seed, samples, width, y_start, out);
            });
        }
    });
    accumulation
}

/// 公共的参数校验与相机基向量。
fn reference_basis(scene: &Scene, width: u32, height: u32, samples: u32) -> CameraBasis {
    assert!(width > 0 && height > 0, "渲染分辨率必须大于 0");
    assert!(samples > 0, "至少需要 1 个样本");
    scene.camera.basis(width, height)
}

/// 把 `out` 当作从第 `y_start` 行起的若干整行像素，按「样本外层、像素内层」的顺序累加。
///
/// 单线程版传整张图（`y_start = 0`）；并行版给每个线程一块连续的行。
fn render_rows(
    scene: &Scene,
    basis: &CameraBasis,
    seed: u32,
    samples: u32,
    width: u32,
    y_start: usize,
    out: &mut [PixelSlots],
) {
    for sample_index in 0..samples {
        let slot = sample_slot(scene.tracing_mode, sample_index);
        for (row_offset, row) in out.chunks_mut(width as usize).enumerate() {
            let y = (y_start + row_offset) as u32;
            for (x, pixel) in row.iter_mut().enumerate() {
                let color = sample_pixel_radiance(scene, basis, seed, sample_index, x as u32, y);
                pixel.add_sample(slot, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::scene::library::default_scene;
    use crate::scene::{Quad, Sphere};

    fn assert_near(actual: f32, expected: f32, tolerance: f32) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "实际 {actual}，期望 {expected}（容差 {tolerance}）"
        );
    }

    fn unit_sphere(center: Vec3) -> Sphere {
        Sphere::new(center, 1.0, Vec3::ONE, Material::Diffuse)
    }

    #[test]
    fn sphere_intersection_returns_the_near_positive_root() {
        let sphere = unit_sphere(Vec3::ZERO);

        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_sphere(&sphere, &ray), Some(4.0));

        // 斜着擦到球面：交点距离 = 5 - sqrt(1 - 0.5²)。
        let ray = Ray::new(Vec3::new(0.5, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let t = intersect_sphere(&sphere, &ray).unwrap();
        assert_near(t, 5.0 - 0.75_f32.sqrt(), 1.0e-4);

        // 射线在球内：近根为负，应取远根（从内部射出的那一个）。
        let ray = Ray::new(Vec3::ZERO, Vec3::X);
        assert_eq!(intersect_sphere(&sphere, &ray), Some(1.0));
    }

    #[test]
    fn sphere_intersection_rejects_misses_and_rays_pointing_away() {
        let sphere = unit_sphere(Vec3::ZERO);

        let miss = Ray::new(Vec3::new(2.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_sphere(&sphere, &miss), None);

        let away = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::Z);
        assert_eq!(intersect_sphere(&sphere, &away), None);

        // 起点非常靠近表面但还没有超过 EPSILON 时，近根应被忽略；
        // 若远根也无效（从球外背向），返回 None。
        let barely_outside = Ray::new(Vec3::new(0.0, 0.0, 1.005), Vec3::Z);
        assert_eq!(intersect_sphere(&sphere, &barely_outside), None);
    }

    #[test]
    fn sphere_intersection_keeps_hit_points_on_the_surface_when_direction_is_not_exactly_unit() {
        // normalize() 之后 f32 方向的平方长度仍可能是 0.9999999；若把方向当严格单位向量，
        // 远处的掠射交点会陷进球面 0.006，下一条弹射射线就会立即再次命中同一颗球。
        let direction = Vec3::new(1.0, 2.0, 3.0).normalize();
        assert_ne!(
            direction.length_sq(),
            1.0,
            "这个回归样本必须保留 normalize 的 1 ulp 误差，否则测试失去意义"
        );
        let sphere = Sphere::new(direction * 1000.0, 10.0, Vec3::ONE, Material::Diffuse);
        let ray = Ray::new(Vec3::ZERO, direction);

        // 旧的单位方向公式确实会让同一个样本偏出球面。
        let b = sphere.center.dot(direction);
        let old_t = b - (b * b - sphere.center.length_sq() + 100.0).sqrt();
        let old_radial_error = (ray.at(old_t) - sphere.center).length() - sphere.radius;
        assert!(
            old_radial_error < -5.0e-3,
            "旧公式应把交点陷进球面：实际径向误差 {old_radial_error}"
        );

        for (label, t) in [
            ("f32", intersect_sphere(&sphere, &ray)),
            ("Df", intersect_sphere_precise(&sphere, &ray)),
        ] {
            let t = t.unwrap_or_else(|| panic!("{label} 求交不应漏掉这个可见球"));
            let radial_error = (ray.at(t) - sphere.center).length() - sphere.radius;
            assert!(
                radial_error.abs() < 5.0e-4,
                "{label} 求交的交点应落回球面：径向误差 {radial_error}"
            );
        }
    }

    #[test]
    fn scene_intersection_picks_the_closest_sphere() {
        let scene = Scene::new(
            default_scene().load().camera,
            vec![
                unit_sphere(Vec3::ZERO),
                unit_sphere(Vec3::new(0.0, 0.0, 2.0)),
            ],
        );
        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let hit = intersect_scene(&scene, &ray).unwrap();
        assert_eq!(hit.index, 1, "应先撞到更靠近相机的 z=2 球");
        assert_eq!(hit.t, 2.0);
    }

    #[test]
    fn equal_distance_ties_follow_original_reverse_iteration() {
        // 两个完全重叠的球：原版从后往前遍历并用严格小于，所以选下标更大的那个。
        let scene = Scene::new(
            default_scene().load().camera,
            vec![unit_sphere(Vec3::ZERO), unit_sphere(Vec3::ZERO)],
        );
        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_scene(&scene, &ray).unwrap().index, 1);
    }

    fn unit_quad_z0() -> Quad {
        // z=0 上的 2×2 正方形，覆盖 x、y ∈ [-1, 1]，法线 +Z。
        Quad::new(
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::ONE,
            Material::Diffuse,
        )
    }

    #[test]
    fn quad_intersection_is_bounded_two_sided_and_rejects_misses() {
        let quad = unit_quad_z0();
        assert_eq!(quad.area(), 4.0);
        assert_eq!(quad.normal(), Vec3::Z);

        // 正面垂直命中。
        let front = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_quad(&quad, &front), Some(5.0));
        // 背面同样命中（双面平面）。
        let back = Ray::new(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0));
        assert_eq!(intersect_quad(&quad, &back), Some(5.0));
        // 擦到边界也算命中。
        let edge = Ray::new(Vec3::new(1.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_quad(&quad, &edge), Some(5.0));
        // 平面内但超出有限边界：不算命中。
        let outside = Ray::new(Vec3::new(1.5, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_quad(&quad, &outside), None);
        // 与平面平行：不算命中。
        let parallel = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::X);
        assert_eq!(intersect_quad(&quad, &parallel), None);
        // 交点在 EPSILON 之内：按显式语义忽略。
        let too_close = Ray::new(Vec3::new(0.0, 0.0, 0.005), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(intersect_quad(&quad, &too_close), None);
    }

    #[test]
    fn scene_intersection_uses_unified_ids_for_spheres_and_quads() {
        let sphere = unit_sphere(Vec3::ZERO);
        let mut scene = Scene::new(default_scene().load().camera, vec![sphere]);
        let mut quad = unit_quad_z0();
        // 把 Quad 放在 z=2，让它比 z=0 的单位球更靠近相机（z=5）。
        quad.origin.z = 2.0;
        scene.quads.push(quad);

        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let hit = intersect_scene(&scene, &ray).unwrap();
        assert_eq!(hit.t, 3.0);
        assert_eq!(hit.index, 1, "Quad 的统一图元下标 = 球数 + Quad 下标");
        let precise = intersect_scene_precise(&scene, &ray).unwrap();
        assert_eq!((precise.index, precise.t), (1, 3.0));
        // 反过来把球放得离相机更近，命中的仍是统一图元下标 0。
        scene.quads[0].origin.z = -2.0;
        let hit = intersect_scene(&scene, &ray).unwrap();
        assert_eq!(hit.index, 0);
        assert_eq!(hit.t, 4.0);
    }

    #[test]
    fn quad_blocks_shadow_rays_and_emits_via_area_sampling() {
        let mut scene = Scene::new(default_scene().load().camera, Vec::new());
        scene.quads.push(unit_quad_z0());
        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert!(is_occluded(&scene, &ray, 6.0));
        assert!(!is_occluded(&scene, &ray, 4.0));

        // 一块朝下的 1×1 发光 Quad，位于 y=1；下面原点处的法线朝上。
        let mut light_quad = Quad::new(
            Vec3::new(-0.5, 1.0, -0.5),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::ZERO,
            Material::Diffuse,
        );
        light_quad.emission = Vec3::splat(10.0);
        let mut lighting_scene = Scene::new(default_scene().load().camera, Vec::new());
        lighting_scene.quads.push(light_quad);

        let seed = 1234;
        let mut rng = Rng::new(seed);
        let sampled = sample_lights(&lighting_scene, Vec3::ZERO, Vec3::Y, &mut rng);
        // 用同一颗种子重新掷出 (s, t)，按文档里的解析公式独立计算期望值。
        let mut expected_rng = Rng::new(seed);
        let s = expected_rng.next_f32();
        let t = expected_rng.next_f32();
        let dx = (s - 0.5) as f64;
        let dy = 1.0;
        let dz = (t - 0.5) as f64;
        let distance_sq = dx * dx + dy * dy + dz * dz;
        let wi_wo = dy * dy / distance_sq;
        let expected = 10.0 * wi_wo / distance_sq;
        assert_near(sampled.x, expected as f32, 1.0e-4);
        assert_eq!(sampled.x, sampled.y);
        assert_eq!(sampled.y, sampled.z);
    }

    /// 独立的 f64 参考：用与 [`intersect_sphere`] 相同的几何约定求最近正根。
    fn intersect_in_f64(sphere: &Sphere, ray: &Ray) -> f64 {
        let (ox, oy, oz) = (
            f64::from(sphere.center.x) - f64::from(ray.origin.x),
            f64::from(sphere.center.y) - f64::from(ray.origin.y),
            f64::from(sphere.center.z) - f64::from(ray.origin.z),
        );
        let (dx, dy, dz) = (
            f64::from(ray.direction.x),
            f64::from(ray.direction.y),
            f64::from(ray.direction.z),
        );
        let b = ox * dx + oy * dy + oz * dz;
        let a = dx * dx + dy * dy + dz * dz;
        let radius = f64::from(sphere.radius);
        let c = ox * ox + oy * oy + oz * oz - radius * radius;
        let discriminant = b * b - a * c;
        assert!(discriminant >= 0.0);
        let root = discriminant.sqrt();
        let near = (b - root) / a;
        if near > f64::from(EPSILON) {
            near
        } else {
            let far = (b + root) / a;
            assert!(far > f64::from(EPSILON));
            far
        }
    }

    #[test]
    fn precise_classic_intersection_repairs_huge_sphere_cancellation() {
        // sky 的 grnd 是半径 100000 的巨型球。这条像素 (80,366) 的中心射线在
        // 地平线附近掠过它：朴素 f32 判别式三个 ~1e10 的项相减后只剩 8.9e4，
        // 交点距离的 f64 参考为 2816.2294，f32 朴素公式得到 2814.4236（偏约
        // 0.064%），float-float 得到 2816.2295。float-float 结果应回到 f64。
        let scene = crate::scene::library::find_builtin("sky")
            .expect("sky 应存在")
            .load();
        let basis = scene.camera.basis(1024, 768);
        let ray = basis.ray(80, 366, 0.0, 0.0);
        let ground = &scene.spheres[3];
        assert_eq!(ground.radius, 100_000.0);

        let expected = intersect_in_f64(ground, &ray);
        let naive = f64::from(intersect_sphere(ground, &ray).unwrap());
        let precise = f64::from(intersect_sphere_precise(ground, &ray).unwrap());
        eprintln!("[precision] f64={expected:.4}, f32={naive:.4}, Df={precise:.4}");

        assert!(
            (naive - expected).abs() / expected > 5.0e-4,
            "这个回归样本必须确实让朴素 f32 求交出现可观误差，否则测试失去意义"
        );
        assert!(
            (precise - expected).abs() / expected < 2.0e-6,
            "float-float 求交应贴近 f64 参考值：期望 {expected}，实际 {precise}"
        );
        assert_eq!(
            intersect_scene_precise(&scene, &ray).unwrap().index,
            intersect_scene(&scene, &ray).unwrap().index,
            "精度修复不能改变最近命中球的选择"
        );
    }

    #[test]
    fn precise_classic_intersection_keeps_smallpt_walls_on_the_surface() {
        // 这些 960×720 像素在 smallpt_cornell 里命中半径 1e5 的墙球。旧公式在
        // Df 判别式之后又用 f32 算 (b-√D)/a：两个 ~1e5 的数相消，t 会偏 0.008，
        // 让后续漫反射弹射再次命中同一球，形成“牛顿环”。稳定根应贴近 f64。
        let scene = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let basis = scene.camera.basis(960, 720);
        for (x, y) in [(342_u32, 162_u32), (615, 165), (666, 219)] {
            let ray = basis.ray(x, y, 0.0, 0.0);
            let hit = intersect_scene_precise(&scene, &ray).unwrap();
            let sphere = &scene.spheres[hit.index];
            assert_eq!(sphere.radius, 100_000.0, "样本应命中 smallpt 的巨型墙球");
            let expected = intersect_in_f64(sphere, &ray);
            let delta = (f64::from(hit.t) - expected).abs();
            assert!(
                delta < 1.0e-4,
                "像素 ({x},{y}) 的巨型墙球交点 t 仍偏差 {delta}（实际 {}，参考 {expected}）",
                hit.t
            );
        }
    }

    #[test]
    fn classic_epsilon_keeps_the_ceiling_seam_closed_without_self_hits() {
        // 显式模式保留 0.01；经典 smallpt 原版的 1e-4 允许命中 0.005 外的真实表面。
        let sphere = unit_sphere(Vec3::ZERO);
        let near_inside = Ray::new(Vec3::new(0.0, 0.0, 0.995), Vec3::Z);
        assert_eq!(intersect_sphere(&sphere, &near_inside), None);
        let t = intersect_sphere_precise(&sphere, &near_inside).unwrap();
        assert_near(t, 0.005, 1.0e-5);

        // 同一条“上一颗球”的射线在带保护的经典求交里仍按 0.01 当自交拒绝。
        let guarded_scene = Scene::new(default_scene().load().camera, vec![sphere]);
        assert!(intersect_scene_precise(&guarded_scene, &near_inside).is_some());
        assert!(
            intersect_scene_precise_guarded(&guarded_scene, &near_inside, Some(0)).is_none(),
            "上一颗球必须继续用 0.01 挡自交，否则巨型球在 f32 命中点附近会出现环纹"
        );

        // 960×720 的 (500,159) 接缝像素中，样本 27 的背墙命中点距天花板约 0.0046。
        // 它比 0.01 近，但下一颗球是天花板而不是背墙自己：经典阈值必须让它正常命中，
        // 否则漫反射射线会穿出房间、撞到室外灯球，重演天花板接缝的白线。
        let scene = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let wall_point = Vec3::new(54.28588, 81.563354, 0.008392334);
        let light_point = Vec3::new(54.172703, 86.296005, 4.677196);
        let seam_ray = Ray::new(wall_point, (light_point - wall_point).normalize());
        let hit = intersect_scene_precise_guarded(&scene, &seam_ray, Some(2))
            .expect("接缝射线应命中天花板");
        assert_eq!(hit.index, 5, "接缝射线应从背墙命中天花板，而不是穿透到灯球");
        assert!(
            hit.t > CLASSIC_EPSILON && hit.t < EPSILON,
            "这个回归样本应落在 1e-4 与 0.01 之间，实际 t={}",
            hit.t
        );
    }

    #[test]
    fn classic_subpixels_clamp_their_means_before_averaging() {
        // 槽 0 有两个 9.0 的样本（均值 9 → clamp 到 1），槽 2 有一个 0.25 的样本。
        // 原版语义：按路径数加权平均 clamp 后的子像素均值 = (2×1 + 0.25) / 3。
        // 若把整像素线性平均 (18.25/3≈6.08) 后只 clamp 一次，结果会直接变成 1。
        let mut pixel = PixelSlots::default();
        pixel.add_sample(0, Vec3::splat(9.0));
        pixel.add_sample(0, Vec3::splat(9.0));
        pixel.add_sample(2, Vec3::splat(0.25));
        let display = pixel.display_linear_mean();
        assert_near(display.x, 0.75, 1.0e-6);
        assert_near(display.y, 0.75, 1.0e-6);
        assert_near(display.z, 0.75, 1.0e-6);
        let raw = pixel.raw_mean(3);
        assert_near(raw.x, 18.25 / 3.0, 1.0e-5);
        assert_near(raw.clamp(0.0, 1.0).x, 1.0, 1.0e-6);
    }

    #[test]
    fn display_reference_does_not_preclamp_non_classic_modes() {
        // 非经典模式没有 2×2 子像素槽：显示口径必须与 raw_mean 相同，保留 >1 的值，
        // 让后续 Reinhard / ACES 收到和 GPU present 一样的输入。
        for scene in [
            default_scene().load(),
            crate::scene::library::find_builtin("smallpaint")
                .unwrap()
                .load(),
        ] {
            let (width, height, samples, seed) = (32_u32, 24_u32, 2_u32, 42_u32);
            let raw = render_reference(&scene, width, height, samples, seed);
            let display = render_reference_display(&scene, width, height, samples, seed);
            assert_eq!(
                raw, display,
                "{:?} 模式不应在 tone map 前把均值 clamp 到 [0,1]",
                scene.tracing_mode
            );
            assert!(
                raw.iter().any(|color| color.max_component() > 1.0),
                "{:?} 的测试样本应包含 >1 的亮度，否则验证不到预 clamp",
                scene.tracing_mode
            );
        }
    }

    #[test]
    fn classic_sampling_cycles_four_subpixel_slots_and_keeps_explicit_jitter_unchanged() {
        for sample_index in 0..12_u32 {
            assert_eq!(
                sample_slot(TracingMode::ClassicSmallpt, sample_index),
                sample_index as usize % CLASSIC_SUBPIXEL_COUNT
            );
            assert_eq!(classic_subpixel(sample_index), sample_index & 3);
            assert_eq!(sample_slot(TracingMode::ExplicitLights, sample_index), 0);
        }

        // 经典模式的第 0 个样本固定落在左上子像素；tent 抖动可越过像素中心一点，
        // 整体范围是 [-0.75, 0.25]，而显式模式仍是原来的 [-0.5, 0.5] 均匀抖动。
        let mut rng = Rng::new(123);
        for sample_index in 0..4_u32 {
            let (jx, jy) = classic_pixel_jitter(sample_index, &mut rng);
            let sx = sample_index & 1;
            let sy = (sample_index >> 1) & 1;
            let x_range = if sx == 0 { -0.75..=0.25 } else { -0.25..=0.75 };
            let y_range = if sy == 0 { -0.75..=0.25 } else { -0.25..=0.75 };
            assert!(x_range.contains(&jx), "jx={jx}");
            assert!(y_range.contains(&jy), "jy={jy}");
        }
    }

    #[test]
    fn double_float_add_and_mul_keep_the_rounding_error() {
        // 1 + 2^-24 在 f32 里会被舍回 1；Df 必须把 2^-24 留在 lo（或等价可恢复）。
        let one = Df::from_f32(1.0);
        let tiny = Df::from_f32(2.0_f32.powi(-24));
        let sum = one.add(tiny);
        assert_eq!(sum.hi, 1.0);
        assert_eq!(sum.lo, 2.0_f32.powi(-24));

        // (1 + 2^-12)^2 的 f32 结果丢掉 2^-23 量级；Df 的 hi+lo 应回到精确值。
        let value = 1.0_f32 + 2.0_f32.powi(-12);
        let squared = Df::from_f32(value).sq();
        let expected = f64::from(value) * f64::from(value);
        let actual = f64::from(squared.hi) + f64::from(squared.lo);
        assert!(
            (actual - expected).abs() < 1.0e-14,
            "Df 平方不精确: {actual} vs {expected}"
        );
    }

    #[test]
    fn occlusion_respects_the_max_distance() {
        let scene = Scene::new(
            default_scene().load().camera,
            vec![unit_sphere(Vec3::new(5.0, 0.0, 0.0))],
        );
        let ray = Ray::new(Vec3::ZERO, Vec3::X);
        assert!(is_occluded(&scene, &ray, 5.0));
        assert!(
            !is_occluded(&scene, &ray, 3.5),
            "交点在 t=4，max_t=3.5 时不应判遮挡"
        );
        assert!(!is_occluded(&scene, &ray, 4.0), "条件是严格小于 max_t");
    }

    #[test]
    fn empty_scene_returns_black() {
        let scene = Scene::new(default_scene().load().camera, Vec::new());
        let mut rng = Rng::new(1);
        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(radiance(&scene, ray, &mut rng), Vec3::ZERO);
    }

    #[test]
    fn camera_ray_hitting_an_emissive_sphere_returns_weighted_emission() {
        let light = Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
            emission: Vec3::new(2.0, 4.0, 6.0),
            color: Vec3::ZERO,
            material: Material::Diffuse,
        };
        let scene = Scene::new(default_scene().load().camera, vec![light]);
        let mut rng = Rng::new(1);

        // 正对球心：命中点法线正对射线，|cos| = 1。
        let ray = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(radiance(&scene, ray, &mut rng), Vec3::new(2.0, 4.0, 6.0));

        // 偏离中心、垂直入射：命中点 z = 0.8，|cos| = 0.8，因此按 0.8 加权。
        let ray = Ray::new(Vec3::new(0.6, 0.0, 5.0), Vec3::new(0.0, 0.0, -1.0));
        let color = radiance(&scene, ray, &mut rng);
        assert_near(color.x, 2.0 * 0.8, 1.0e-4);
        assert_near(color.y, 4.0 * 0.8, 1.0e-4);
        assert_near(color.z, 6.0 * 0.8, 1.0e-4);
    }

    #[test]
    fn direct_light_sampling_contributes_for_a_visible_sphere_light() {
        // 白色漫反射球在原点，上方悬着一颗白色发光球；从正上方看漫反射球顶点。
        let diffuse = unit_sphere(Vec3::ZERO);
        let light = Sphere {
            center: Vec3::new(0.0, 4.0, 0.0),
            radius: 0.5,
            emission: Vec3::splat(10.0),
            color: Vec3::ZERO,
            material: Material::Diffuse,
        };
        let scene = Scene::new(default_scene().load().camera, vec![diffuse, light]);

        let hit_point = Vec3::Y;
        let mut rng = Rng::new(99);
        let samples = 256;
        let mut sum = 0.0;
        for _ in 0..samples {
            let radiance = sample_lights(&scene, hit_point, Vec3::Y, &mut rng);
            assert!(radiance.is_finite());
            assert!(radiance.x >= 0.0 && radiance.y >= 0.0 && radiance.z >= 0.0);
            sum += radiance.x;
        }
        let mean = sum / samples as f32;
        assert!(mean > 0.05, "面向灯光的漫反射点应收到正光照，实际 {mean}");
        assert!(mean < 200.0, "估计值不应离谱：{mean}");
    }

    #[test]
    fn direct_light_sampling_is_zero_when_light_is_blocked() {
        let diffuse = unit_sphere(Vec3::ZERO);
        let blocker = Sphere::new(Vec3::new(0.0, 2.5, 0.0), 1.0, Vec3::ZERO, Material::Diffuse);
        let light = Sphere {
            center: Vec3::new(0.0, 4.0, 0.0),
            radius: 0.5,
            emission: Vec3::splat(10.0),
            color: Vec3::ZERO,
            material: Material::Diffuse,
        };
        let scene = Scene::new(default_scene().load().camera, vec![diffuse, blocker, light]);
        let mut rng = Rng::new(7);
        for _ in 0..64 {
            assert_eq!(
                sample_lights(&scene, Vec3::Y, Vec3::Y, &mut rng),
                Vec3::ZERO
            );
        }
    }

    #[test]
    fn reference_render_of_cornell_is_finite_nonnegative_and_lit() {
        let scene = default_scene().load();
        let width = 32;
        let height = 24;
        let image = render_reference(&scene, width, height, 2, 42);
        assert_eq!(image.len(), (width * height) as usize);

        let mut sum = 0.0_f64;
        let mut bright = 0;
        for color in &image {
            assert!(color.is_finite(), "出现非有限颜色: {color:?}");
            assert!(
                color.x >= 0.0 && color.y >= 0.0 && color.z >= 0.0,
                "颜色为负: {color:?}"
            );
            sum += f64::from(color.max_component());
            if color.max_component() > 0.5 {
                bright += 1;
            }
        }
        let mean = sum / image.len() as f64;
        assert!(mean > 0.01, "康奈尔盒不应是一张近乎全黑的图，均值 {mean}");
        assert!(mean < 5.0, "均值高得离谱，可能能量没有正确归一化: {mean}");
        assert!(bright > 0, "至少应该有一些亮像素（例如灯具）");
    }

    #[test]
    fn reference_render_is_deterministic_for_a_fixed_seed() {
        let scene = default_scene().load();
        let a = render_reference(&scene, 16, 12, 1, 7);
        let b = render_reference(&scene, 16, 12, 1, 7);
        assert_eq!(a, b, "同种子同输入必须得到逐字节相同的结果");
        let c = render_reference(&scene, 16, 12, 1, 8);
        assert_ne!(a, c, "换种子应得到不同的噪声样本");
    }

    #[test]
    fn render_reference_equals_manual_average_of_samples() {
        let scene = default_scene().load();
        let width = 8;
        let height = 6;
        let samples = 2;
        let mean = render_reference(&scene, width, height, samples, 5);
        let basis = scene.camera.basis(width, height);

        for y in 0..height {
            for x in 0..width {
                let mut sum = Vec3::ZERO;
                for sample_index in 0..samples {
                    sum += sample_pixel_radiance(&scene, &basis, 5, sample_index, x, y);
                }
                let expected = sum / samples as f32;
                assert_eq!(mean[(y * width + x) as usize], expected);
            }
        }
    }

    #[test]
    fn parallel_reference_matches_single_threaded_bit_for_bit() {
        let scene = default_scene().load();
        // 37 行是质数，便于覆盖多数线程数下除不尽、最后一块更短的行分片；若线程数
        // 恰为 37 或退回单线程，分块同样应正确。
        let (width, height, samples, seed) = (48_u32, 37_u32, 3_u32, 2026_u32);
        let started = std::time::Instant::now();
        let single = render_reference(&scene, width, height, samples, seed);
        let single_elapsed = started.elapsed();
        let started = std::time::Instant::now();
        let parallel = render_reference_parallel(&scene, width, height, samples, seed);
        eprintln!(
            "[cpu] {width}×{height} × {samples} spp：单线程 {single_elapsed:.2?}，并行 {:.2?}",
            started.elapsed()
        );
        assert_eq!(single, parallel, "并行版必须与单线程版逐位相同");

        // 退化尺寸：单行（直接退回单线程路径）与单像素。
        for (w, h) in [(5_u32, 1_u32), (1_u32, 1_u32), (1_u32, 9_u32)] {
            assert_eq!(
                render_reference(&scene, w, h, 2, 7),
                render_reference_parallel(&scene, w, h, 2, 7),
                "{w}×{h} 应逐位相同"
            );
        }

        // 经典语义（tracer smallpt）走另一条 radiance，也要逐位相同。
        let overlap = crate::scene::library::find_builtin("overlap")
            .unwrap()
            .load();
        assert_eq!(
            render_reference(&overlap, 24, 13, 2, 11),
            render_reference_parallel(&overlap, 24, 13, 2, 11)
        );
    }

    #[test]
    fn glass_and_complex_scenes_render_finite_values() {
        for id in ["caustic", "caustic3", "complex"] {
            let scene = crate::scene::library::find_builtin(id).unwrap().load();
            let image = render_reference(&scene, 12, 9, 1, 2026);
            assert!(
                image.iter().all(|c| c.is_finite()),
                "场景 {id} 出现了 NaN 或无穷大"
            );
            assert!(
                image.iter().any(|c| c.max_component() > 0.0),
                "场景 {id} 全黑"
            );
        }
    }

    #[test]
    fn classic_smallpt_extra_scenes_render_finite_values() {
        for id in [
            "sky",
            "nightsky",
            "island",
            "vista",
            "overlap",
            "wada",
            "wada2",
            "forest",
            "vista_declaration",
            "smallpt_cornell",
        ] {
            let scene = crate::scene::library::find_builtin(id).unwrap().load();
            assert_eq!(
                scene.tracing_mode,
                TracingMode::ClassicSmallpt,
                "场景 {id} 应该使用经典 smallpt 语义"
            );
            let image = render_reference(&scene, 12, 9, 1, 2026);
            assert!(
                image
                    .iter()
                    .all(|c| c.is_finite() && c.x >= 0.0 && c.y >= 0.0 && c.z >= 0.0),
                "经典场景 {id} 出现了 NaN、负值或无穷大"
            );
            assert!(
                image.iter().any(|c| c.max_component() > 0.0),
                "经典场景 {id} 全黑"
            );
        }
    }

    #[test]
    fn classic_mode_emits_after_diffuse_bounce_while_explicit_gates_it() {
        // 灰球在中间，外面包一层内向发光的天空球：
        // 相机 → 灰球漫反射一次 → 打回天空。显式模式因门控/直接光采样跳过内向球而全黑，
        // 经典模式则必须把这层发光（0.5 × 0.25）加进画面。
        let camera = crate::camera::Camera::new(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
        let ball = Sphere::new(Vec3::ZERO, 1.0, Vec3::new(0.5, 0.5, 0.5), Material::Diffuse);
        let sky = Sphere {
            emission: Vec3::new(0.25, 0.25, 0.25),
            ..Sphere::new(Vec3::ZERO, 100.0, Vec3::ZERO, Material::Diffuse)
        };
        let mut scene = Scene::new(camera, vec![ball, sky]);
        let ray = Ray::new(Vec3::new(0.0, 0.0, 3.0), Vec3::new(0.0, 0.0, -1.0));

        scene.tracing_mode = TracingMode::ExplicitLights;
        let explicit = radiance(&scene, ray, &mut Rng::new(7));
        scene.tracing_mode = TracingMode::ClassicSmallpt;
        let classic = radiance(&scene, ray, &mut Rng::new(7));
        assert_eq!(explicit, Vec3::ZERO, "显式模式不应给内向天空球直接光");
        assert_eq!(classic, Vec3::new(0.125, 0.125, 0.125));
    }

    #[test]
    fn classic_mode_depth_cap_stops_glass_tir_trap() {
        // 玻璃球 color=1 时经典模式的俄罗斯轮盘 p=1 永远不会停。相机在球内贴着
        // 上表面沿 +X 射入：入射角约 82°（超过临界角 41.8°），内部发生全内反射，
        // 反射光沿对称弦再次以同一角度命中球面——没有保险丝就会无限循环。
        let glass = Sphere::new(Vec3::ZERO, 10.0, Vec3::ONE, Material::Refractive);
        let mut scene = Scene::new(
            crate::camera::Camera::new(Vec3::new(0.0, 0.0, 9.9), Vec3::new(6.0, 0.0, 9.9)),
            vec![glass],
        );
        scene.tracing_mode = TracingMode::ClassicSmallpt;
        let ray = Ray::new(Vec3::new(0.0, 0.0, 9.9), Vec3::X);
        let hit = intersect_scene_precise(&scene, &ray).expect("射线应命中玻璃球内壁");
        assert_eq!(hit.index, 0);

        let color = radiance(&scene, ray, &mut Rng::new(7));
        assert_eq!(color, Vec3::ZERO, "无发光体时被困路径的累计值仍应为 0");
        assert!(color.is_finite(), "深度上限必须把全内反射陷阱截断");
    }

    #[test]
    fn classic_glass_sampling_does_not_reintroduce_fireflies() {
        // overlap 的镜面球 + 玻璃球 + 内部灯会让同一路径穿过玻璃几十次。若经典模式仍用
        // P = 0.25 + 0.5·Re，近法线透射权重 1.315 会反复相乘；这个采样点在旧实现下
        // （seed 2026、20_000 样本）的标准差约 1.2495、最大 luma 41.84。
        // 改成真实菲涅耳率 F 选分支、权重 1 后实测 mean=0.1590、sd=0.6552、max=5.363。
        let scene = crate::scene::library::find_builtin("overlap")
            .expect("overlap 应存在")
            .load();
        let (width, height) = (128_u32, 96_u32);
        let basis = scene.camera.basis(width, height);
        let (x, y) = (width / 4, height / 4);
        let sample_count = 20_000_u32;
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut maximum = 0.0_f64;
        for sample_index in 0..sample_count {
            let color = sample_pixel_radiance(&scene, &basis, 2026, sample_index, x, y);
            let luma = 0.2126 * f64::from(color.x)
                + 0.7152 * f64::from(color.y)
                + 0.0722 * f64::from(color.z);
            sum += luma;
            sum_sq += luma * luma;
            maximum = maximum.max(luma);
        }
        let count = f64::from(sample_count);
        let mean = sum / count;
        let standard_deviation = (sum_sq / count - mean * mean).max(0.0).sqrt();
        eprintln!(
            "[overlap firefly regression] mean={mean:.4} sd={standard_deviation:.4} max={maximum:.3}"
        );
        assert!(
            mean > 0.1,
            "该采样点应确实看到经玻璃到达的灯光，实际均值 {mean}"
        );
        assert!(
            standard_deviation < 0.9,
            "玻璃分支采样方差过高，可能又用了会放大透射权重的概率公式：sd={standard_deviation}"
        );
        assert!(
            maximum < 8.0,
            "玻璃/镜面往返路径再次产生巨大样本（萤火虫）：max={maximum}"
        );
    }

    #[test]
    fn smallpaint_naive_sphere_intersection_creates_false_hits_for_non_unit_rays() {
        // 半径 1e-4 的点光源在 (0,0,-5)。方向与 -Z 夹角约 8.1°，几何上离球心
        // 还有约 0.7 的距离；原版假设 |d|=1 的二次方程却会因为把方向放大 1.05 倍
        // 而得到正判别式 → 假命中。这正是点光源能贡献大片亮斑的原因。
        let light = Sphere::new(
            Vec3::new(0.0, 0.0, -5.0),
            0.0001,
            Vec3::ONE,
            Material::Diffuse,
        );
        let cos_theta = 0.99_f32;
        let sin_theta = (1.0 - cos_theta * cos_theta).sqrt();
        let unit = Vec3::new(sin_theta, 0.0, -cos_theta);

        let unit_ray = Ray::new(Vec3::ZERO, unit);
        assert!(intersect_sphere(&light, &unit_ray).is_none());
        assert!(smallpaint_intersect_sphere(&light, &unit_ray).is_none());

        let non_unit_ray = Ray::new(Vec3::ZERO, unit * 1.05);
        assert!(
            intersect_sphere(&light, &non_unit_ray).is_none(),
            "把 a=d·d 算进去后，这是一条几何上不命中的射线"
        );
        assert!(
            smallpaint_intersect_sphere(&light, &non_unit_ray).is_some(),
            "smallpaint 的单位方向假设应把这条射线误判为命中点光源"
        );
    }

    #[test]
    fn smallpaint_giant_room_spheres_keep_original_plane_semantics() {
        // 背墙：原来 smallpaint 的 Plane(5.5,(0,0,1)) 即 z=-5.5。
        // 巨型球 c=(0,0,-10005.5), r=10000 的切平面是 z=-5.5。
        let back_wall = Sphere::new(
            Vec3::new(0.0, 0.0, -10005.5),
            10000.0,
            Vec3::ONE,
            Material::Diffuse,
        );
        for direction in [
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(0.1, 0.2, -1.0),
            Vec3::new(0.3, -0.4, -3.0), // 非单位方向（小画家 bug 之后的方向）
        ] {
            let ray = Ray::new(Vec3::ZERO, direction);
            let t = smallpaint_intersect_plane(&back_wall, &ray).expect("应命中背墙平面");
            let point = ray.at(t);
            assert!(
                (point.z + 5.5).abs() < 1.0e-5,
                "平面应始终是 z=-5.5: {point:?}"
            );
            assert!(t > 0.0);
        }
        assert!(smallpaint_intersect_plane(&back_wall, &Ray::new(Vec3::ZERO, Vec3::Z)).is_none());
        assert!(
            smallpaint_intersect_plane(&back_wall, &Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)))
                .is_none()
        );
    }

    #[test]
    fn smallpaint_builtin_scene_renders_lit_finite_values() {
        let scene = crate::scene::library::find_builtin("smallpaint")
            .expect("smallpaint 应存在")
            .load();
        assert_eq!(scene.tracing_mode, TracingMode::SmallpaintPainterly);
        assert_eq!(scene.spheres[9].radius, 0.0001, "点光源半径应忠于原版");
        let image = render_reference(&scene, 32, 24, 2, 2026);
        let mut sum = 0.0_f64;
        for color in &image {
            assert!(color.is_finite(), "smallpaint 渲染出现非有限值: {color:?}");
            sum += f64::from(color.x + color.y + color.z) / 3.0;
        }
        let mean = sum / image.len() as f64;
        eprintln!("[smallpaint cpu] mean={mean:.4}");
        assert!(
            mean > 0.1,
            "smallpaint 场景不应全黑（假命中让点光源亮起来），均值 {mean}"
        );
        assert!(mean < 2.0, "smallpaint 均值高得离谱，可能权重发散: {mean}");
    }

    #[test]
    fn smallpaint_compat_mode_on_cornell_is_lit_after_scale_fit() {
        let mut scene = default_scene().load();
        assert!(!scene.smallpaint_native, "cornell 是普通 smallpt 场景");
        assert_eq!(scene.smallpaint_compat_scale, 1.0);
        scene.tracing_mode = TracingMode::SmallpaintPainterly;
        let (width, height, samples, seed) = (48_u32, 36_u32, 2_u32, 2026_u32);

        // 普通 smallpt 的 0–1 数值进入 smallpaint 兼容语义后，未标定时通常亮一个量级
        // 左右（不再除以 255）；界面会用同一种预采样求一个倍率，让均值落到目标亮度。
        let raw = render_reference(&scene, width, height, samples, seed);
        assert!(
            raw.iter()
                .all(|c| c.is_finite() && c.x >= 0.0 && c.y >= 0.0 && c.z >= 0.0),
            "兼容模式不应产生 NaN/负权重"
        );
        let mean_raw = raw.iter().map(|c| (c.x + c.y + c.z) / 3.0).sum::<f32>() / raw.len() as f32;
        let target = 0.45_f32.powf(2.2);
        scene.smallpaint_compat_scale = target / mean_raw;

        let fitted = render_reference(&scene, width, height, samples, seed);
        assert!(fitted.iter().all(|c| c.is_finite()));
        let mean_fitted =
            fitted.iter().map(|c| (c.x + c.y + c.z) / 3.0).sum::<f32>() / fitted.len() as f32;
        assert!(
            (mean_fitted - target).abs() < 1.0e-4,
            "兼容模式亮度倍率应把均值对齐到 {target}，实际 {mean_fitted}"
        );
        assert!(
            mean_raw > 1.0,
            "这个回归场景应能体现普通 smallpt 数值用原版 ÷255 会偏暗（raw mean={mean_raw}）"
        );
    }

    #[test]
    fn smallpaint_compat_all_other_builtin_scenes_are_lit_after_scale_fit() {
        let (width, height, samples, seed) = (24_u32, 18_u32, 1_u32, 2026_u32);
        let target = 0.45_f32.powf(2.2);
        for entry in crate::scene::BUILTIN_SCENES {
            if entry.id == "smallpaint" {
                continue;
            }
            let mut scene = entry.load();
            assert!(!scene.smallpaint_native, "{} 不是原生 smallpaint", entry.id);
            scene.tracing_mode = TracingMode::SmallpaintPainterly;
            let raw = render_reference(&scene, width, height, samples, seed);
            let raw_mean =
                raw.iter().map(|c| (c.x + c.y + c.z) / 3.0).sum::<f32>() / raw.len() as f32;
            assert!(
                raw_mean.is_finite() && raw_mean > 0.0,
                "{} 在兼容模式下预采样全黑或非有限",
                entry.id
            );
            scene.smallpaint_compat_scale = target / raw_mean;
            let fitted = render_reference(&scene, width, height, samples, seed);
            assert!(
                fitted.iter().all(|c| c.is_finite()),
                "{} 在兼容模式下出现非有限值",
                entry.id
            );
            let fitted_mean =
                fitted.iter().map(|c| (c.x + c.y + c.z) / 3.0).sum::<f32>() / fitted.len() as f32;
            assert!(
                (fitted_mean - target).abs() < 1.0e-4,
                "{} 的兼容模式倍率没有把均值对齐到 {target}：{fitted_mean}",
                entry.id
            );
        }
    }

    #[test]
    fn smallpaint_path_consumes_only_one_random_word_for_its_halton_offset() {
        let scene = crate::scene::library::find_builtin("smallpaint")
            .unwrap()
            .load();
        let ray = Ray::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0));
        let mut actual = Rng::new(99);
        let mut expected = Rng::new(99);
        let _ = expected.next_u32(); // radiance_smallpaint_painterly 只抽这一个起始下标
        let _ = radiance(&scene, ray, &mut actual);
        assert_eq!(
            actual.next_u32(),
            expected.next_u32(),
            "路径内必须只消耗一次随机字，其余全由 Halton 下标决定"
        );
    }
}
