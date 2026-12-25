//! 内置场景库：把原版 SmallptGPU 的 6 个 `.scn` 场景与 Kevin Beason 的 9 个
//! extraScenes 场景（8 个原声明 + 1 个按站点参考图重建的 vista 对照）一起编进程序。
//!
//! 用 `include_str!` 嵌入的好处是：无论从哪个目录双击启动程序，内置场景都找得到，
//! 不会出现原版那种「必须先 `cd` 到 scenes 目录」的问题。
//! 用户仍然可以随时通过界面打开磁盘上的任意 `.scn` 文件。

use super::Scene;
use super::parser::parse_scene;

/// 一个内置场景的说明卡片 + 原始文本。
#[derive(Debug)]
pub struct BuiltinScene {
    /// 稳定的内部标识（用于记住当前选择、生成默认文件名）。
    pub id: &'static str,
    /// 界面上显示的中文标题。
    pub title: &'static str,
    /// 场景选择按钮上用的短标题（受侧栏宽度限制）。
    pub short_title: &'static str,
    /// 一句话介绍，帮助学习者挑选场景。
    pub blurb: &'static str,
    /// 编进二进制的 `.scn` 文本。前六个与 SmallptGPU 的 `.scn` 逐字节相同；
    /// 后九个来自 Kevin Beason 的 extraScenes：8 个把 `extraScenes.txt` 的 C++ 表达式
    /// 求值后写成；vista 按作者站点参考图重建，`vista_declaration` 则保留声明原版。
    pub source: &'static str,
}

impl BuiltinScene {
    /// 解析这份内置文本。内置场景在测试中全部验证过，因此这里用 expect 是安全的。
    pub fn load(&self) -> Scene {
        parse_scene(self.source)
            .unwrap_or_else(|error| panic!("内置场景 `{}` 解析失败：{error}", self.id))
    }
}

