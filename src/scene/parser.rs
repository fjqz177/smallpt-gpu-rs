//! 原版 `.scn` 场景文本的解析器。
//!
//! # 文件格式（与 C++ 原版完全兼容）
//!
//! ```text
//! camera  ox oy oz  tx ty tz
//! size    n
//! sphere  rad  px py pz  er eg eb  cr cg cb  material
//! ...重复 n 行...
//! ```
//!
//! 其中 `camera` 是起点与注视点，`sphere` 依次是：
//! 半径 → 球心 → 自发光 → 颜色 → 材质编号（0 漫反射 / 1 镜面 / 2 折射）。
//!
//! 相比原版的 `fscanf`，这里做了几件对学习者更友好的事：
//!
//! - 允许空行与以 `#` 开头的注释（方便写学习笔记用的场景）；
//! - 每条错误都带**行号**和中文说明，而不是 `Failed to read sphere #37: 7`；
//! - 检查多余的/缺失的行、非法数字、未知材质、非正半径、相机与注视点重合等情况。

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::camera::Camera;
use crate::math::Vec3;

use super::{Material, Scene, Sphere};

/// 场景文本格式错误，带出错行号（从 1 开始；与某一行无关时为 `None`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneParseError {
    pub line: Option<usize>,
    pub message: String,
}

impl SceneParseError {
    fn at(line: usize, message: impl Into<String>) -> Self {
        Self {
            line: Some(line),
            message: message.into(),
        }
    }

    fn global(message: impl Into<String>) -> Self {
        Self {
            line: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for SceneParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(formatter, "第 {line} 行：{}", self.message),
            None => formatter.write_str(&self.message),
        }
    }
}

impl std::error::Error for SceneParseError {}

/// 从磁盘读取并解析场景时可能出现的错误。
#[derive(Debug)]
pub enum SceneLoadError {
    /// 打开或读取文件失败。
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// 文件读到了，但内容不符合 `.scn` 语法。
    Parse {
        path: PathBuf,
        source: SceneParseError,
    },
}

impl fmt::Display for SceneLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneLoadError::Io { path, source } => {
                write!(formatter, "无法读取场景文件 `{}`：{source}", path.display())
            }
            SceneLoadError::Parse { path, source } => {
                write!(
                    formatter,
                    "场景文件 `{}` 解析失败：{source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for SceneLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SceneLoadError::Io { source, .. } => Some(source),
            SceneLoadError::Parse { source, .. } => Some(source),
        }
    }
}

/// 允许的最大球体数量，防止畸形文件里的巨大 `size` 导致一次分配巨量内存。
pub const MAX_SPHERES: usize = 1_000_000;

