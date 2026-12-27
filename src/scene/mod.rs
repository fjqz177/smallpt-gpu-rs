//! 场景数据模型：一台相机 + 一组球体 + 一组有限面积平面（Quad）。
//!
//! 原版 SmallptGPU 的世界里只有一种几何体——**球**。房间的墙、地板、天花板其实是
//! 半径一万的巨型球面：对相机来说，它们和平面几乎没区别。这种「万物皆球」的设定
//! 让求交代码短到可以放进教学演示里，同时仍能渲染出经典画面。
//!
//! 本版额外支持有限面积的平行四边形 [`Quad`]：用起点和两条边向量表示，
//! 可以拼出房间、方块与矩形面光源。旧场景不写 `quads` 行时仍然只有球体，
//! 原有场景和渲染语义完全不变。
//!
//! 本模块只描述「场景是什么」；解析文本在 [`parser`]，内置场景表在
//! [`library`]，求交和着色属于 `render` 与 CPU 参考实现。

pub mod library;
pub mod parser;

use crate::camera::Camera;
use crate::math::Vec3;

pub use library::{BUILTIN_SCENES, BuiltinOrigin, BuiltinScene, default_scene};
pub use parser::{SceneLoadError, SceneParseError, load_scene, parse_scene};

/// 球体与 Quad 共用的三种材质，对应原版枚举 `DIFF / SPEC / REFR` 以及 `.scn` 文件里的数字。
///
/// 材质只决定「光线碰到表面后往哪走」；发光是每个图元独立的属性
/// （`Sphere::emission` / `Quad::emission`），并不单独占用一种材质类型。
///
/// 下面各材质的过程描述默认/经典 smallpt 的常规散射；smallpaint 内核会覆写
/// 其中的采样或材质规则，具体见各变体说明。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Material {
    /// 理想漫反射（`DIFF`，编号 0）：默认/经典 smallpt 下，光线在法线所在一侧
    /// 按余弦分布随机散射；smallpaint 使用有偏的相关 Halton 半球采样。
    #[default]
    Diffuse = 0,
    /// 理想镜面（`SPEC`，编号 1）：按镜面反射方向继续前进；普通 smallpt 会把颜色
    /// 乘进光线能量，smallpaint 镜面不染色。
    Specular = 1,
    /// 理想电介质（`REFR`，编号 2）：普通 smallpt 的玻璃折射率为 1.5。默认显式模式
    /// 以 `P = 0.25 + 0.5·F` 选择反射或折射并用权重补偿；经典 smallpt 直接以菲涅耳
    /// 反射率 `F` 为概率。smallpaint 使用独立的折射率 1.9，不做菲涅耳二选一，只尝试折射。
    Refractive = 2,
}

impl Material {
    /// 按界面顺序排列的三种材质，方便做下拉框。
    pub const ALL: [Material; 3] = [Material::Diffuse, Material::Specular, Material::Refractive];

    /// `.scn` 与 GPU 缓冲里使用的编号：0 = 漫反射，1 = 镜面，2 = 折射。
    #[inline]
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// 从 `.scn` / GPU 的编号还原材质。
    #[inline]
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Material::Diffuse),
            1 => Some(Material::Specular),
            2 => Some(Material::Refractive),
            _ => None,
        }
    }

    /// 给界面显示的中文名称。
    pub const fn label(self) -> &'static str {
        match self {
            Material::Diffuse => "漫反射",
            Material::Specular => "镜面",
            Material::Refractive => "折射",
        }
    }

    /// 一句面向学习者的材质说明。
    pub const fn description(self) -> &'static str {
        match self {
            Material::Diffuse => {
                "粗糙表面：默认/经典 smallpt 下按余弦加权在半球内随机散射，颜色乘进光线能量；smallpaint 使用有偏采样"
            }
            Material::Specular => {
                "完美镜子：沿镜面反射方向继续前进，颜色乘进光线能量；smallpaint 模式不乘镜面颜色"
            }
            Material::Refractive => {
                "玻璃：普通 smallpt 折射率 1.5；显式模式按 P=0.25+0.5·F 抽样并补偿权重，经典模式以菲涅耳反射率作概率；smallpaint 用 1.9 且只尝试折射"
            }
        }
    }
}

