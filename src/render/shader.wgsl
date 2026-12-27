// SmallptGPU-RS 的 WGSL 计算着色器。
//
// 这份文件与 src/render/cpu.rs 是同一套算法的两种写法：
//   - `accumulate` 入口：每个像素的每个线程，循环执行若干次完整的路径追踪采样，
//     把估计值累加进 accumulation 缓冲（xyz = 总辐射亮度，w = 已采样次数）。
//   - `present` 入口：把累积结果除以样本数、进行曝光/色调映射/伽马编码，
//     写进显示纹理（RGBA8 / 非 sRGB，写入的已经是编码后的颜色）。
//
// 主机端在 src/render/gpu.rs。两边的结构体布局、随机数调用顺序都必须严格一致，
// 否则 gpu.rs 里 `gpu_and_cpu_agree_*` 的 CPU/GPU 对照测试就会失败。

// ============================================================================
// 常量与数据布局
// ============================================================================

const PI: f32 = 3.14159265358979323846;
const EPSILON: f32 = 0.01; // 与原版相同的最近交点下限
const CLASSIC_EPSILON: f32 = 0.0001; // 原版 smallpt.cpp 的 eps：接缝处不能用 0.01
const CLASSIC_MAX_DEPTH: u32 = 1024u; // 经典语义的保险丝深度上限（见 cpu.rs 注释）
const MAX_DEPTH: u32 = 6u; // depth = 0..=6，共 7 次表面命中
const GLASS_IOR: f32 = 1.5;
const SMALLPAINT_MAX_HITS: u32 = 20u;
const SMALLPAINT_IOR: f32 = 1.9;
const SMALLPAINT_EPSILON: f32 = 0.0001;
const SMALLPAINT_PLANE_RADIUS: f32 = 1000.0;
const SMALLPAINT_EMISSION_SCALE: f32 = 2.0;
const SMALLPAINT_DIFFUSE_SCALE: f32 = 0.1;
const SMALLPAINT_DISPLAY_DIVISOR: f32 = 255.0;

// 与 Rust 里的 GpuSphere 一一对应，共 48 字节。
// 注意 vec3<f32> 在 uniform/storage 里的对齐是 16 字节，所以每个 vec3 后面的
// 标量刚好填满对齐空位，结构体没有隐藏的额外填充。
struct GpuSphere {
    center: vec3<f32>, // offset 0
    radius: f32,       // offset 12
    emission: vec3<f32>, // offset 16
    material: u32,     // offset 28：0 DIFF，1 SPEC，2 REFR
    color: vec3<f32>,  // offset 32
    _pad: f32,         // offset 44
};

// 有限面积平行四边形，与 Rust 的 GpuQuad 一一对应，共 80 字节。
// P(s,t) = origin + s*edge_u + t*edge_v, s,t ∈ [0,1]；法线 = normalize(edge_u × edge_v)。
struct GpuQuad {
    origin: vec3<f32>,   // offset 0
    _pad0: f32,          // offset 12
    edge_u: vec3<f32>,   // offset 16
    material: u32,       // offset 28：0 DIFF，1 SPEC
    edge_v: vec3<f32>,   // offset 32
    _pad1: f32,          // offset 44
    emission: vec3<f32>, // offset 48
    _pad2: f32,          // offset 60
    color: vec3<f32>,    // offset 64
    _pad3: f32,          // offset 76
};

// 与 Rust 的 GpuCamera 对应，4 个 vec4 = 64 字节。
// origin.w 是相机射线起点前移距离（通常 0.1；extraScenes 用 140）。
// right / up 已经由 CPU 按「原版成像平面公式」缩放好：
//   right 的长度 = fov_radians * width / height
//   up 的长度    = fov_radians
struct GpuCamera {
    origin: vec4<f32>,  // xyz = 相机位置
    forward: vec4<f32>, // xyz = 单位前向
    right: vec4<f32>,   // xyz = 已缩放右向量
    up: vec4<f32>,      // xyz = 已缩放上向量
};