/// 解析 `.scn` 文本，返回 [`Scene`]。
///
/// 语法说明与错误策略见模块顶部文档。
pub fn parse_scene(source: &str) -> Result<Scene, SceneParseError> {
    // 过滤空行与 # 注释，保留真实的「原始行号」用于报错。
    let mut lines = source.lines().enumerate().filter_map(|(index, raw)| {
        let code = raw.split('#').next().unwrap_or("").trim();
        (!code.is_empty()).then_some((index + 1, code))
    });

    // ---------- 1. camera ----------
    let (camera_line, camera_text) = lines
        .next()
        .ok_or_else(|| SceneParseError::global("场景为空：至少需要 `camera` 和 `size` 两行"))?;
    let camera_tokens: Vec<&str> = camera_text.split_whitespace().collect();
    if camera_tokens.first() != Some(&"camera") {
        return Err(SceneParseError::at(
            camera_line,
            "第一段有效内容必须是 `camera ox oy oz tx ty tz`",
        ));
    }
    if camera_tokens.len() != 7 {
        return Err(SceneParseError::at(
            camera_line,
            format!(
                "camera 需要 6 个数字（起点 3 个 + 注视点 3 个），实际有 {} 个",
                camera_tokens.len() - 1
            ),
        ));
    }
    let camera_names = [
        "相机起点 X",
        "相机起点 Y",
        "相机起点 Z",
        "注视点 X",
        "注视点 Y",
        "注视点 Z",
    ];
    let mut camera_values = [0.0_f32; 6];
    for (index, name) in camera_names.iter().enumerate() {
        camera_values[index] = parse_f32(camera_tokens[1 + index], camera_line, name)?;
    }
    let camera = Camera::new(
        Vec3::new(camera_values[0], camera_values[1], camera_values[2]),
        Vec3::new(camera_values[3], camera_values[4], camera_values[5]),
    );
    if (camera.target - camera.origin).length_sq() < 1.0e-12 {
        return Err(SceneParseError::at(
            camera_line,
            "camera 的起点与注视点重合，无法确定观察方向",
        ));
    }

    // ---------- 2. size ----------
    let (size_line, size_text) = lines
        .next()
        .ok_or_else(|| SceneParseError::at(camera_line, "camera 之后缺少 `size <球体数量>` 行"))?;
    let size_tokens: Vec<&str> = size_text.split_whitespace().collect();
    if size_tokens.first() != Some(&"size") {
        return Err(SceneParseError::at(
            size_line,
            "这里应该是 `size <球体数量>`",
        ));
    }
    if size_tokens.len() != 2 {
        return Err(SceneParseError::at(
            size_line,
            format!(
                "size 需要且只能有 1 个整数参数，实际有 {} 个",
                size_tokens.len() - 1
            ),
        ));
    }
    let sphere_count: usize = size_tokens[1].parse().map_err(|_| {
        SceneParseError::at(
            size_line,
            format!("球体数量不是合法的非负整数：`{}`", size_tokens[1]),
        )
    })?;
    if sphere_count > MAX_SPHERES {
        return Err(SceneParseError::at(
            size_line,
            format!("球体数量 {sphere_count} 超过安全上限 {MAX_SPHERES}"),
        ));
    }

    // ---------- 3. sphere × n ----------
    let mut spheres = Vec::with_capacity(sphere_count);
    for sphere_index in 0..sphere_count {
        let Some((line_no, text)) = lines.next() else {
            return Err(SceneParseError::at(
                size_line,
                format!(
                    "`size {sphere_count}` 声明了 {sphere_count} 个球体，但后面只找到 {sphere_index} 行 sphere 数据"
                ),
            ));
        };

        let mut tokens = text.split_whitespace();
        if tokens.next() != Some("sphere") {
            return Err(SceneParseError::at(
                line_no,
                format!("第 {} 个球体所在行应该以 `sphere` 开头", sphere_index + 1),
            ));
        }
        let args: Vec<&str> = tokens.collect();
        if args.len() != 11 {
            return Err(SceneParseError::at(
                line_no,
                format!(
                    "sphere 需要 11 个数字（半径 1 + 位置 3 + 发光 3 + 颜色 3 + 材质 1），实际有 {} 个",
                    args.len()
                ),
            ));
        }

        let radius = parse_f32(args[0], line_no, "半径 rad")?;
        if radius <= 0.0 {
            return Err(SceneParseError::at(
                line_no,
                format!("球体半径必须大于 0，当前为 {radius}"),
            ));
        }

        let position = Vec3::new(
            parse_f32(args[1], line_no, "球心 X")?,
            parse_f32(args[2], line_no, "球心 Y")?,
            parse_f32(args[3], line_no, "球心 Z")?,
        );
        let emission = Vec3::new(
            parse_f32(args[4], line_no, "发光 R")?,
            parse_f32(args[5], line_no, "发光 G")?,
            parse_f32(args[6], line_no, "发光 B")?,
        );
        let color = Vec3::new(
            parse_f32(args[7], line_no, "颜色 R")?,
            parse_f32(args[8], line_no, "颜色 G")?,
            parse_f32(args[9], line_no, "颜色 B")?,
        );
        let material = parse_material(args[10], line_no)?;

        spheres.push(Sphere {
            center: position,
            radius,
            emission,
            color,
            material,
        });
    }

    // ---------- 4. 多余的尾随内容 ----------
    if let Some((line_no, text)) = lines.next() {
        let preview: String = text.chars().take(48).collect();
        return Err(SceneParseError::at(
            line_no,
            format!("声明的 {sphere_count} 个球体已经读完，这里却还有多余内容：`{preview}`"),
        ));
    }

    Ok(Scene::new(camera, spheres))
}

