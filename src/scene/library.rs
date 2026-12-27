//! 内置场景库，按作者/来源分成五组：
//! - 6 个 [`BuiltinOrigin::BucciarelliSmallptGpu`]：David Bucciarelli 的 SmallptGPU
//!   v1.6 / SmallptGPU2 v2.0 分发包自带的 `scenes/*.scn`（社区 OpenCL 移植，**不是**
//!   Kevin Beason 本人写的场景）；
//! - 1 个 [`BuiltinOrigin::BeasonSmallpt`]：Kevin Beason `smallpt.cpp` 里自带的原始
//!   Cornell Box；
//! - 9 个 [`BuiltinOrigin::BeasonExtraScenes`]：Kevin Beason `extraScenes.txt` 的 8 个
//!   声明（含 vista）外加保留声明原版的 vista 对照；
//! - 1 个 [`BuiltinOrigin::ZsolnaiSmallpaint`]：Károly Zsolnai-Fehér 的 smallpaint
//!   painterly 原作场景（2026-12-20 才在 GitHub 官方公开）。
//! - 1 个 [`BuiltinOrigin::ProjectQuadDemo`]：本项目为演示有限面积平面与矩形面光源
//!   原创的 Cornell 风格示例，不属于任何原作者场景。
//!
//! 用 `include_str!` 嵌入的好处是：无论从哪个目录双击启动程序，内置场景都找得到，
//! 不会出现原版那种「必须先 `cd` 到 scenes 目录」的问题。
//! 用户仍然可以随时通过界面打开磁盘上的任意 `.scn` 文件。

use super::Scene;
use super::parser::parse_scene;

/// 内置场景的作者与来源分组。
///
/// 关键区分：SmallptGPU / SmallptGPU2 是 Kevin Beason 主页 Ports 栏链接的**社区衍生
/// 项目**（作者 David Bucciarelli）。它的 6 个 `.scn` 文件不是 Kevin Beason 的声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinOrigin {
    /// Kevin Beason `smallpt.cpp` 源码里自带的原始 Cornell Box 场景。
    BeasonSmallpt,
    /// 据 Kevin Beason `extraScenes.txt` 与作者站点材料整理的 extra 场景分组：
    /// 8 个声明场景（vista 声明另保留为 `vista_declaration`）以及按站点参考图重建的 `vista`。
    BeasonExtraScenes,
    /// David Bucciarelli 的 SmallptGPU v1.6 / SmallptGPU2 v2.0 分发包自带 `.scn`。
    BucciarelliSmallptGpu,
    /// Károly Zsolnai-Fehér 的 smallpaint（2010）的原作场景；MITNC-1.0。
    ZsolnaiSmallpaint,
    /// 本项目为演示 Quad 与矩形面光源原创的示例场景。
    ProjectQuadDemo,
}

impl BuiltinOrigin {
    /// 界面/文档里的一行作者与出处说明。
    pub const fn label(self) -> &'static str {
        match self {
            Self::BeasonSmallpt => "Kevin Beason · smallpt.cpp 原版",
            Self::BeasonExtraScenes => "Kevin Beason · extraScenes.txt",
            Self::BucciarelliSmallptGpu => "David Bucciarelli · SmallptGPU（社区移植）",
            Self::ZsolnaiSmallpaint => "Károly Zsolnai-Fehér · smallpaint（绘画感 bug）",
            Self::ProjectQuadDemo => "本项目 · Quad 有限平面示例",
        }
    }

    /// 是否属于 Kevin Beason 本人给出的场景（`smallpt.cpp` 或 `extraScenes.txt`）。
    pub const fn is_beason(self) -> bool {
        matches!(self, Self::BeasonSmallpt | Self::BeasonExtraScenes)
    }
}