// 与 Rust 的 GpuGlobals 对应，共 64 字节（vec4 对齐）。
struct Globals {
    size: vec2<u32>,       // offset 0：width, height
    sphere_count: u32,     // offset 8
    sample_index: u32,     // offset 12：本次批处理的第一个样本编号（从 0 开始）
    seed: u32,             // offset 16
    samples_to_add: u32,   // offset 20：本次每个像素新增的样本数；present 时不使用
    tone_map: u32,         // offset 24：0 Clamp / 1 Reinhard / 2 ACES
    exposure_ev: f32,      // offset 28：曝光，单位 EV
    gamma: f32,            // offset 32：伽马值
    tracing_mode: u32,     // offset 36：0 SmallptGPU 显式光采样 / 1 原版 smallpt / 2 smallpaint
    light_count: u32,      // offset 40：light_indices 里的条目数（发光图元个数）
    smallpaint_native: u32, // offset 44：1 = 原版 smallpaint 原生规则，0 = 通用兼容
    smallpaint_compat_scale: f32, // offset 48：通用模式的亮度倍率（原生模式不用）
    quad_count: u32,       // offset 52：逻辑 Quad 数量
    _pad4: u32,            // offset 56：对齐留白，主机写 0
    _pad5: u32,            // offset 60：对齐留白，主机写 0
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> camera: GpuCamera;
@group(0) @binding(2) var<storage, read> spheres: array<GpuSphere>;
@group(0) @binding(3) var<storage, read_write> accumulation: array<vec4<f32>>;
@group(0) @binding(4) var display_texture: texture_storage_2d<rgba8unorm, write>;
// 发光图元的统一图元下标，按升序排列（主机端上传场景时算好）：先球体，再 Quad。
// 直接光采样只需遍历这些下标，不必每条漫反射弹射都扫一遍全部几何找灯。
@group(0) @binding(5) var<storage, read> light_indices: array<u32>;
// 一个只读存储槽，主机创建后始终写 0；经典模式在每个路径开头把它读入 df_zero。
@group(0) @binding(6) var<storage, read> df_zero_source: array<u32>;
// 有限面积平行四边形（存储缓冲至少有一个占位元素）。
@group(0) @binding(7) var<storage, read> quads: array<GpuQuad>;

struct Ray {
    origin: vec3<f32>,
    direction: vec3<f32>,
};

// ============================================================================
// 随机数：与 src/rng.rs 逐字对应
// ============================================================================

struct Rng {
    state: u32,
};

fn pcg_hash(input: u32) -> u32 {
    let state = input * 747796405u + 2891336453u;
    let word = (((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u);
    return (word >> 22u) ^ word;
}

fn seed_for_pixel(seed: u32, pixel_index: u32, sample_index: u32) -> u32 {
    let pixel_mix = pcg_hash(pixel_index ^ 0x9E3779B9u);
    let sample_mix = pcg_hash(sample_index + 0x85EBCA6Bu);
    return pcg_hash(seed ^ pixel_mix ^ sample_mix);
}

fn rng_next_u32(rng: ptr<function, Rng>) -> u32 {
    let state = (*rng).state * 747796405u + 2891336453u;
    (*rng).state = state;
    let word = (((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u);
    return (word >> 22u) ^ word;
}

fn rng_next_f32(rng: ptr<function, Rng>) -> f32 {
    // 取高 24 位，乘 2^-24：结果严格小于 1。
    return f32(rng_next_u32(rng) >> 8u) * (1.0 / 16777216.0);
}

fn rng_next_signed(rng: ptr<function, Rng>) -> f32 {
    return rng_next_f32(rng) - 0.5;
}

// ============================================================================
// 采样：与 src/sampling.rs 逐字对应
// ============================================================================

fn sample_uniform_sphere(rng: ptr<function, Rng>) -> vec3<f32> {
    let u1 = rng_next_f32(rng);
    let u2 = rng_next_f32(rng);
    let z = 1.0 - 2.0 * u1;
    let r = sqrt(max(0.0, 1.0 - z * z));
    let phi = 2.0 * PI * u2;
    return vec3<f32>(r * cos(phi), r * sin(phi), z);
}

fn sample_cosine_hemisphere(normal: vec3<f32>, rng: ptr<function, Rng>) -> vec3<f32> {
    let r1 = 2.0 * PI * rng_next_f32(rng);
    let r2 = rng_next_f32(rng);
    let r2s = sqrt(r2);

    let w = normal;
    // select(false, true, cond)：和 Rust 里的 if 条件一致，w.x 不够小时选 X 轴。
    let a = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(w.x) > 0.1);
    let u = normalize(cross(a, w));
    let v = cross(w, u);

    return normalize(
        u * (cos(r1) * r2s) + v * (sin(r1) * r2s) + w * sqrt(max(0.0, 1.0 - r2))
    );
}

// smallpaint 绘画感专用：两个 Halton 维度永远使用同一个 base-2 radical inverse。
// 与 src/sampling.rs 的 radical_inverse_base2 / smallpaint_correlated_hemisphere 一致。
fn radical_inverse_base2(index: u32) -> f32 {
    return f32(reverseBits(index)) * 2.3283064e-10;
}

fn smallpaint_correlated_hemisphere(u: f32) -> vec3<f32> {
    let r = sqrt(max(0.0, 1.0 - u * u));
    let phi = 2.0 * PI * u;
    return vec3<f32>(cos(phi) * r, sin(phi) * r, u);
}

// ============================================================================
// 求交：与 src/render/cpu.rs 的 intersect_* 对应
// ============================================================================

// 返回最近正根；没打中返回 0.0（与原版 SphereIntersect 的约定一致）。
//
// 只传球心与半径，而不是整个 GpuSphere：求交用不到发光、颜色与材质，
// 每条光路要对全部球做 7 次弹射 + 阴影射线的求交，少读 32 字节 × 球数 × 次数的
// 存储缓冲带宽。spheres[i].center / .radius 在 WGSL 里是单成员读取。
//
// 与 cpu.rs 的 intersect_sphere 一样，这里保留方向长度的二次项 a = d·d：
// normalize 后的 f32 向量长度仍会差 1 ulp，在几千单位外会让交点偏出球面约 0.01，
// 刚弹走的射线就可能立即“再次击中”同一颗球。
fn intersect_sphere(center: vec3<f32>, radius: f32, origin: vec3<f32>, direction: vec3<f32>) -> f32 {
    let op = center - origin;
    let b = dot(op, direction);
    let a = dot(direction, direction);
    if (a <= 0.0) {
        return 0.0;
    }
    let c = dot(op, op) - radius * radius;
    let discriminant = b * b - a * c;
    if (discriminant < 0.0) {
        return 0.0;
    }
    let root = sqrt(discriminant);
    let t_near = (b - root) / a;
    if (t_near > EPSILON) {
        return t_near;
    }
    let t_far = (b + root) / a;
    if (t_far > EPSILON) {
        return t_far;
    }
    return 0.0;
}

// 有限面积平行四边形的求交，与 cpu.rs 的 intersect_quad_with_epsilon 逐句对应。
// P(s,t) = origin + s*edge_u + t*edge_v，s,t ∈ [0,1]；法线面积向量 N = edge_u × edge_v。
// 双面（不检查法线朝向）；epsilon 是最近交点下限。返回 0.0 表示未命中。
fn intersect_quad(quad: GpuQuad, origin: vec3<f32>, direction: vec3<f32>, epsilon: f32) -> f32 {
    let normal_area = cross(quad.edge_u, quad.edge_v);
    let denominator = dot(normal_area, direction);
    if (denominator == 0.0) {
        return 0.0;
    }
    let t = dot(normal_area, quad.origin - origin) / denominator;
    if (!(t > epsilon)) {
        return 0.0;
    }

    let point = origin + direction * t;
    let relative = point - quad.origin;
    let uu = dot(quad.edge_u, quad.edge_u);
    let uv = dot(quad.edge_u, quad.edge_v);
    let vv = dot(quad.edge_v, quad.edge_v);
    let determinant = uu * vv - uv * uv;
    if (!(determinant > 0.0)) {
        return 0.0;
    }
    let ru = dot(relative, quad.edge_u);
    let rv = dot(relative, quad.edge_v);
    let s = (vv * ru - uv * rv) / determinant;
    let local_v = (uu * rv - uv * ru) / determinant;
    if (!(s >= 0.0 && s <= 1.0) || !(local_v >= 0.0 && local_v <= 1.0)) {
        return 0.0;
    }
    return t;
}

// ----------------------------------------------------------------------------
// 经典 smallpt 的高精度求交：float-float（double-float）算术
//
// 原版 smallpt 的求交用 double；WGSL 只有 f32。对 extraScenes 里半径 1e4~1e5
// 的巨型球，f32 的 b*b - dot(op,op) + r*r 三个 ~1e10 的数相减会丢掉大量有效位，
// 让掠射光线的根偏掉千分之几（sky 的地面会系统性少蓝约 4/255）。
// 这里的 Df 用 hi+lo 两个 f32 保存约 48 位尾数，与 src/render/cpu.rs 的 Df
// 逐句对应；用于 tracer smallpt 的 intersect_scene_precise，以及 smallpaint 兼容
// 模式对半径 ≥ 1000 球的高精度球面求交。显式光采样模式仍是原版 SmallptGPU 的
// f32 语义。
// ----------------------------------------------------------------------------

struct Df {
    hi: f32,
    lo: f32,
}

// WGSL 规范允许实现对浮点运算重新结合，NVIDIA 驱动会把 TwoSum 的
// `a - (s - (s - a))` 这类式子用实数代数代简成 0，使 lo 恒为 0。
// 这里把中间结果与 df_zero（运行时为 0，但来自存储缓冲）异或，阻止优化器
// 在浮点域里化简 TwoSum。零值必须在路径开头从存储缓冲读入，不能放在 Globals
// 的 padding 里：uniform 字段的守卫在部分驱动编译中会被重结合/常量传播穿透，
// 使整个场景偶尔退化成普通 f32，巨型墙球上出现随样本累积的条纹与自交伪影。
// 存储读不能当作编译期常量；缓存在 per-invocation 的 private 变量里，每个
// 样本只多一次全局读，不会让 df_guard 的每次调用都访问内存。
var<private> df_zero: u32;

fn df_guard(x: f32) -> f32 {
    return bitcast<f32>(bitcast<u32>(x) ^ df_zero);
}

// Knuth 的 TwoSum：hi + lo 在数学上恰等于 a + b。
// 刻意不重新归一化（不写 `hi = s + e; lo = e - (hi - s)`）：保持 (s, e) 的 lazy
// 表示，后续 df_add / df_mul 照常把它当作 hi + lo 使用（与 cpu.rs 的 Df 一致）。
fn df_add(a: Df, b: Df) -> Df {
    let s = df_guard(a.hi + b.hi);
    let bb = df_guard(s - df_guard(a.hi));
    let t1 = df_guard(df_guard(a.hi) - df_guard(s - bb));
    let t2 = df_guard(df_guard(b.hi) - bb);
    let e = df_guard(df_guard(t1 + t2) + df_guard(a.lo + b.lo));
    return Df(s, e);
}

fn df_sub(a: Df, b: Df) -> Df {
    return df_add(a, Df(-b.hi, -b.lo));
}

// FMA 给出 hi*hi 的精确舍入余项（TwoProduct）。
fn df_mul(a: Df, b: Df) -> Df {
    let p = df_guard(a.hi * b.hi);
    let e = df_guard(
        df_guard(fma(a.hi, b.hi, -p)) + df_guard(a.hi * b.lo) + df_guard(a.lo * b.hi)
    );
    return Df(p, e);
}

fn df_sq(a: Df) -> Df {
    let p = df_guard(a.hi * a.hi);
    let e = df_guard(
        df_guard(fma(a.hi, a.hi, -p)) + df_guard(2.0 * a.hi * a.lo) + df_guard(a.lo * a.lo)
    );
    return Df(p, e);
}

fn refined_div(numerator: f32, denominator: f32) -> f32 {
    // WGSL 的 f32 除法只保证约 2.5 ULP 误差（NVIDIA 上实测会与 CPU 的 IEEE
    // 除法差 1 ULP，足以让同种子 CPU/GPU 对拍走上不同路径）。用一次 FMA
    // 残差修正把商拉回正确舍入值；CPU 与 WGSL 必须使用完全相同的写法。
    let quotient = numerator / denominator;
    let residual = fma(-quotient, denominator, numerator);
    return quotient + residual / denominator;
}

// 与 intersect_sphere 同样的几何；判别式用 float-float，epsilon 由调用方传入
// （经典普通图元用 CLASSIC_EPSILON，上一命中图元用 EPSILON）。未命中返回 0.0。
fn intersect_sphere_precise(
    center: vec3<f32>,
    radius: f32,
    origin: vec3<f32>,
    direction: vec3<f32>,
    epsilon: f32,
) -> f32 {
    let opx = df_sub(Df(center.x, 0.0), Df(origin.x, 0.0));
    let opy = df_sub(Df(center.y, 0.0), Df(origin.y, 0.0));
    let opz = df_sub(Df(center.z, 0.0), Df(origin.z, 0.0));
    let dx = Df(direction.x, 0.0);
    let dy = Df(direction.y, 0.0);
    let dz = Df(direction.z, 0.0);

    let b = df_add(df_add(df_mul(opx, dx), df_mul(opy, dy)), df_mul(opz, dz));
    let op_sq = df_add(df_add(df_sq(opx), df_sq(opy)), df_sq(opz));
    let a = df_add(df_add(df_sq(dx), df_sq(dy)), df_sq(dz));
    let c = df_sub(op_sq, df_sq(Df(radius, 0.0)));
    let disc_pair = df_sub(df_sq(b), df_mul(a, c));
    let discriminant = disc_pair.hi + disc_pair.lo;
    if (discriminant < 0.0) {
        return 0.0;
    }

    let root = sqrt(discriminant);
    let b_value = b.hi + b.lo;
    let a_value = a.hi + a.lo;
    if (a_value <= 0.0) {
        return 0.0;
    }

    // 判别式有 Df 精度，但 b - sqrt(discriminant) 仍会把两个 ~1e5 的数压回 f32
    // 相减：误差可达 0.01，恰好骗过 EPSILON，让下一次弹射再次命中同一颗巨型墙球，
    // 在画面上形成同心环。用 (b+√D)(b-√D)=a·c 把它改写成不会大幅相消的形式：
    // 球内且 b<0 时取 c/(b-√D)；球内且 b≥0 时 (b+√D)/a 本来就是同号相加；
    // 球外的近根取 c/(b+√D)。不能对球内一律用 c/(b-√D)：玻璃球内 c≈0 时
    // 分母 b-√D 也会相消，会把玻璃折射算坏。
    let c_value = c.hi + c.lo;
    if (c_value < 0.0) {
        var t_out = (b_value + root) / a_value;
        if (b_value < 0.0) {
            t_out = refined_div(c_value, b_value - root);
        }
        if (t_out > epsilon) {
            return t_out;
        }
        return 0.0;
    }
    if (b_value > 0.0) {
        let t_near = refined_div(c_value, b_value + root);
        if (t_near > epsilon) {
            return t_near;
        }
        let t_far = (b_value + root) / a_value;
        if (t_far > epsilon) {
            return t_far;
        }
    }
    return 0.0;
}

// 从后往前遍历（原版习惯），用严格小于决定更近的图元。返回统一图元下标：
// [0, sphere_count) 是球体，之后是 Quad；-1 表示没打中。
// 先倒序检查 Quad、再倒序检查球体，与 CPU 的统一下标 tie-break 一致。
fn intersect_scene(origin: vec3<f32>, direction: vec3<f32>, best_t: ptr<function, f32>) -> i32 {
    var best = 1.0e20;
    var id: i32 = -1;
    var q: u32 = globals.quad_count;
    loop {
        if (q == 0u) {
            break;
        }
        q = q - 1u;
        let t = intersect_quad(quads[q], origin, direction, EPSILON);
        if (t != 0.0 && t < best) {
            best = t;
            id = i32(globals.sphere_count + q);
        }
    }
    var i: u32 = globals.sphere_count;
    loop {
        if (i == 0u) {
            break;
        }
        i = i - 1u;
        let t = intersect_sphere(spheres[i].center, spheres[i].radius, origin, direction);
        if (t != 0.0 && t < best) {
            best = t;
            id = i32(i);
        }
    }
    *best_t = best;
    return id;
}

// 经典 smallpt 专用的 intersect_scene：遍历、tie-break 都不变，只换求交函数。
// previous_hit 是当前射线刚离开的图元（球体或 Quad）；只对它使用 0.01 自交保护，
// 其它图元（例如接缝另一侧只隔着约 0.0046～0.008 的相邻墙）用原版 1e-4。
// 与 cpu.rs 的 guarded 版本逐句对应。
fn intersect_scene_precise(
    origin: vec3<f32>,
    direction: vec3<f32>,
    previous_hit: i32,
    best_t: ptr<function, f32>,
) -> i32 {
    var best = 1.0e20;
    var id: i32 = -1;
    var q: u32 = globals.quad_count;
    loop {
        if (q == 0u) {
            break;
        }
        q = q - 1u;
        let unified = i32(globals.sphere_count + q);
        var epsilon = CLASSIC_EPSILON;
        if (unified == previous_hit) {
            epsilon = EPSILON;
        }
        let t = intersect_quad(quads[q], origin, direction, epsilon);
        if (t != 0.0 && t < best) {
            best = t;
            id = unified;
        }
    }
    var i: u32 = globals.sphere_count;
    loop {
        if (i == 0u) {
            break;
        }
        i = i - 1u;
        var epsilon = CLASSIC_EPSILON;
        if (i32(i) == previous_hit) {
            epsilon = EPSILON;
        }
        let t = intersect_sphere_precise(
            spheres[i].center, spheres[i].radius, origin, direction, epsilon
        );
        if (t != 0.0 && t < best) {
            best = t;
            id = i32(i);
        }
    }
    *best_t = best;
    return id;
}

// smallpaint 的原版 Sphere::intersect 逐句翻译。原版假设 direction 是单位向量，
// 漏掉了二次项系数 a=d·d；smallpaint 的漫反射 bug 把非单位方向直接塞回射线，
// 于是这些「单位假设」的假命中成了绘画感的一部分（尤其会放大半径 1e-4 的点光源）。
// 与 cpu.rs 的 smallpaint_intersect_sphere 一致。
fn smallpaint_intersect_sphere(
    center: vec3<f32>,
    radius: f32,
    origin: vec3<f32>,
    direction: vec3<f32>,
) -> f32 {
    let op = origin - center;
    let b = 2.0 * dot(op, direction);
    let c = dot(op, op) - radius * radius;
    let discrim = b * b - 4.0 * c;
    if (discrim < 0.0) {
        return 0.0;
    }
    let root = sqrt(discrim);
    let sol1 = -b + root;
    let sol2 = -b - root;
    if (sol2 > SMALLPAINT_EPSILON) {
        return sol2 * 0.5;
    }
    if (sol1 > SMALLPAINT_EPSILON) {
        return sol1 * 0.5;
    }
    return 0.0;
}

// 半径 >= 1000 的「房间球」按它的切平面求交：n = -normalize(center)、
// 平面方程 n·p + (|center| - radius) = 0。与 cpu.rs 的 smallpaint_intersect_plane 一致。
// 仅原生 smallpaint 使用；兼容模式的大球在 smallpaint_intersect_scene 中走
// intersect_sphere_precise。
fn smallpaint_intersect_plane(
    center: vec3<f32>,
    radius: f32,
    origin: vec3<f32>,
    direction: vec3<f32>,
) -> f32 {
    if (radius < SMALLPAINT_PLANE_RADIUS) {
        return 0.0;
    }
    let n = normalize(-center);
    let offset = length(center) - radius;
    let denom = dot(n, direction);
    if (denom == 0.0) {
        return 0.0;
    }
    let t = -(dot(n, origin) + offset) / denom;
    if (t > SMALLPAINT_EPSILON) {
        return t;
    }
    return 0.0;
}

// smallpaint 的最近命中：从前往后遍历（tie 取小下标）。原生 smallpaint 的大球用
// 切平面近似，兼容模式的大球用高精度球面求交；小球用原版的单位方向假设求交。
// 随后正序检查 Quad（统一图元下标更大），用标准求交。
// 与 cpu.rs 的 smallpaint_intersect_scene 一致。
fn smallpaint_intersect_scene(
    origin: vec3<f32>,
    direction: vec3<f32>,
    best_t: ptr<function, f32>,
) -> i32 {
    var best = 1.0e20;
    var id: i32 = -1;
    var i: u32 = 0u;
    loop {
        if (i >= globals.sphere_count) {
            break;
        }
        var t = 0.0;
        if (spheres[i].radius >= SMALLPAINT_PLANE_RADIUS) {
            if (globals.smallpaint_native == 1u) {
                t = smallpaint_intersect_plane(spheres[i].center, spheres[i].radius, origin, direction);
            } else {
                // 通用绘画感：普通 smallpt 的巨型球是曲面房间/天空，不是原版平面；
                // 用带 a=d·d 的高精度球面求交，避免非单位方向把它误切成平面。
                t = intersect_sphere_precise(
                    spheres[i].center, spheres[i].radius, origin, direction, CLASSIC_EPSILON
                );
            }
        } else {
            t = smallpaint_intersect_sphere(spheres[i].center, spheres[i].radius, origin, direction);
        }
        if (t != 0.0 && t < best) {
            best = t;
            id = i32(i);
        }
        i = i + 1u;
    }
    var q: u32 = 0u;
    loop {
        if (q >= globals.quad_count) {
            break;
        }
        let t = intersect_quad(quads[q], origin, direction, SMALLPAINT_EPSILON);
        if (t != 0.0 && t < best) {
            best = t;
            id = i32(globals.sphere_count + q);
        }
        q = q + 1u;
    }
    *best_t = best;
    return id;
}

// 阴影射线：在 (0, max_t) 内有没有随便哪个几何体挡住？
fn is_occluded(origin: vec3<f32>, direction: vec3<f32>, max_t: f32) -> bool {
    var q: u32 = globals.quad_count;
    loop {
        if (q == 0u) {
            break;
        }
        q = q - 1u;
        let d = intersect_quad(quads[q], origin, direction, EPSILON);
        if (d != 0.0 && d < max_t) {
            return true;
        }
    }
    var i: u32 = globals.sphere_count;
    loop {
        if (i == 0u) {
            break;
        }
        i = i - 1u;
        let d = intersect_sphere(spheres[i].center, spheres[i].radius, origin, direction);
        if (d != 0.0 && d < max_t) {
            return true;
        }
    }
    return false;
}

// 直接光采样：在每颗发光球面或发光 Quad 上均匀选点，检查可见性并累加贡献。
//
// 只遍历 light_indices（升序：先球体，再 Quad），随机数顺序与 CPU 的「遍历全部
// 球体与 Quad、跳过不发光的」完全一致：不发光的图元本来就不消耗随机数，所以两边
// 第 k 盏灯拿到的仍是同一对流。
fn sample_lights(hit_point: vec3<f32>, normal: vec3<f32>, rng: ptr<function, Rng>) -> vec3<f32> {
    var result = vec3<f32>(0.0);

    for (var li: u32 = 0u; li < globals.light_count; li = li + 1u) {
        let light_id = light_indices[li];
        if (light_id < globals.sphere_count) {
            let light = spheres[light_id];
            // 与 CPU 相同的随机数顺序：每颗灯先消耗两次取灯面点，再判断可见性。
            let unit = sample_uniform_sphere(rng);
            let sphere_point = light.center + unit * light.radius;
            let to_light = sphere_point - hit_point;
            let distance = length(to_light);
            if (distance <= 0.0) {
                continue;
            }
            let direction = to_light * (1.0 / distance);

            var wo = dot(direction, unit);
            if (wo > 0.0) {
                continue;
            }
            wo = -wo;

            let wi = dot(direction, normal);
            if (wi <= 0.0) {
                continue;
            }
            if (is_occluded(hit_point, direction, distance - EPSILON)) {
                continue;
            }

            let scale = 4.0 * PI * light.radius * light.radius * wi * wo / (distance * distance);
            result = result + light.emission * scale;
        } else {
            let light = quads[light_id - globals.sphere_count];
            let s = rng_next_f32(rng);
            let t = rng_next_f32(rng);
            let light_point = light.origin + light.edge_u * s + light.edge_v * t;
            let normal_area = cross(light.edge_u, light.edge_v);
            let area = length(normal_area);
            if (!(area > 0.0)) {
                continue;
            }
            let light_normal = normal_area * (1.0 / area);
            let to_light = light_point - hit_point;
            let distance = length(to_light);
            if (distance <= 0.0) {
                continue;
            }
            let direction = to_light * (1.0 / distance);

            let wo = abs(dot(direction, light_normal));
            if (wo <= 0.0) {
                continue;
            }
            let wi = dot(direction, normal);
            if (wi <= 0.0) {
                continue;
            }
            if (is_occluded(hit_point, direction, distance - EPSILON)) {
                continue;
            }

            let scale = area * wi * wo / (distance * distance);
            result = result + light.emission * scale;
        }
    }

    return result;
}

// ============================================================================
// 路径追踪主体：与 cpu.rs 的 radiance 对应
// ============================================================================

fn radiance(start_origin: vec3<f32>, start_direction: vec3<f32>, rng: ptr<function, Rng>) -> vec3<f32> {
    var ray_origin = start_origin;
    var ray_direction = start_direction;
    var total = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    var last_bounce_was_specular = true;
    var depth: u32 = 0u;

    loop {
        if (depth > MAX_DEPTH) {
            return total;
        }

        var t = 0.0;
        let id = intersect_scene(ray_origin, ray_direction, &t);
        if (id < 0) {
            return total;
        }

        let hit_point = ray_origin + ray_direction * t;
        let uid = u32(id);
        var object_emission = vec3<f32>(0.0);
        var object_color = vec3<f32>(0.0);
        var object_material = 0u;
        var normal = vec3<f32>(0.0);
        if (uid < globals.sphere_count) {
            let object = spheres[uid];
            object_emission = object.emission;
            object_color = object.color;
            object_material = object.material;
            normal = normalize(hit_point - object.center);
        } else {
            let quad = quads[uid - globals.sphere_count];
            object_emission = quad.emission;
            object_color = quad.color;
            object_material = quad.material;
            normal = normalize(cross(quad.edge_u, quad.edge_v));
        }
        let cos_in = dot(normal, ray_direction);
        var nl = normal;
        if (cos_in >= 0.0) {
            nl = -normal;
        }

        if (object_emission.x > 0.0 || object_emission.y > 0.0 || object_emission.z > 0.0) {
            if (last_bounce_was_specular) {
                total = total + throughput * object_emission * abs(cos_in);
            }
            return total;
        }

        if (object_material == 0u) {
            // ---------- 漫反射 DIFF ----------
            last_bounce_was_specular = false;
            throughput = throughput * object_color;

            let direct = sample_lights(hit_point, nl, rng);
            total = total + throughput * direct;

            let new_direction = sample_cosine_hemisphere(nl, rng);
            ray_origin = hit_point;
            ray_direction = new_direction;
        } else if (object_material == 1u) {
            // ---------- 镜面反射 SPEC ----------
            last_bounce_was_specular = true;
            throughput = throughput * object_color;
            let reflected = ray_direction - normal * (2.0 * dot(normal, ray_direction));
            ray_origin = hit_point;
            ray_direction = reflected;
        } else {
            // ---------- 玻璃 REFR ----------
            last_bounce_was_specular = true;
            let reflected = ray_direction - normal * (2.0 * dot(normal, ray_direction));
            let into = dot(normal, nl) > 0.0;
            let eta = select(GLASS_IOR, 1.0 / GLASS_IOR, into);
            let ddn = dot(ray_direction, nl);
            let cos2t = 1.0 - eta * eta * (1.0 - ddn * ddn);

            if (cos2t < 0.0) {
                // 全内反射。
                throughput = throughput * object_color;
                ray_origin = hit_point;
                ray_direction = reflected;
            } else {
                let kk = select(-1.0, 1.0, into) * (ddn * eta + sqrt(cos2t));
                let transmitted = normalize(ray_direction * eta - normal * kk);

                let ratio = (GLASS_IOR - 1.0) / (GLASS_IOR + 1.0);
                let r0 = ratio * ratio;
                let c = 1.0 - select(dot(transmitted, normal), -ddn, into);
                let c2 = c * c;
                let c4 = c2 * c2;
                let fresnel = r0 + (1.0 - r0) * (c4 * c);

                let p_reflect = 0.25 + 0.5 * fresnel;
                let reflect_weight = fresnel / p_reflect;
                let transmit_weight = (1.0 - fresnel) / (1.0 - p_reflect);

                if (rng_next_f32(rng) < p_reflect) {
                    throughput = throughput * object_color * reflect_weight;
                    ray_origin = hit_point;
                    ray_direction = reflected;
                } else {
                    throughput = throughput * object_color * transmit_weight;
                    ray_origin = hit_point;
                    ray_direction = transmitted;
                }
            }
        }

        depth = depth + 1u;
    }
    // 循环只会在内部 return；这里补一个返回值让 WGSL 类型检查器满意。
    return total;
}

// Kevin Beason 原版 smallpt 的路径追踪语义（与 cpu.rs 的 radiance_classic_smallpt 对应）。
// 和上面的 `radiance` 不同：不做直接光采样；发光不按上一次弹射类型门控、且不乘余弦；
// 漫反射只做余弦半球弹射；超过 5 次弹射后用俄罗斯轮盘决定是否继续。
// 上游 smallpt.cpp 在玻璃 `depth <= 2` 时同时求反射+透射并按 Re/Tr 加权求和，
// `depth > 2` 才用 P=0.25+0.5F 轮盘并以 Re/P、Tr/(1-P) 补偿。这里经典模式不区分
// 深度：每次玻璃命中用真实菲涅耳反射率 F 作概率随机选一条分支、两分支权重都为 1；
// 与上游各深度估计器期望相同（浅层相对双分支求和少一次展开但多一次选择方差，
// 深层则消除了 Re/P、Tr/(1-P) 的权重方差与 overlap 中反复透射的长尾萤火虫）。
// 显式模式在所有深度使用 P 公式并补偿权重。随机数消耗顺序与 CPU 严格一致。
fn radiance_classic(
    start_origin: vec3<f32>,
    start_direction: vec3<f32>,
    rng: ptr<function, Rng>,
) -> vec3<f32> {
    df_zero = df_zero_source[0];
    var ray_origin = start_origin;
    var ray_direction = start_direction;
    var total = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    var depth: u32 = 0u;
    var previous_hit: i32 = -1;

    loop {
        if (depth >= CLASSIC_MAX_DEPTH) {
            return total;
        }
        var t = 0.0;
        let id = intersect_scene_precise(ray_origin, ray_direction, previous_hit, &t);
        if (id < 0) {
            return total;
        }
        previous_hit = id;

        let hit_point = ray_origin + ray_direction * t;
        let uid = u32(id);
        var object_emission = vec3<f32>(0.0);
        var object_color = vec3<f32>(0.0);
        var object_material = 0u;
        var normal = vec3<f32>(0.0);
        if (uid < globals.sphere_count) {
            let object = spheres[uid];
            object_emission = object.emission;
            object_color = object.color;
            object_material = object.material;
            normal = normalize(hit_point - object.center);
        } else {
            let quad = quads[uid - globals.sphere_count];
            object_emission = quad.emission;
            object_color = quad.color;
            object_material = quad.material;
            normal = normalize(cross(quad.edge_u, quad.edge_v));
        }
        let cos_in = dot(normal, ray_direction);
        var nl = normal;
        if (cos_in >= 0.0) {
            nl = -normal;
        }

        var f = object_color;
        let p = max(f.x, max(f.y, f.z));
        depth = depth + 1u;
        if (depth > 5u) {
            if (rng_next_f32(rng) < p) {
                f = f * (1.0 / p);
            } else {
                return total + throughput * object_emission;
            }
        }

        // 原版三个材质分支都以 obj.e 开头；没有余弦，也没有门控。
        total = total + throughput * object_emission;

        if (object_material == 0u) {
            throughput = throughput * f;
            let new_direction = sample_cosine_hemisphere(nl, rng);
            ray_origin = hit_point;
            ray_direction = new_direction;
        } else if (object_material == 1u) {
            throughput = throughput * f;
            let reflected = ray_direction - normal * (2.0 * dot(normal, ray_direction));
            ray_origin = hit_point;
            ray_direction = reflected;
        } else {
            let reflected = ray_direction - normal * (2.0 * dot(normal, ray_direction));
            let into = dot(normal, nl) > 0.0;
            let eta = select(GLASS_IOR, 1.0 / GLASS_IOR, into);
            let ddn = dot(ray_direction, nl);
            let cos2t = 1.0 - eta * eta * (1.0 - ddn * ddn);

            if (cos2t < 0.0) {
                throughput = throughput * f;
                ray_origin = hit_point;
                ray_direction = reflected;
            } else {
                let kk = select(-1.0, 1.0, into) * (ddn * eta + sqrt(cos2t));
                let transmitted = normalize(ray_direction * eta - normal * kk);

                let ratio = (GLASS_IOR - 1.0) / (GLASS_IOR + 1.0);
                let r0 = ratio * ratio;
                let c = 1.0 - select(dot(transmitted, normal), -ddn, into);
                let c2 = c * c;
                let c4 = c2 * c2;
                let fresnel = r0 + (1.0 - r0) * (c4 * c);

                // 经典 smallpt 场景会在玻璃与镜面球之间弹射很多次。若仍取上游深层
                // 的 P = 0.25 + 0.5·F，透射权重在近法线入射时是 1.315 > 1；反复透射
                // 会使极少数样本的权重指数增长（与俄罗斯轮盘叠加后形成萤火虫）。
                // 这里对所有深度都用真实菲涅耳反射率 F 选分支、并给两分支权重 1：
                // 与上游浅层双分支求和及深层 P 轮盘的期望都相同（浅层多一次选择方差，
                // 深层压掉高方差权重）。显式 SmallptGPU 模式仍在所有深度使用 P 公式。
                let p_reflect = clamp(fresnel, 0.0, 1.0);

                if (rng_next_f32(rng) < p_reflect) {
                    throughput = throughput * f;
                    ray_origin = hit_point;
                    ray_direction = reflected;
                } else {
                    throughput = throughput * f;
                    ray_origin = hit_point;
                    ray_direction = transmitted;
                }
            }
        }
    }
    return total;
}

// smallpaint（原版 painterly bug 版）的路径追踪内核，与 cpu.rs 的
// radiance_smallpaint_painterly 逐句对应。刻意复刻：
//   * base-2 Halton 的两个维度相同（u1 == u2，永远在同一条对角线上）；
//   * 半球样本直接加世界法线（不旋转进正交基）且不归一化；
//   * 不采样光源；命中发光图元就累加 weight * emission * 2（weight 保留祖先漫反射
//     权重），镜面不染 color、玻璃没有菲涅耳；
//   * 硬上限 20 次表面命中。
// 这是对上游 smallpaint 的衍生实现，许可见 LICENSES/README.md（MITNC-1.0）。
fn radiance_smallpaint(
    start_origin: vec3<f32>,
    start_direction: vec3<f32>,
    rng: ptr<function, Rng>,
) -> vec3<f32> {
    df_zero = df_zero_source[0];
    var halton_index = rng_next_u32(rng);
    var ray_origin = start_origin;
    var ray_direction = start_direction;
    var total = vec3<f32>(0.0);
    var weight = vec3<f32>(1.0);
    var depth: u32 = 0u;

    loop {
        if (depth >= SMALLPAINT_MAX_HITS) {
            break;
        }
        var t = 0.0;
        let id = smallpaint_intersect_scene(ray_origin, ray_direction, &t);
        if (id < 0) {
            break;
        }
        let hit_point = ray_origin + ray_direction * t;
        let uid = u32(id);
        var object_emission = vec3<f32>(0.0);
        var object_color = vec3<f32>(0.0);
        var object_material = 0u;
        var normal = vec3<f32>(0.0);
        if (uid < globals.sphere_count) {
            let object = spheres[uid];
            object_emission = object.emission;
            object_color = object.color;
            object_material = object.material;
            if (globals.smallpaint_native == 1u) {
                if (object.radius >= SMALLPAINT_PLANE_RADIUS) {
                    normal = normalize(-object.center);
                } else {
                    // 原版 Sphere::normal 是 (p - c) / r，不归一化；假命中点不在球面上。
                    normal = (hit_point - object.center) / object.radius;
                }
            } else {
                // 通用绘画感：保留假命中，但把几何法线归一化，避免假命中点的非单位法线
                // 把路径权重推爆；折射仍用该法线的符号区分进入/离开介质。
                let raw = (hit_point - object.center) / object.radius;
                let raw_len_sq = dot(raw, raw);
                var unit = vec3<f32>(0.0);
                if (raw_len_sq > 1.0e-20) {
                    unit = raw / sqrt(raw_len_sq);
                }
                normal = unit;
            }
        } else {
            let quad = quads[uid - globals.sphere_count];
            object_emission = quad.emission;
            object_color = quad.color;
            object_material = quad.material;
            // Quad 没有对应的原版实现：使用标准单位法线，不做「假命中」修正。
            normal = normalize(cross(quad.edge_u, quad.edge_v));
        }

        // 原版递归返回时会乘上祖先漫反射权重；迭代写法在当前层用 weight 乘 emission*2。
        total = total + weight * object_emission * SMALLPAINT_EMISSION_SCALE;

        if (object_material == 0u) {
            halton_index = halton_index + 1u;
            let u = radical_inverse_base2(halton_index);
            let local = smallpaint_correlated_hemisphere(u);
            // 原生 smallpaint 的法线天然面向入射光；普通 smallpt 的房间内视角需要翻转。
            var diffuse_normal = normal;
            if (globals.smallpaint_native == 0u && dot(normal, ray_direction) >= 0.0) {
                diffuse_normal = -normal;
            }
            let new_direction = diffuse_normal + local;
            let cost = dot(new_direction, diffuse_normal);
            let diffuse_scale = select(
                1.0, SMALLPAINT_DIFFUSE_SCALE, globals.smallpaint_native == 1u
            );
            weight = weight * object_color * (cost * diffuse_scale);
            ray_origin = hit_point;
            ray_direction = new_direction;
        } else if (object_material == 1u) {
            let cost = dot(ray_direction, normal);
            let reflected = ray_direction - normal * (2.0 * cost);
            ray_origin = hit_point;
            ray_direction = normalize(reflected);
        } else {
            var n = SMALLPAINT_IOR;
            var n_normal = normal;
            if (dot(n_normal, ray_direction) > 0.0) {
                n_normal = -n_normal;
                n = 1.0 / n;
            }
            n = 1.0 / n;
            let cost1 = -dot(n_normal, ray_direction);
            let cost2 = 1.0 - n * n * (1.0 - cost1 * cost1);
            if (cost2 <= 0.0) {
                break;
            }
            let direction = ray_direction * n + n_normal * (n * cost1 - sqrt(cost2));
            ray_origin = hit_point;
            ray_direction = normalize(direction);
        }
        depth = depth + 1u;
    }
    if (globals.smallpaint_native == 1u) {
        return total * (1.0 / SMALLPAINT_DISPLAY_DIVISOR);
    }
    // 普通 smallpt 场景的数值已经是 0–1 显示线性量级：不要除以 255，由界面预采样
    // 估算的倍率适配当前场景曝光。
    return total * globals.smallpaint_compat_scale;
}

// 相机射线：与 camera.rs 的 CameraBasis::ray 完全对应（左上角为像素原点）。
fn camera_ray(x: u32, y: u32, jitter_x: f32, jitter_y: f32) -> Ray {
    let inv_width = 1.0 / f32(globals.size.x);
    let inv_height = 1.0 / f32(globals.size.y);
    let kcx = (f32(x) + 0.5 + jitter_x) * inv_width - 0.5;
    let kcy = 0.5 - (f32(y) + 0.5 + jitter_y) * inv_height;

    // 先归一化再乘 offset：未归一化的方向在画面顶部更长，会把起点推到天花板外。
    let direction = normalize(camera.forward.xyz + camera.right.xyz * kcx + camera.up.xyz * kcy);
    let origin = camera.origin.xyz + direction * camera.origin.w;
    return Ray(origin, direction);
}

// 经典 smallpt 的 tent 滤波器抖动：与 cpu.rs 的 tent_jitter 逐句对应。
fn tent_jitter(rng: ptr<function, Rng>) -> f32 {
    let r = 2.0 * rng_next_f32(rng);
    if (r < 1.0) {
        return sqrt(r) - 1.0;
    }
    return 1.0 - sqrt(2.0 - r);
}

// 经典 smallpt 的相机射线：2×2 子像素中心的 tent 采样。
//
// 原版 smallpt.cpp 对每个像素用 2×2 个互相重叠的 tent 采样层；第 sample_index 个
// 路径固定进入 sample_index % 4 对应的子像素。下面的浮点操作顺序必须和 cpu.rs 的
// classic_pixel_jitter 完全一致，否则同种子 CPU/GPU 对拍会在阈值附近分叉。
fn classic_camera_ray(
    x: u32,
    y: u32,
    sample_index: u32,
    rng: ptr<function, Rng>,
) -> Ray {
    let subpixel = sample_index & 3u;
    let sx = f32(subpixel & 1u);
    let sy = f32((subpixel >> 1u) & 1u);
    let dx = tent_jitter(rng);
    let dy = tent_jitter(rng);
    let jitter_x = (sx + 0.5 + dx) * 0.5 - 0.5;
    let jitter_y = (sy + 0.5 + dy) * 0.5 - 0.5;
    return camera_ray(x, y, jitter_x, jitter_y);
}

// ============================================================================
// 入口 1：每个线程处理一个像素，累积 samples_to_add 个新样本
// ============================================================================

@compute @workgroup_size(8, 8, 1)
fn accumulate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let width = globals.size.x;
    let height = globals.size.y;
    if (gid.x >= width || gid.y >= height) {
        return;
    }

    let pixel_index = gid.y * width + gid.x;
    if (globals.tracing_mode == 1u) {
        // 经典 smallpt：每像素 4 个独立累积槽（2×2 子像素），每个样本只写入自己的槽。
        // 槽的下标顺序与 cpu.rs 的 classic_subpixel / sample_slot 一致。
        for (var k: u32 = 0u; k < globals.samples_to_add; k = k + 1u) {
            let sample_index = globals.sample_index + k;
            var rng = Rng(seed_for_pixel(globals.seed, pixel_index, sample_index));
            let ray = classic_camera_ray(gid.x, gid.y, sample_index, &rng);
            let color = radiance_classic(ray.origin, ray.direction, &rng);
            let slot = pixel_index * 4u + (sample_index & 3u);
            let accum = accumulation[slot];
            accumulation[slot] = vec4<f32>(accum.xyz + color, accum.w + 1.0);
        }
    } else {
        // 非经典模式（显式与 smallpaint）：每像素一个累积槽，先均匀抖动再进入路径追踪。
        var accum = accumulation[pixel_index];
        for (var k: u32 = 0u; k < globals.samples_to_add; k = k + 1u) {
            let sample_index = globals.sample_index + k;
            var rng = Rng(seed_for_pixel(globals.seed, pixel_index, sample_index));

            // 先取两次抖动，和 cpu.rs 的 sample_pixel_radiance 严格同序。
            let jitter_x = rng_next_signed(&rng);
            let jitter_y = rng_next_signed(&rng);
            let ray = camera_ray(gid.x, gid.y, jitter_x, jitter_y);

            var color = vec3<f32>(0.0);
            if (globals.tracing_mode == 2u) {
                color = radiance_smallpaint(ray.origin, ray.direction, &rng);
            } else {
                color = radiance(ray.origin, ray.direction, &rng);
            }
            accum = vec4<f32>(accum.xyz + color, accum.w + 1.0);
        }
        accumulation[pixel_index] = accum;
    }
}

// ============================================================================
// 入口 2：把累积缓冲做平均、曝光、色调映射、伽马编码，写入显示纹理
// ============================================================================

fn tone_map_channel(value: f32) -> f32 {
    let exposed = max(value, 0.0) * exp2(globals.exposure_ev);
    var mapped = exposed;
    if (globals.tone_map == 1u) {
        mapped = exposed / (1.0 + exposed);
    } else if (globals.tone_map == 2u) {
        let x = exposed;
        mapped = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
    }
    return pow(clamp(mapped, 0.0, 1.0), 1.0 / globals.gamma);
}

@compute @workgroup_size(8, 8, 1)
fn present(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= globals.size.x || gid.y >= globals.size.y) {
        return;
    }

    let pixel_index = gid.y * globals.size.x + gid.x;
    var color = vec3<f32>(0.0);
    if (globals.tracing_mode == 1u) {
        // 原版 smallpt：先对每个 2×2 子像素的平均辐射亮度 clamp 到 [0,1]，再平均。
        // 若直接平均后再截白，12 倍亮灯只要覆盖 1/12 像素就整格变白，边界必然呈锯齿。
        var weighted = vec3<f32>(0.0);
        var weight = 0.0;
        let base = pixel_index * 4u;
        for (var slot: u32 = 0u; slot < 4u; slot = slot + 1u) {
            let accum = accumulation[base + slot];
            if (accum.w > 0.0) {
                let mean = accum.xyz / accum.w;
                weighted = weighted + clamp(mean, vec3<f32>(0.0), vec3<f32>(1.0)) * accum.w;
                weight = weight + accum.w;
            }
        }
        color = weighted / max(weight, 1.0);
    } else {
        let accum = accumulation[pixel_index];
        color = accum.xyz / max(accum.w, 1.0);
    }
    let encoded = vec3<f32>(
        tone_map_channel(color.x),
        tone_map_channel(color.y),
        tone_map_channel(color.z)
    );
    textureStore(
        display_texture,
        vec2<i32>(i32(gid.x), i32(gid.y)),
        vec4<f32>(encoded, 1.0)
    );
}