/// 解析一个十进制浮点数，并拒绝 NaN / Inf（它们会让求交和累积悄悄失效）。
fn parse_f32(token: &str, line: usize, field: &str) -> Result<f32, SceneParseError> {
    let value: f32 = token
        .parse()
        .map_err(|_| SceneParseError::at(line, format!("{field} 不是合法的数字：`{token}`")))?;
    if !value.is_finite() {
        return Err(SceneParseError::at(
            line,
            format!("{field} 必须是有限数，实际为 `{token}`"),
        ));
    }
    Ok(value)
}

fn parse_material(token: &str, line: usize) -> Result<Material, SceneParseError> {
    let code: i64 = token.parse().map_err(|_| {
        SceneParseError::at(
            line,
            format!("材质编号不是整数：`{token}`（应为 0 / 1 / 2）"),
        )
    })?;
    match code {
        0 => Ok(Material::Diffuse),
        1 => Ok(Material::Specular),
        2 => Ok(Material::Refractive),
        other => Err(SceneParseError::at(
            line,
            format!("未知材质编号 {other}（0 = 漫反射，1 = 镜面，2 = 折射）"),
        )),
    }
}

/// 从磁盘路径读取 `.scn` 并解析。
pub fn load_scene(path: impl AsRef<Path>) -> Result<Scene, SceneLoadError> {
    let path = path.as_ref();
    let source = fs::read_to_string(path).map_err(|source| SceneLoadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_scene(&source).map_err(|source| SceneLoadError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_scene() -> &'static str {
        "camera 0 0 5  0 0 0\nsize 1\nsphere 1 0 0 0 0 0 0 0.75 0.25 0.25 0\n"
    }

    #[test]
    fn parses_a_minimal_scene() {
        let scene = parse_scene(tiny_scene()).expect("最小场景应能解析");
        assert_eq!(scene.camera.origin, Vec3::new(0.0, 0.0, 5.0));
        assert_eq!(scene.camera.target, Vec3::ZERO);
        assert_eq!(scene.camera.fov_degrees, 45.0);
        assert_eq!(scene.spheres.len(), 1);
        let sphere = &scene.spheres[0];
        assert_eq!(sphere.radius, 1.0);
        assert_eq!(sphere.center, Vec3::ZERO);
        assert_eq!(sphere.color, Vec3::new(0.75, 0.25, 0.25));
        assert_eq!(sphere.material, Material::Diffuse);
        assert!(!sphere.is_emissive());
    }

    #[test]
    fn blank_lines_and_comments_are_ignored() {
        let source = "# 学习笔记：只有一颗发光球\n\ncamera 1 2 3 0 0 0\n# 球体数量\nsize 1\n\nsphere 2 0 0 0 1 2 3 0 0 0 1  # 行尾注释\n";
        let scene = parse_scene(source).unwrap();
        assert_eq!(scene.spheres.len(), 1);
        assert_eq!(scene.spheres[0].radius, 2.0);
        assert_eq!(scene.spheres[0].emission, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(scene.spheres[0].material, Material::Specular);
    }

    #[test]
    fn all_materials_parse() {
        let source = "camera 0 0 5 0 0 0\nsize 3\n\
            sphere 1 -2 0 0 0 0 0 1 1 1 0\n\
            sphere 1 0 0 0 0 0 0 1 1 1 1\n\
            sphere 1 2 0 0 0 0 0 1 1 1 2\n";
        let scene = parse_scene(source).unwrap();
        assert_eq!(scene.spheres[0].material, Material::Diffuse);
        assert_eq!(scene.spheres[1].material, Material::Specular);
        assert_eq!(scene.spheres[2].material, Material::Refractive);
    }

    #[test]
    fn empty_scene_is_rejected() {
        let error = parse_scene("  # 只有注释\n\n").unwrap_err();
        assert_eq!(error.line, None);
        assert!(error.to_string().contains("场景为空"));
    }

    #[test]
    fn wrong_keyword_gets_a_line_number() {
        let error = parse_scene("\n\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(3));
        assert!(error.to_string().starts_with("第 3 行："));
    }

    #[test]
    fn wrong_camera_arity_is_explained() {
        let error = parse_scene("camera 0 0 5 0 0\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(1));
        assert!(error.message.contains("需要 6 个数字"));
    }

    #[test]
    fn invalid_numbers_name_the_field_and_line() {
        let error = parse_scene("camera 0 0 5 0 0 zero\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(1));
        assert!(error.message.contains("注视点 Z"));
        assert!(error.message.contains("`zero`"));
    }

    #[test]
    fn nan_and_infinity_are_rejected() {
        for bad in ["NaN", "inf", "-inf"] {
            let error = parse_scene(&format!(
                "camera 0 0 5 0 0 0\nsize 1\nsphere {bad} 0 0 0 0 0 0 1 1 1 0\n"
            ))
            .unwrap_err();
            assert_eq!(error.line, Some(3));
            assert!(error.message.contains("有限数") || error.message.contains("合法的数字"));
        }
    }

    #[test]
    fn zero_or_negative_radius_is_rejected() {
        for radius in ["0", "-1"] {
            let text = format!("camera 0 0 5 0 0 0\nsize 1\nsphere {radius} 0 0 0 0 0 0 1 1 1 0\n");
            let error = parse_scene(&text).unwrap_err();
            assert!(
                error.message.contains("半径必须大于 0"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn unknown_material_is_rejected_clearly() {
        let text = "camera 0 0 5 0 0 0\nsize 1\nsphere 1 0 0 0 0 0 0 1 1 1 7\n";
        let error = parse_scene(text).unwrap_err();
        assert_eq!(error.line, Some(3));
        assert!(error.message.contains("未知材质编号 7"));
    }

    #[test]
    fn truncated_sphere_list_reports_the_declared_count() {
        let error =
            parse_scene("camera 0 0 5 0 0 0\nsize 2\nsphere 1 0 0 0 0 0 0 1 1 1 0\n").unwrap_err();
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("2 个球体"));
        assert!(error.message.contains("只找到 1 行"));
    }

    #[test]
    fn extra_trailing_content_is_an_error() {
        let text = format!("{}sphere 1 0 0 0 0 0 0 1 1 1 0\n", tiny_scene());
        let error = parse_scene(&text).unwrap_err();
        assert_eq!(error.line, Some(4));
        assert!(error.message.contains("多余内容"));
    }

    #[test]
    fn sphere_line_with_wrong_arity_is_rejected() {
        let error =
            parse_scene("camera 0 0 5 0 0 0\nsize 1\nsphere 1 0 0 0 0 0 0 1 1 1\n").unwrap_err();
        assert_eq!(error.line, Some(3));
        assert!(error.message.contains("需要 11 个数字"));
        assert!(error.message.contains("实际有 10 个"));
    }

    #[test]
    fn overlapping_camera_origin_and_target_are_rejected() {
        let error = parse_scene("camera 0 0 5 0 0 5\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(1));
        assert!(error.message.contains("重合"));
    }

    #[test]
    fn empty_sphere_scene_is_allowed() {
        let scene = parse_scene("camera 0 0 5 0 0 0\nsize 0\n").unwrap();
        assert!(scene.spheres.is_empty());
        assert_eq!(scene.emissive_count(), 0);
    }

    #[test]
    fn zero_size_with_spheres_is_extra_content() {
        let error =
            parse_scene("camera 0 0 5 0 0 0\nsize 0\nsphere 1 0 0 0 0 0 0 1 1 1 0\n").unwrap_err();
        assert_eq!(error.line, Some(3));
        assert!(error.message.contains("多余内容"));
    }
}