/// 一个内置场景的说明卡片 + 原始文本。
#[derive(Debug)]
pub struct BuiltinScene {
    /// 稳定的内部标识（用于记住当前选择、生成默认文件名）。
    pub id: &'static str,
    /// 界面上显示的中文标题。
    pub title: &'static str,
    /// 场景选择按钮上用的短标题（受侧栏宽度限制）。
    pub short_title: &'static str,
    /// 作者与来源分组：区分 Kevin Beason 的原文和社区衍生项目。
    pub origin: BuiltinOrigin,
    /// 一句话介绍，帮助学习者挑选场景。
    pub blurb: &'static str,
    /// 编进二进制的 `.scn` 文本。前六个与 David Bucciarelli 的 SmallptGPU v1.6 /
    /// SmallptGPU2 v2.0 分发包里的 `.scn` 逐字节相同；`smallpt_cornell` 按 Kevin
    /// Beason `smallpt.cpp` 原样写成；接着九个属于 Kevin 的 extraScenes 分组：
    /// 8 个声明场景把 `extraScenes.txt` 的 C++ 表达式按 double 求值后写成（其中 vista
    /// 声明对应 `vista_declaration`），另一个 `vista` 是按作者站点参考图重建的对照版；
    /// `smallpaint` 来自 Károly Zsolnai-Fehér 的原作场景，`quad_cornell` 为本项目原创。
    pub source: &'static str,
}

impl BuiltinScene {
    /// 解析这份内置文本。内置场景在测试中全部验证过，因此这里用 expect 是安全的。
    pub fn load(&self) -> Scene {
        parse_scene(self.source)
            .unwrap_or_else(|error| panic!("内置场景 `{}` 解析失败：{error}", self.id))
    }
}