/// 场景使用的路径追踪语义。
///
/// 默认的 [`TracingMode::ExplicitLights`] 是 SmallptGPU 的算法：漫反射点显式采样所有发光图元
/// （先球体、后 Quad），并只在「上一次弹射是镜面」时把命中发光体的能量加进画面。原版 smallpt 的
/// [`TracingMode::ClassicSmallpt`] 则不给漫反射做直接光采样：路径靠随机弹射命中发光体，
/// 发光不按上一次弹射类型门控，超过 5 次弹射后用俄罗斯轮盘决定是否继续。
/// [`TracingMode::SmallpaintPainterly`] 是另一个教学项目 smallpaint 的「画家笔触」内核：
/// 它刻意保留原版两个采样 bug（两个 Halton 维度完全相关、半球样本没有转进法线坐标系也
/// 没有归一化），因此**不是**无偏的路径追踪。
///
/// 前两种 smallpt 语义都是无偏的，但同一个场景在两种算法下观感会明显不同。Kevin Beason 的
/// `extraScenes.txt` 是为原版 smallpt 写的（大量使用内向发光的天空球和近完美镜面），
/// 所以 `extraScenes.txt` 的 8 个声明场景、按站点参考图重建的 `vista`，以及
/// `smallpt.cpp` 自带的原始 Cornell Box 共 10 个内置条目都用 `tracer smallpt`
/// 显式选择经典语义。`smallpaint` 场景用 `tracer smallpaint` 选择绘画感内核；其余
/// SmallptGPU 的 6 个场景与 Quad 示例保持默认的显式光采样。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum TracingMode {
    /// SmallptGPU 的显式光采样算法（本项目默认；SmallptGPU 的 6 个场景与 Quad 示例使用它）。
    #[default]
    ExplicitLights = 0,
    /// Kevin Beason 原版 smallpt 的路径追踪语义（无直接光采样、发光不门控、俄罗斯轮盘）。
    ClassicSmallpt = 1,
    /// Károly Zsolnai-Fehér 的 smallpaint（绘画感 bug 版）：相关 Halton、未旋转且未归一化的
    /// 半球采样、不用直接光采样。只用于还原「美丽的 bug」，不是正确的蒙特卡洛估计。
    SmallpaintPainterly = 2,
}

impl TracingMode {
    /// 界面上可供切换的全部追踪语义，顺序就是按钮顺序。
    pub const ALL: [Self; 3] = [
        Self::ExplicitLights,
        Self::ClassicSmallpt,
        Self::SmallpaintPainterly,
    ];

    /// `.scn` 与 GPU 全局参数里使用的编号。
    #[inline]
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// 给界面与文档使用的简短中文名称。
    pub const fn label(self) -> &'static str {
        match self {
            TracingMode::ExplicitLights => "显式光采样",
            TracingMode::ClassicSmallpt => "原版 smallpt",
            TracingMode::SmallpaintPainterly => "smallpaint 绘画感",
        }
    }

    /// 给右侧「路径追踪器」选项用的一句话说明。
    pub const fn description(self) -> &'static str {
        match self {
            TracingMode::ExplicitLights => "SmallptGPU：漫反射做直接光采样，光照收敛得更干净。",
            TracingMode::ClassicSmallpt => {
                "Kevin Beason 原版 smallpt：不采样光源，靠随机路径撞灯并用俄罗斯轮盘。"
            }
            TracingMode::SmallpaintPainterly => {
                "smallpaint 的画家笔触：有意保留相关 Halton 和未旋转/未归一化的半球采样两个采样 bug，不是无偏渲染。"
            }
        }
    }
}

/// 一个球体：几何、发光、颜色、材质。
///
/// - `radius`：半径（必须大于 0）；
/// - `center`：球心；
/// - `emission`：自发光颜色。**只要有一个分量大于 0 就被视作光源**：
///   它既会出现在画面里，也会被漫反射表面的直接光采样命中；
/// - `color`：反照率 / 镜面与玻璃的染色（逐分量乘到光线上）；
/// - `material`：表面如何散射光线。
#[derive(Clone, Debug, PartialEq)]
pub struct Sphere {
    pub center: Vec3,
    pub radius: f32,
    pub emission: Vec3,
    pub color: Vec3,
    pub material: Material,
}

impl Sphere {
    /// 创建一个不发光的球。
    pub fn new(center: Vec3, radius: f32, color: Vec3, material: Material) -> Self {
        Self {
            center,
            radius,
            emission: Vec3::ZERO,
            color,
            material,
        }
    }

    /// 这个球是否发光。
    ///
    /// # 修过的历史坑
    ///
    /// 原版内核的 `viszero(v)` 把 `v.x == 0` 写了两遍（应该是检查 x、y、z 三个分量）。
    /// 结果只有 z 分量不为零的发光球会被误判为「不发光」。这里按「任一分量 > 0」
    /// 判断，并为这个修正写了测试。
    #[inline]
    pub fn is_emissive(&self) -> bool {
        self.emission.x > 0.0 || self.emission.y > 0.0 || self.emission.z > 0.0
    }
}