/// 15 个内置场景。顺序即界面列表顺序：前六个来自原版 SmallptGPU；接着八个来自
/// Kevin Beason 的 [extraScenes.txt](http://www.kevinbeason.com/smallpt/extraScenes.txt)
/// （其中 vista 按站点参考图重建），最后是声明原版的 vista 对照。
/// 第一个仍是默认的康奈尔盒。
pub const BUILTIN_SCENES: [BuiltinScene; 15] = [
    BuiltinScene {
        id: "cornell",
        title: "康奈尔盒",
        short_title: "康奈尔盒",
        blurb: "经典起点：红绿漫反射墙、镜面球、玻璃球，加上顶部白色面光。",
        source: include_str!("../../scenes/cornell.scn"),
    },
    BuiltinScene {
        id: "simple",
        title: "三原色球",
        short_title: "三原色球",
        blurb: "大地面上的红、绿、蓝三颗漫反射球，头顶一盏白色灯，适合观察色溢。",
        source: include_str!("../../scenes/simple.scn"),
    },
    BuiltinScene {
        id: "caustic",
        title: "焦散 · 玻璃球",
        short_title: "玻璃球",
        blurb: "一颗透明玻璃球把顶光折射并汇聚到地面，观察焦散的好例子。",
        source: include_str!("../../scenes/caustic.scn"),
    },
    BuiltinScene {
        id: "caustic3",
        title: "焦散 · 三色玻璃",
        short_title: "三色玻璃",
        blurb: "红、绿、蓝三颗折射球，用来观察介质的染色与聚光。",
        source: include_str!("../../scenes/caustic3.scn"),
    },
    BuiltinScene {
        id: "cornell_large",
        title: "康奈尔盒 · 宽厅",
        short_title: "宽厅",
        blurb: "把康奈尔盒的墙壁和相机一同拉远，看看同一套光照在更大空间里的效果。",
        source: include_str!("../../scenes/cornell_large.scn"),
    },
    BuiltinScene {
        id: "complex",
        title: "复杂花园 · 783 球",
        short_title: "复杂花园",
        blurb: "原版自带的压力测试：由不同大小的球递归堆成的花园，只有一个发光球。球体很多，建议用 640×480 或更低的分辨率。",
        source: include_str!("../../scenes/complex.scn"),
    },
    BuiltinScene {
        id: "sky",
        title: "天空 · 镜球与玻璃",
        short_title: "天空镜球",
        blurb: "作者 extraScenes 的 sky：Picogen 启发的天空穹顶、两轮巨大暖色天光，以及一镜两玻璃三颗球。",
        source: include_str!("../../scenes/sky.scn"),
    },
    BuiltinScene {
        id: "nightsky",
        title: "夜空 · 月亮与星",
        short_title: "夜空星光",
        blurb: "作者 extraScenes 的 nightsky：月亮与三颗星照亮池塘、山丘和小屋。",
        source: include_str!("../../scenes/nightsky.scn"),
    },
    BuiltinScene {
        id: "island",
        title: "岛屿 · 海与晨光",
        short_title: "海岛日出",
        blurb: "作者 extraScenes 的 island：水、陆地、岛屿与草地四层球体，太阳在远方升起。",
        source: include_str!("../../scenes/island.scn"),
    },
    BuiltinScene {
        id: "vista",
        title: "远景 · 山湖云（站点参考图）",
        short_title: "山湖远景",
        blurb: "作者站点 vista.png 的暮色山湖：雪山、云朵、水面与草地；按官方参考图重建的 22 球版本（无玻璃球）。",
        source: include_str!("../../scenes/vista.scn"),
    },
    BuiltinScene {
        id: "overlap",
        title: "重叠 · 镜面球内",
        short_title: "重叠球体",
        blurb: "作者 extraScenes 的 overlap：三颗相互交叠的球，站在半径 300 的镜面球里看玻璃与暖灯。",
        source: include_str!("../../scenes/overlap.scn"),
    },
    BuiltinScene {
        id: "wada",
        title: "wada · 彩色镜厅 (R=60)",
        short_title: "镜厅 I",
        blurb: "作者 extraScenes 的 wada：五颗 R=60 球围成的彩色镜厅；相机位于玻璃前球内部。",
        source: include_str!("../../scenes/wada.scn"),
    },
    BuiltinScene {
        id: "wada2",
        title: "wada2 · 蓝调镜厅 (R=120)",
        short_title: "镜厅 II",
        blurb: "作者 extraScenes 的 wada2：R=120 的蓝调镜厅，球体自带微弱冷色发光。",
        source: include_str!("../../scenes/wada2.scn"),
    },
    BuiltinScene {
        id: "forest",
        title: "森林 · 镜墙与白昼",
        short_title: "森林",
        blurb: "作者 extraScenes 的 forest：白昼、镜面围墙与三层树冠的森林。",
        source: include_str!("../../scenes/forest.scn"),
    },
    BuiltinScene {
        id: "vista_declaration",
        title: "远景 · 山湖云（extraScenes 声明原版）",
        short_title: "山湖声明",
        blurb: "extraScenes.txt 里 vista 的声明原版（24 球，蓝灰天空与透明球）。它与作者站点 vista.png 不一致，保留作对照。",
        source: include_str!("../../scenes/vista_declaration.scn"),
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

    /// (id, 球数, 光源数, 标称 fov 度数, 射线起点前移距离)。前 6 个是原版 SmallptGPU 场景；
    /// 后 9 个来自作者 extraScenes（vista 按站点图重建，vista_declaration 保留声明原版），
    /// fov 29.421383° 对应 smallpt 原版的 0.5135 rad。除 overlap 用默认 0.1 以复现作者
    /// 参考图外，其余 extraScenes 用原版的 140。
    const EXPECTED: [(&str, usize, usize, f32, f32); 15] = [
        ("cornell", 9, 1, 45.0, 0.1),
        ("simple", 5, 1, 45.0, 0.1),
        ("caustic", 3, 1, 45.0, 0.1),
        ("caustic3", 5, 1, 45.0, 0.1),
        ("cornell_large", 9, 1, 45.0, 0.1),
        ("complex", 783, 1, 45.0, 0.1),
        ("sky", 9, 4, 29.421383, 140.0),
        ("nightsky", 12, 5, 29.421383, 140.0),
        ("island", 7, 3, 29.421383, 140.0),
        ("vista", 22, 2, 29.421383, 140.0),
        ("overlap", 3, 1, 29.421383, 0.1),
        ("wada", 7, 1, 29.421383, 140.0),
        ("wada2", 5, 3, 29.421383, 140.0),
        ("forest", 13, 1, 29.421383, 140.0),
        ("vista_declaration", 24, 2, 29.421383, 140.0),
    ];

    #[test]
    fn all_builtin_scenes_parse_with_expected_sizes() {
        assert_eq!(BUILTIN_SCENES.len(), EXPECTED.len());
        for (index, (entry, (id, spheres, lights, fov, offset))) in
            BUILTIN_SCENES.iter().zip(EXPECTED).enumerate()
        {
            assert_eq!(entry.id, id);
            let scene = entry.load();
            assert_eq!(scene.sphere_count(), spheres, "场景 {id} 的球体数量不对");
            assert_eq!(scene.emissive_count(), lights, "场景 {id} 的光源数量不对");
            assert!(
                (scene.camera.fov_degrees - fov).abs() < 1.0e-5,
                "场景 {id} 的 fov 应为 {fov}，实际 {}",
                scene.camera.fov_degrees
            );
            assert!(
                (scene.camera.ray_start_offset - offset).abs() < 1.0e-5,
                "场景 {id} 的 ray_start_offset 应为 {offset}，实际 {}",
                scene.camera.ray_start_offset
            );
            let expected_mode = if index < 6 {
                crate::scene::TracingMode::ExplicitLights
            } else {
                crate::scene::TracingMode::ClassicSmallpt
            };
            assert_eq!(
                scene.tracing_mode, expected_mode,
                "场景 {id} 的追踪语义不对"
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
    fn every_builtin_scene_has_a_positive_radius_light() {
        for entry in &BUILTIN_SCENES {
            let scene = entry.load();
            let lights: Vec<_> = scene.spheres.iter().filter(|s| s.is_emissive()).collect();
            assert!(!lights.is_empty(), "场景 {} 至少应有一盏灯", entry.id);
            assert!(lights.iter().all(|light| light.radius > 0.0));
        }
    }

    #[test]
    fn extra_scene_expressions_were_evaluated_faithfully() {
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
        let forward = (wada.camera.target - wada.camera.origin).normalize();
        let ray_start = wada.camera.origin + forward * wada.camera.ray_start_offset;
        let distance = (ray_start - front_glass.center).length();
        assert!(
            distance < front_glass.radius,
            "wada 的射线起点必须像原版那样前移 140、落在玻璃前球内部（距球心 {distance}）"
        );
    }
}