/// 18 个内置场景。顺序：前六个是 David Bucciarelli 的 SmallptGPU/SmallptGPU2 自带场景
/// （社区衍生项目）；随后是 Kevin Beason 的 [extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt)
/// 的 8 个场景（其中 vista 按站点参考图重建、末尾附声明原版对照）；最后是
/// Kevin Beason `smallpt.cpp` 自带的 original Cornell Box、Károly Zsolnai-Fehér
/// 的 smallpaint 绘画感场景，以及本项目新增的 Quad 有限平面示例。
/// 第一个仍是默认的 SmallptGPU 版康奈尔盒，**不是** Kevin 的原始默认场景。
pub const BUILTIN_SCENES: [BuiltinScene; 18] = [
    BuiltinScene {
        id: "cornell",
        title: "康奈尔盒 · SmallptGPU 版",
        short_title: "康奈尔盒",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "SmallptGPU 自带的改版康奈尔盒（相机 205.6、灯半径 7、镜面颜色 .9），不是 Kevin Beason 的 smallpt.cpp 原版。",
        source: include_str!("../../scenes/cornell.scn"),
    },
    BuiltinScene {
        id: "simple",
        title: "三原色球",
        short_title: "三原色球",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "大地面上的红、绿、蓝三颗漫反射球，头顶一盏白色灯，适合观察色溢。",
        source: include_str!("../../scenes/simple.scn"),
    },
    BuiltinScene {
        id: "caustic",
        title: "焦散 · 玻璃球",
        short_title: "玻璃球",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "一颗透明玻璃球把顶光折射并汇聚到地面，观察焦散的好例子。",
        source: include_str!("../../scenes/caustic.scn"),
    },
    BuiltinScene {
        id: "caustic3",
        title: "焦散 · 三色玻璃",
        short_title: "三色玻璃",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "红、绿、蓝三颗折射球，用来观察介质的染色与聚光。",
        source: include_str!("../../scenes/caustic3.scn"),
    },
    BuiltinScene {
        id: "cornell_large",
        title: "康奈尔盒 · 宽厅",
        short_title: "宽厅",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "SmallptGPU 自带的宽厅版康奈尔盒：把右墙、前墙外移并把相机后移，看同一套光照在更大空间里的效果。",
        source: include_str!("../../scenes/cornell_large.scn"),
    },
    BuiltinScene {
        id: "complex",
        title: "复杂花园 · 783 球",
        short_title: "复杂花园",
        origin: BuiltinOrigin::BucciarelliSmallptGpu,
        blurb: "SmallptGPU 自带的压力测试：由不同大小的球递归堆成的花园（scene_build_complex.pl 生成），只有一个发光球。建议用 640×480 或更低的分辨率。",
        source: include_str!("../../scenes/complex.scn"),
    },
    BuiltinScene {
        id: "sky",
        title: "天空 · 镜球与玻璃",
        short_title: "天空镜球",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 sky：Picogen 启发的天空穹顶、两轮巨大暖色天光，以及一镜两玻璃三颗球。",
        source: include_str!("../../scenes/sky.scn"),
    },
    BuiltinScene {
        id: "nightsky",
        title: "夜空 · 月亮与星",
        short_title: "夜空星光",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 nightsky：月亮与三颗星照亮池塘、山丘和小屋。",
        source: include_str!("../../scenes/nightsky.scn"),
    },
    BuiltinScene {
        id: "island",
        title: "岛屿 · 海与晨光",
        short_title: "海岛日出",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 island：水、陆地、岛屿与草地四层球体，太阳在远方升起。",
        source: include_str!("../../scenes/island.scn"),
    },
    BuiltinScene {
        id: "vista",
        title: "远景 · 山湖云（站点参考图）",
        short_title: "山湖远景",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes 的 vista 站点参考图重建版：暮色山湖，雪山、云朵、水面与草地；按官方参考图重建的 22 球版本（无前景玻璃装饰球，水面仍为折射材质 2）。",
        source: include_str!("../../scenes/vista.scn"),
    },
    BuiltinScene {
        id: "overlap",
        title: "重叠 · 镜面球内",
        short_title: "重叠球体",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 overlap：三颗逐层嵌套的球——半径 28 的光源位于半径 150 的玻璃球内，二者又都在半径 300 的镜面球内。",
        source: include_str!("../../scenes/overlap.scn"),
    },
    BuiltinScene {
        id: "wada",
        title: "wada · 彩色镜厅 (R=60)",
        short_title: "镜厅 I",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 wada：五颗 R=60 球围成的彩色镜厅；相机沿视线前移 140 后的射线起点位于玻璃前球内部。",
        source: include_str!("../../scenes/wada.scn"),
    },
    BuiltinScene {
        id: "wada2",
        title: "wada2 · 蓝调镜厅 (R=120)",
        short_title: "镜厅 II",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 wada2：R=120 的蓝调镜厅，红、绿、蓝三颗彩色镜面球带微弱冷色自发光。",
        source: include_str!("../../scenes/wada2.scn"),
    },
    BuiltinScene {
        id: "forest",
        title: "森林 · 镜墙与白昼",
        short_title: "森林",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "Kevin Beason extraScenes.txt 的 forest：白昼、镜面围墙与三层树冠的森林。",
        source: include_str!("../../scenes/forest.scn"),
    },
    BuiltinScene {
        id: "vista_declaration",
        title: "远景 · 山湖云（extraScenes 声明原版）",
        short_title: "山湖声明",
        origin: BuiltinOrigin::BeasonExtraScenes,
        blurb: "extraScenes.txt 里 vista 的声明原版（24 球，蓝灰天空与透明球）。它与作者站点 vista.png 不一致，保留作对照。",
        source: include_str!("../../scenes/vista_declaration.scn"),
    },
    BuiltinScene {
        id: "smallpt_cornell",
        title: "smallpt 原版 · 康奈尔盒",
        short_title: "smallpt 原版",
        origin: BuiltinOrigin::BeasonSmallpt,
        blurb: "Kevin Beason smallpt.cpp 自带的原始 Cornell Box：0.5135 rad 旧式成像平面缩放（并非实际视场角）、140 起点前移、半径 600 的大面光与 .999 的镜面/玻璃球。",
        source: include_str!("../../scenes/smallpt_cornell.scn"),
    },
    BuiltinScene {
        id: "smallpaint",
        title: "smallpaint · 绘画感",
        short_title: "smallpaint 绘画感",
        origin: BuiltinOrigin::ZsolnaiSmallpaint,
        blurb: "Károly Zsolnai-Fehér 的 smallpaint 原作场景与画家笔触：两个相关的 Halton 维度、没有转进法线坐标系的半球采样，再加上未归一化的光线方向。这是有意复刻的采样 bug，不是无偏渲染。",
        source: include_str!("../../scenes/smallpaint.scn"),
    },
    BuiltinScene {
        id: "quad_cornell",
        title: "有限平面康奈尔盒 · Quad",
        short_title: "平面康奈尔",
        origin: BuiltinOrigin::ProjectQuadDemo,
        blurb: "本项目原创的 Quad 示例：用有限面积平行四边形拼出房间与带灯口的天花板，一块发光 Quad 当矩形面光源，再放入镜面球与玻璃球。",
        source: include_str!("../../scenes/quad_cornell.scn"),
    },
];