/// 一个有限面积的平行四边形（Quad）。
///
/// 几何由 `origin` 与两条边向量 `edge_u`、`edge_v` 定义：
///
/// ```text
/// P(s, t) = origin + s·edge_u + t·edge_v,  s, t ∈ [0, 1]
/// ```
///
/// 法线是 `edge_u × edge_v` 的方向，面积为 `|edge_u × edge_v|`。四边形是**双面**的：
/// 两面都能反射、折射或发光，着色时法线会翻向入射光线。材质字段与 [`Sphere`] 共用
/// [`Material`]，但 `.scn` 解析器拒绝给 Quad 指定折射材质（无限薄平面没有明确的内外）。
#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    /// 参数平面上的原点 `(s, t) = (0, 0)`。
    pub origin: Vec3,
    /// 第一条边向量：`s` 从 0 到 1。
    pub edge_u: Vec3,
    /// 第二条边向量：`t` 从 0 到 1。
    pub edge_v: Vec3,
    /// 自发光 RGB（任一分量 > 0 即视作面光源）。
    pub emission: Vec3,
    /// 反照率 / 镜面染色 RGB。
    pub color: Vec3,
    /// 表面散射材质（解析场景里只会是漫反射或镜面）。
    pub material: Material,
}

impl Quad {
    /// 创建一个不发光的 Quad。
    pub fn new(origin: Vec3, edge_u: Vec3, edge_v: Vec3, color: Vec3, material: Material) -> Self {
        Self {
            origin,
            edge_u,
            edge_v,
            emission: Vec3::ZERO,
            color,
            material,
        }
    }

    /// 未归一化的面积法线 `edge_u × edge_v`；长度就是四边形面积。
    #[inline]
    pub fn normal_area(&self) -> Vec3 {
        self.edge_u.cross(self.edge_v)
    }

    /// 四边形面积 `|edge_u × edge_v|`。
    #[inline]
    pub fn area(&self) -> f32 {
        self.normal_area().length()
    }

    /// 单位法线。仅对非退化 Quad 有意义；没有朝向约定，渲染时总是翻向入射光线。
    #[inline]
    pub fn normal(&self) -> Vec3 {
        self.normal_area().normalize()
    }

    /// 这个 Quad 是否发光。
    #[inline]
    pub fn is_emissive(&self) -> bool {
        self.emission.x > 0.0 || self.emission.y > 0.0 || self.emission.z > 0.0
    }
}

/// 场景 = 相机 + 球体列表 + Quad 列表。
///
/// 场景文件 `*.scn` 里的 `camera`、`sphere` 与 `quad` 信息都会装进这里。
/// 界面上的「场景编辑」改的就是这份数据（在提交前会先克隆一份用于撤销）。
///
/// 求交时两类图元共享一套「统一图元下标」：先是 `[0, spheres.len())` 的球体，
/// 再是 `[spheres.len(), spheres.len() + quads.len())` 的 Quad。光源索引、
/// 最近命中与拾取都用这个下标，保证 CPU 与 GPU 的顺序契约一致。
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub camera: Camera,
    pub spheres: Vec<Sphere>,
    pub quads: Vec<Quad>,
    /// 这个场景应该用哪一套路径追踪语义（见 [`TracingMode`]）。
    pub tracing_mode: TracingMode,
    /// 该场景是否使用原版 smallpaint 的「原生」约定：把巨型墙球当切平面、漫反射
    /// 权重带原版魔法系数 0.1，并且不翻转原始法线。`tracer smallpaint` 的 `.scn`
    /// 由解析器设为 `true`；从界面把普通 smallpt 场景切到 smallpaint 模式时此位
    /// 保持 `false`，内核会走「通用绘画感」兼容规则（面向普通 smallpt 的 0–1 反照率、
    /// 房间内视角的朝向法线、巨型球仍按真正的球面求交）。
    pub smallpaint_native: bool,
    /// 通用绘画感模式的亮度倍率（只在 `smallpaint_native == false` 时使用）。
    ///
    /// 原版 smallpaint 的亮度由「0–255 的材料颜色、发光 ×2、除以 255」共同标定；
    /// 普通 smallpt 场景的数值范围完全不同，切到绘画感时必须重新标定。界面在
    /// 切换模式时会用 CPU 低分辨率预采样估计一个倍率写入这里，CPU 与 GPU 用同一个
    /// 值（GPU 通过 `Globals.smallpaint_compat_scale` 收到）。它也会随场景一起进入
    /// 撤销历史。原生 smallpaint 场景不需要它（固定走原版的 ÷255）。
    pub smallpaint_compat_scale: f32,
}

