//! 内置场景库：把原版 SmallptGPU 的 6 个 `.scn` 场景直接编进程序。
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
    /// 与 C++ 原版逐字节相同的 `.scn` 文本。
    pub source: &'static str,
}

impl BuiltinScene {
    /// 解析这份内置文本。内置场景在测试中全部验证过，因此这里用 expect 是安全的。
    pub fn load(&self) -> Scene {
        parse_scene(self.source)
            .unwrap_or_else(|error| panic!("内置场景 `{}` 解析失败：{error}", self.id))
    }
}

/// 原版 SmallptGPU 的六个场景。顺序即界面列表顺序：第一个是默认的康奈尔盒。
pub const BUILTIN_SCENES: [BuiltinScene; 6] = [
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

    #[test]
    fn all_six_builtin_scenes_parse_with_expected_sizes() {
        let expected_counts = [
            ("cornell", 9, 1),
            ("simple", 5, 1),
            ("caustic", 3, 1),
            ("caustic3", 5, 1),
            ("cornell_large", 9, 1),
            ("complex", 783, 1),
        ];
        assert_eq!(BUILTIN_SCENES.len(), expected_counts.len());
        for (entry, (id, spheres, lights)) in BUILTIN_SCENES.iter().zip(expected_counts) {
            assert_eq!(entry.id, id);
            let scene = entry.load();
            assert_eq!(scene.sphere_count(), spheres, "场景 {id} 的球体数量不对");
            assert_eq!(scene.emissive_count(), lights, "场景 {id} 的光源数量不对");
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
    fn every_builtin_scene_has_one_emissive_light() {
        for entry in &BUILTIN_SCENES {
            let scene = entry.load();
            let lights: Vec<_> = scene.spheres.iter().filter(|s| s.is_emissive()).collect();
            assert_eq!(lights.len(), 1, "场景 {} 应有且仅有一盏灯", entry.id);
            assert!(lights[0].radius > 0.0);
        }
    }
}
