//! 场景数据模型：一台相机 + 一组球体。
//!
//! 原版 SmallptGPU 的世界里只有一种几何体——**球**。房间的墙、地板、天花板其实是
//! 半径一万的巨型球面：对相机来说，它们和平面几乎没区别。这种「万物皆球」的设定
//! 让求交代码短到可以放进教学演示里，同时仍能渲染出经典 picture。
//!
//! 本模块只描述「场景是什么」；解析文本在 [`parser`]，内置场景表在
//! [`library`]，求交和着色属于 `render` 与 CPU 参考实现。

pub mod library;
pub mod parser;

use crate::camera::Camera;
use crate::math::Vec3;

pub use library::{BUILTIN_SCENES, BuiltinOrigin, BuiltinScene, default_scene};
pub use parser::{SceneLoadError, SceneParseError, load_scene, parse_scene};

/// 球体的三种材质，对应原版枚举 `DIFF / SPEC / REFR` 以及 `.scn` 文件里的数字。
///
/// 材质只决定「光线碰到表面后往哪走」；发光是每个球体独立的属性
/// （`Sphere::emission`），并不单独占用一种材质类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Material {
    /// 理想漫反射（`DIFF`，编号 0）：光线在法线所在一侧按余弦分布随机散射。
    #[default]
    Diffuse = 0,
    /// 理想镜面（`SPEC`，编号 1）：按镜面反射方向继续前进。
    Specular = 1,
    /// 理想电介质（`REFR`，编号 2）：玻璃，按菲涅耳概率选择反射或折射。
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
            Material::Diffuse => "粗糙表面：按余弦加权在半球内随机散射，颜色乘进光线能量",
            Material::Specular => "完美镜子：沿镜面反射方向继续前进，颜色乘进光线能量",
            Material::Refractive => "玻璃：按菲涅耳反射率概率选择反射或折射，折射率 1.5",
        }
    }
}

/// 场景使用的路径追踪语义。
///
/// 默认的 [`TracingMode::ExplicitLights`] 是 SmallptGPU 的算法：漫反射点显式采样所有发光球，
/// 并只在「上一次弹射是镜面」时把命中发光体的能量加进画面。原版 smallpt 的
/// [`TracingMode::ClassicSmallpt`] 则不给漫反射做直接光采样：路径靠随机弹射命中发光体，
/// 发光不按上一次弹射类型门控，超过 5 次弹射后用俄罗斯轮盘决定是否继续。
/// [`TracingMode::SmallpaintPainterly`] 是另一个教学项目 smallpaint 的「画家笔触」内核：
/// 它刻意保留原版两个采样 bug（两个 Halton 维度完全相关、半球样本没有转进法线坐标系也
/// 没有归一化），因此**不是**无偏的路径追踪。
///
/// 前两种 smallpt 语义都是无偏的，但同一个场景在两种算法下观感会明显不同。Kevin Beason 的
/// `extraScenes.txt` 是为原版 smallpt 写的（大量使用内向发光的天空球和近完美镜面），
/// 所以那八个内置场景用 `tracer smallpt` 显式选择经典语义；其余场景保持默认。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum TracingMode {
    /// SmallptGPU 的显式光采样算法（本项目默认，原有六个场景都用它）。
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

/// 场景 = 相机 + 球体列表。
///
/// 场景文件 `*.scn` 里的 `camera` 与 `sphere` 信息都会装进这里。
/// 界面上的「场景编辑」改的就是这份数据（在提交前会先克隆一份用于撤销）。
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub camera: Camera,
    pub spheres: Vec<Sphere>,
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
            tracing_mode: TracingMode::default(),
            smallpaint_native: false,
            smallpaint_compat_scale: 1.0,
        }
    }

    /// 球体数量。
    #[inline]
    pub fn sphere_count(&self) -> usize {
        self.spheres.len()
    }

    /// 发光球体的数量。
    pub fn emissive_count(&self) -> usize {
        self.spheres
            .iter()
            .filter(|sphere| sphere.is_emissive())
            .count()
    }

    /// 所有发光球在 `spheres` 里的下标，**按升序**排列。
    ///
    /// GPU 上传场景时把它写进 `light_indices` 存储缓冲，直接光采样只遍历这些下标，
    /// 不必每条漫反射弹射都扫一遍全部球找灯（complex.scn 有 783 个球、1 盏灯）。
    /// 升序是为了和 CPU 参考实现「从头遍历、跳过不发光的」消耗随机数的顺序完全一致，
    /// 这样两边第 k 盏灯拿到的仍是同一对随机数，对拍不受影响。
    pub fn emissive_indices(&self) -> Vec<u32> {
        self.spheres
            .iter()
            .enumerate()
            .filter(|(_, sphere)| sphere.is_emissive())
            .map(|(index, _)| index as u32)
            .collect()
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
}