/// 默认打开的场景（列表里的第一个：康奈尔盒）。
pub fn default_scene() -> &'static BuiltinScene {
    &BUILTIN_SCENES[0]
}

/// 按 id 查找内置场景。
pub fn find_builtin(id: &str) -> Option<&'static BuiltinScene> {
    BUILTIN_SCENES.iter().find(|entry| entry.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (id, 球数, Quad 数, 光源数, 标称 fov 度数, 射线起点前移距离)。
    /// 前 6 个是 David Bucciarelli 的 SmallptGPU/SmallptGPU2 自带场景；接着 9 个是
    /// Kevin Beason 的 extraScenes（vista 按站点图重建，vista_declaration 保留声明原版）；
    /// 接着是 Kevin Beason smallpt.cpp 自带的原始 Cornell Box、Károly Zsolnai-Fehér
    /// 的 smallpaint 绘画感场景，最后是本项目新增的 Quad 有限平面示例。
    /// fov 29.421383° 对应 smallpt 原版的 0.5135 rad。除 overlap 用默认 0.1 以复现作者
    /// 参考图外，其余 extraScenes 用原版的 140。
    const EXPECTED: [(&str, usize, usize, usize, f32, f32); 18] = [
        ("cornell", 9, 0, 1, 45.0, 0.1),
        ("simple", 5, 0, 1, 45.0, 0.1),
        ("caustic", 3, 0, 1, 45.0, 0.1),
        ("caustic3", 5, 0, 1, 45.0, 0.1),
        ("cornell_large", 9, 0, 1, 45.0, 0.1),
        ("complex", 783, 0, 1, 45.0, 0.1),
        ("sky", 9, 0, 4, 29.421383, 140.0),
        ("nightsky", 12, 0, 5, 29.421383, 140.0),
        ("island", 7, 0, 3, 29.421383, 140.0),
        ("vista", 22, 0, 2, 29.421383, 140.0),
        ("overlap", 3, 0, 1, 29.421383, 0.1),
        ("wada", 7, 0, 1, 29.421383, 140.0),
        ("wada2", 5, 0, 3, 29.421383, 140.0),
        ("forest", 13, 0, 1, 29.421383, 140.0),
        ("vista_declaration", 24, 0, 2, 29.421383, 140.0),
        ("smallpt_cornell", 9, 0, 1, 29.421383, 140.0),
        ("smallpaint", 10, 0, 1, 114.59156, 0.0),
        ("quad_cornell", 2, 9, 1, 47.465378, 0.1),
    ];

    #[test]
    fn all_builtin_scenes_parse_with_expected_sizes() {
        assert_eq!(BUILTIN_SCENES.len(), EXPECTED.len());
        for (index, (entry, (id, spheres, quads, lights, fov, offset))) in
            BUILTIN_SCENES.iter().zip(EXPECTED).enumerate()
        {
            assert_eq!(entry.id, id);
            let scene = entry.load();
            assert_eq!(scene.sphere_count(), spheres, "场景 {id} 的球体数量不对");
            assert_eq!(scene.quad_count(), quads, "场景 {id} 的 Quad 数量不对");
            assert_eq!(scene.emissive_count(), lights, "场景 {id} 的光源数量不对");
            assert!(
                (scene.camera.legacy_fov_degrees() - fov).abs() < 1.0e-5,
                "场景 {id} 的旧式 fov 应为 {fov}，实际 {}",
                scene.camera.legacy_fov_degrees()
            );
            assert!(
                (scene.camera.ray_start_offset - offset).abs() < 1.0e-5,
                "场景 {id} 的 ray_start_offset 应为 {offset}，实际 {}",
                scene.camera.ray_start_offset
            );
            let expected_mode = if index < 6 || id == "quad_cornell" {
                crate::scene::TracingMode::ExplicitLights
            } else if id == "smallpaint" {
                crate::scene::TracingMode::SmallpaintPainterly
            } else {
                crate::scene::TracingMode::ClassicSmallpt
            };
            assert_eq!(
                scene.tracing_mode, expected_mode,
                "场景 {id} 的追踪语义不对"
            );
            assert_eq!(
                scene.smallpaint_native,
                id == "smallpaint",
                "只有内置 smallpaint 场景使用原版 smallpaint 的原生亮度/平面约定"
            );
            assert!(scene.camera.origin.is_finite());
        }
    }

    #[test]
    fn ids_are_unique_and_default_is_cornell() {
        let mut ids: Vec<&str> = BUILTIN_SCENES.iter().map(|entry| entry.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), BUILTIN_SCENES.len());
        assert_eq!(default_scene().id, "cornell");
        assert!(find_builtin("complex").is_some());
        assert!(find_builtin("no-such-scene").is_none());
    }

    #[test]
    fn builtin_origins_keep_author_and_community_projects_apart() {
        let ids_with = |origin: BuiltinOrigin| -> Vec<&'static str> {
            BUILTIN_SCENES
                .iter()
                .filter(|entry| entry.origin == origin)
                .map(|entry| entry.id)
                .collect()
        };
        assert_eq!(
            ids_with(BuiltinOrigin::BucciarelliSmallptGpu),
            [
                "cornell",
                "simple",
                "caustic",
                "caustic3",
                "cornell_large",
                "complex"
            ],
            "SmallptGPU 的 6 个场景是社区移植项目自带，不是 Kevin Beason 的声明"
        );
        assert_eq!(ids_with(BuiltinOrigin::BeasonSmallpt), ["smallpt_cornell"]);
        assert_eq!(
            ids_with(BuiltinOrigin::BeasonExtraScenes),
            [
                "sky",
                "nightsky",
                "island",
                "vista",
                "overlap",
                "wada",
                "wada2",
                "forest",
                "vista_declaration"
            ]
        );
        assert_eq!(
            ids_with(BuiltinOrigin::ZsolnaiSmallpaint),
            ["smallpaint"],
            "smallpaint 是 Károly Zsolnai-Fehér 的另一条教学渲染器支线"
        );
        assert_eq!(
            ids_with(BuiltinOrigin::ProjectQuadDemo),
            ["quad_cornell"],
            "Quad 示例是本项目原创的演示场景，不属于原作者材料"
        );
        assert!(!find_builtin("cornell").unwrap().origin.is_beason());
        assert!(find_builtin("smallpt_cornell").unwrap().origin.is_beason());
        assert!(!find_builtin("smallpaint").unwrap().origin.is_beason());
    }

    #[test]
    fn smallpt_cornell_uses_the_original_smallpt_cpp_scene() {
        let scene = find_builtin("smallpt_cornell").unwrap().load();
        // 原版 smallpt.cpp：半径 600、发光 12 的大面光，以及 .999 的镜面/玻璃颜色。
        assert_eq!(scene.spheres[8].radius, 600.0);
        assert_eq!(scene.spheres[8].center.y, 681.33);
        assert_eq!(scene.spheres[8].emission.x, 12.0);
        assert_eq!(scene.spheres[6].color.x, 0.999);
        assert_eq!(scene.spheres[7].color.x, 0.999);
        assert_eq!(scene.camera.origin.z, 295.6);
        assert_eq!(scene.camera.ray_start_offset, 140.0);
        assert_eq!(
            scene.tracing_mode,
            crate::scene::TracingMode::ClassicSmallpt
        );

        // 它与排在第一位的 SmallptGPU 改版确实不是同一份场景（相机/光源/镜面颜色均不同）。
        let gpu_cornell = default_scene().load();
        assert!(gpu_cornell.camera.origin.z < scene.camera.origin.z);
        assert_eq!(gpu_cornell.spheres[8].radius, 7.0);
        assert_eq!(gpu_cornell.spheres[6].color.x, 0.9);
    }

    #[test]
    fn cornell_has_expected_mixed_materials() {
        use crate::scene::Material;
        let scene = default_scene().load();
        assert_eq!(scene.spheres[6].material, Material::Specular);
        assert_eq!(scene.spheres[7].material, Material::Refractive);
        let light = &scene.spheres[8];
        assert!(light.is_emissive());
        assert_eq!(light.emission, crate::math::Vec3::new(12.0, 12.0, 12.0));
    }

    #[test]
    fn quad_cornell_light_is_flush_with_a_split_ceiling() {
        // 灯必须和天花板齐平，天花板由 4 块绕开灯口的边框组成；否则漫反射天花板
        // 紧贴发光面会产生 1/d² 的近场奇点，显式光采样会持续出现白色萤火虫。
        let scene = find_builtin("quad_cornell").unwrap().load();
        let light = scene
            .quads
            .iter()
            .find(|quad| quad.is_emissive())
            .expect("Quad 示例应有一块发光 Quad");
        assert_eq!(light.origin.y, 100.0);
        assert_eq!(light.area(), 50.0 * 40.0);
        let ceiling_borders: Vec<_> = scene
            .quads
            .iter()
            .filter(|quad| {
                !quad.is_emissive()
                    && quad.origin.y == 100.0
                    && quad.edge_u.y == 0.0
                    && quad.edge_v.y == 0.0
            })
            .collect();
        assert_eq!(ceiling_borders.len(), 4, "天花板应切成 4 块边框");
        let ceiling_area: f32 =
            ceiling_borders.iter().map(|quad| quad.area()).sum::<f32>() + light.area();
        assert!(
            (ceiling_area - 120.0 * 120.0).abs() < 1.0e-3,
            "4 块边框 + 灯口应恰好铺满 120×120 的天花板，实际面积 {ceiling_area}"
        );
    }

    #[test]
    fn every_builtin_scene_has_a_non_degenerate_light() {
        for entry in &BUILTIN_SCENES {
            let scene = entry.load();
            let sphere_lights: Vec<_> = scene.spheres.iter().filter(|s| s.is_emissive()).collect();
            let quad_lights: Vec<_> = scene.quads.iter().filter(|q| q.is_emissive()).collect();
            assert!(
                !sphere_lights.is_empty() || !quad_lights.is_empty(),
                "场景 {} 至少应有一盏灯",
                entry.id
            );
            assert!(sphere_lights.iter().all(|light| light.radius > 0.0));
            assert!(quad_lights.iter().all(|light| light.area() > 0.0));
        }
    }

    // 只抽查三个代表场景的关键字段，防止 double→f32 换算与代表性公式回归；
    // 不是对全部 extraScenes 数值的逐项覆盖。
    #[test]
    fn extra_scene_expression_spot_checks() {
        let sky = find_builtin("sky").unwrap().load();
        assert_eq!(sky.spheres[0].radius, 1600.0);
        assert_eq!(
            sky.spheres[0].center,
            crate::math::Vec3::new(3000.0, 0.0, 6000.0)
        );
        assert_eq!(
            sky.spheres[0].emission,
            crate::math::Vec3::new(37.44, 33.696, 29.952)
        );

        let wada2 = find_builtin("wada2").unwrap().load();
        let front = &wada2.spheres[4];
        assert!(
            (front.radius - 718.51697).abs() < 1.0e-2,
            "wada2 的前球半径应由 R*2*sqrt(2/3) 的公式求得，实际 {}",
            front.radius
        );
        assert_eq!(front.center.y, 28.0);
        assert!((front.center.z + 3.3197265).abs() < 1.0e-4);

        let forest = find_builtin("forest").unwrap().load();
        assert_eq!(forest.spheres.len(), 13);
        assert_eq!(forest.spheres[1].center.y, -98.0);
        assert_eq!(forest.spheres[6].radius, 4.0);
    }

    #[test]
    fn wada_camera_is_inside_the_front_glass_sphere() {
        let wada = find_builtin("wada").unwrap().load();
        let front_glass = &wada.spheres[6];
        assert_eq!(front_glass.material, crate::scene::Material::Refractive);
        assert_eq!(wada.camera.ray_start_offset, 140.0);
        let forward = wada.camera.axes().forward;
        let ray_start = wada.camera.origin + forward * wada.camera.ray_start_offset;
        let distance = (ray_start - front_glass.center).length();
        assert!(
            distance < front_glass.radius,
            "wada 的射线起点必须像原版那样前移 140、落在玻璃前球内部（距球心 {distance}）"
        );
    }
}