impl Scene {
    /// 用相机和球体列表组装一个场景。
    pub fn new(camera: Camera, spheres: Vec<Sphere>) -> Self {
        Self {
            camera,
            spheres,
            quads: Vec::new(),
            tracing_mode: TracingMode::default(),
            smallpaint_native: false,
            smallpaint_compat_scale: 1.0,
        }
    }

    /// 当前场景是否可以使用 `mode` 这套路径追踪语义。
    ///
    /// 原生 smallpaint 场景（`tracer smallpaint`）把材质颜色写成 0–255、光源是半径
    /// 0.0001 的点光源，这些约定只和 [`TracingMode::SmallpaintPainterly`] 配套。
    /// 若强行走显式/经典 smallpt：材质色大于 1 会让经典模式超过 5 次弹射后的俄罗斯
    /// 轮盘概率 `p = max(color)` 恒大于 1，路径几乎必然走到 1024 层保险丝；而经典模式
    /// 又不采样光源，几乎不可能随机撞中那颗点光源，结果既慢又全黑。因此界面必须用
    /// 本方法拦截，而不是把三种模式无条件开放给所有场景。
    pub fn supports_tracing_mode(&self, mode: TracingMode) -> bool {
        !self.smallpaint_native || mode == TracingMode::SmallpaintPainterly
    }

    /// 球体数量。
    #[inline]
    pub fn sphere_count(&self) -> usize {
        self.spheres.len()
    }

    /// Quad 数量。
    #[inline]
    pub fn quad_count(&self) -> usize {
        self.quads.len()
    }

    /// 几何图元总数（球体 + Quad）。
    #[inline]
    pub fn primitive_count(&self) -> usize {
        self.spheres.len() + self.quads.len()
    }

    /// 发光图元（球体 + Quad）的数量。
    pub fn emissive_count(&self) -> usize {
        let spheres = self
            .spheres
            .iter()
            .filter(|sphere| sphere.is_emissive())
            .count();
        let quads = self.quads.iter().filter(|quad| quad.is_emissive()).count();
        spheres + quads
    }

    /// 所有发光图元的统一图元下标，**按升序**排列：先球体，再 Quad。
    ///
    /// GPU 上传场景时把它写进 `light_indices` 存储缓冲，直接光采样只遍历这些下标，
    /// 不必每条漫反射弹射都扫一遍全部几何找灯（complex.scn 有 783 个球、1 盏灯）。
    /// 升序是为了和 CPU 参考实现「从头遍历、跳过不发光的」消耗随机数的顺序完全一致，
    /// 这样两边第 k 盏灯拿到的仍是同一对随机数，对拍不受影响。
    pub fn emissive_indices(&self) -> Vec<u32> {
        let quad_offset = self.spheres.len();
        let sphere_lights = self
            .spheres
            .iter()
            .enumerate()
            .filter(|(_, sphere)| sphere.is_emissive())
            .map(|(index, _)| index as u32);
        let quad_lights = self
            .quads
            .iter()
            .enumerate()
            .filter(|(_, quad)| quad.is_emissive())
            .map(|(index, _)| (quad_offset + index) as u32);
        sphere_lights.chain(quad_lights).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_codes_round_trip() {
        for material in Material::ALL {
            assert_eq!(Material::from_code(material.code()), Some(material));
        }
        assert_eq!(Material::from_code(3), None);
        assert_eq!(Material::Diffuse.code(), 0);
        assert_eq!(Material::Specular.code(), 1);
        assert_eq!(Material::Refractive.code(), 2);
    }

    #[test]
    fn emissive_check_uses_all_three_channels() {
        // 原版 viszero 的 bug 场景：只有 z 分量发光。
        let mut sphere = Sphere::new(Vec3::ZERO, 1.0, Vec3::ZERO, Material::Diffuse);
        assert!(!sphere.is_emissive());

        sphere.emission = Vec3::new(0.0, 0.0, 2.0);
        assert!(sphere.is_emissive(), "只有 z 分量发光也必须算光源");

        sphere.emission = Vec3::new(0.0, 1.0, 0.0);
        assert!(sphere.is_emissive());

        sphere.emission = Vec3::ZERO;
        assert!(!sphere.is_emissive());
    }

    #[test]
    fn scene_reports_basic_counts() {
        let scene = Scene::new(
            Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO),
            vec![
                Sphere::new(Vec3::ZERO, 1.0, Vec3::ONE, Material::Diffuse),
                Sphere {
                    emission: Vec3::new(1.0, 1.0, 1.0),
                    ..Sphere::new(Vec3::Y, 2.0, Vec3::ZERO, Material::Diffuse)
                },
            ],
        );
        assert_eq!(scene.sphere_count(), 2);
        assert_eq!(scene.emissive_count(), 1);
    }

    #[test]
    fn emissive_indices_are_ascending_and_skip_unlit_spheres() {
        let unlit = |x: f32| Sphere::new(Vec3::new(x, 0.0, 0.0), 1.0, Vec3::ONE, Material::Diffuse);
        let lit = |x: f32| Sphere {
            emission: Vec3::new(0.0, 0.0, 2.0), // 只有 z 分量发光：viszero 修正过的那种
            ..Sphere::new(Vec3::new(x, 0.0, 0.0), 1.0, Vec3::ZERO, Material::Diffuse)
        };
        let scene = Scene::new(
            Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO),
            vec![
                unlit(0.0),
                lit(1.0),
                unlit(2.0),
                lit(3.0),
                lit(4.0),
                unlit(5.0),
            ],
        );
        assert_eq!(scene.emissive_indices(), vec![1, 3, 4], "升序、只含发光球");
        assert_eq!(scene.emissive_indices().len(), scene.emissive_count());

        let dark = Scene::new(
            Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO),
            vec![unlit(0.0)],
        );
        assert!(dark.emissive_indices().is_empty());
    }

    #[test]
    fn native_smallpaint_scene_only_supports_smallpaint_tracer() {
        let native = library::find_builtin("smallpaint")
            .expect("smallpaint 内置场景应存在")
            .load();
        assert!(native.smallpaint_native);
        for mode in TracingMode::ALL {
            assert_eq!(
                native.supports_tracing_mode(mode),
                mode == TracingMode::SmallpaintPainterly,
                "原生 smallpaint 场景（0–255 量纲 + 0.0001 半径点光源）只适配 smallpaint 语义：{mode:?}"
            );
        }

        let regular = library::default_scene().load();
        assert!(!regular.smallpaint_native);
        for mode in TracingMode::ALL {
            assert!(
                regular.supports_tracing_mode(mode),
                "普通 smallpt 场景应可在三种追踪语义间切换：{mode:?}"
            );
        }
    }

    #[test]
    fn quad_geometry_and_emission_helpers_work() {
        let mut quad = Quad::new(
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(3.0, 0.0, 0.0),
            Vec3::new(0.0, 4.0, 0.0),
            Vec3::new(0.5, 0.6, 0.7),
            Material::Diffuse,
        );
        assert_eq!(quad.normal_area(), Vec3::new(0.0, 0.0, 12.0));
        assert_eq!(quad.area(), 12.0);
        assert_eq!(quad.normal(), Vec3::Z);
        assert!(!quad.is_emissive());

        quad.emission = Vec3::new(0.0, 0.0, 3.0);
        assert!(quad.is_emissive(), "Quad 的发光检查也覆盖三个通道");
    }

    #[test]
    fn emissive_indices_list_sphere_lights_before_quad_lights() {
        let mut scene = Scene::new(
            Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO),
            vec![
                Sphere::new(Vec3::ZERO, 1.0, Vec3::ONE, Material::Diffuse),
                Sphere {
                    emission: Vec3::ONE,
                    ..Sphere::new(Vec3::X, 1.0, Vec3::ZERO, Material::Diffuse)
                },
            ],
        );
        let mut dark_quad = Quad::new(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE, Material::Diffuse);
        let mut lit_quad = dark_quad.clone();
        lit_quad.emission = Vec3::splat(2.0);
        scene.quads.push(dark_quad.clone());
        scene.quads.push(lit_quad);
        dark_quad.emission = Vec3::splat(3.0);
        scene.quads.push(dark_quad);

        assert_eq!(scene.sphere_count(), 2);
        assert_eq!(scene.quad_count(), 3);
        assert_eq!(scene.primitive_count(), 5);
        assert_eq!(scene.emissive_count(), 3);
        assert_eq!(
            scene.emissive_indices(),
            vec![1, 3, 4],
            "先球体后 Quad：发光球 1；Quad 统一偏移 2，发光 Quad 下标 1、2 → 3、4"
        );
    }
}
