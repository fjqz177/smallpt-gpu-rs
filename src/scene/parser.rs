//! 原版 `.scn` 场景文本的解析器。
//!
//! # 文件格式（与 C++ 原版核心语法兼容，另含 fov / tracer / offset 与 Quad 等可选扩展）
//!
//! ```text
//! camera  ox oy oz  tx ty tz
//! fov     degrees              （可选；省略时为 45）
//! tracer  gpu | smallpt | smallpaint （可选；省略时为 gpu）
//! offset  distance             （可选；射线起点前移距离，省略时为 0.1）
//! size    n
//! quads   m                    （可选；省略时为 0，必须紧跟在 size 行后）
//! sphere  rad  px py pz  er eg eb  cr cg cb  material
//! ...重复 n 行...
//! quad    ox oy oz  ux uy uz  vx vy vz  er eg eb  cr cg cb  material
//! ...重复 m 行...
//! ```
//!
//! 其中 `camera` 是起点与注视点，`sphere` 依次是：
//! 半径 → 球心 → 自发光 → 颜色 → 材质编号（0 漫反射 / 1 镜面 / 2 折射）。
//! `quad` 是有限面积的平行四边形：起点 → 两条边向量 `u`、`v` → 自发光 → 颜色
//! → 材质编号。四边形的参数范围是 `s, t ∈ [0, 1]`，两条边不能共线；它不支持
//! 折射材质（无限薄平面没有明确的内外），只能写 0 或 1。
//! `fov` 是本项目新增的可选行，用度数给出相机平面缩放；原版 SmallptGPU 的场景缺省
//! 45°，Kevin Beason 的 extraScenes 则沿用 smallpt 原版的 0.5135 rad ≈ 29.421383°。
//! `tracer` 也是可选扩展：`gpu` 是默认的 SmallptGPU 显式光采样语义；`smallpt` 复刻
//! Kevin Beason 原版 smallpt 的路径追踪语义（不使用直接光采样、发光不门控、俄罗斯轮盘），
//! 供 `extraScenes` 这类为原版 smallpt 写的场景使用；`smallpaint` 选择 Károly Zsolnai-Fehér
//! 的绘画感 bug 采样（见 [`TracingMode`]）。`offset` 对应原版相机射线
//! `cam.o + d * 140` 里的 140（其它场景缺省 0.1）。三条可选行谁先谁后都可以。
//! `#` 开始到行尾的内容都是注释，可以整行写，也可以跟在数据后面；空行忽略。
//! 可选的 `fov` / `tracer` / `offset` 每项至多出现一次，必须位于 `camera` 与 `size` 之间，
//! 三者顺序任意。`fov` 必须在 0° 与 180° 之间（不含端点），`offset` 必须是非负数。
//!
//! 相比原版的 `fscanf`，这里做了几件对学习者更友好的事：
//!
//! - 允许空行，以及从 `#` 到行尾的整行或行内注释（方便写学习笔记用的场景）；
//! - 错误都带中文说明，能定位到具体行时附带**行号**（仅空场景等无行可指的错误例外），
//!   而不是原版那样的 `Failed to read sphere #37: 7`；
//! - 检查多余的/缺失的行、非法数字、未知材质、非正半径、相机与注视点重合等情况。

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::camera::Camera;
use crate::math::Vec3;

use super::{Material, Quad, Scene, Sphere, TracingMode};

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
/// 允许的最大 Quad 数量。
pub const MAX_QUADS: usize = 1_000_000;

/// 解析 `.scn` 文本，返回 [`Scene`]。
///
/// 语法说明与错误策略见模块顶部文档。
pub fn parse_scene(source: &str) -> Result<Scene, SceneParseError> {
    // Windows 记事本等编辑器保存 UTF-8 时会在开头写一个 BOM（U+FEFF）。它不算
    // 空白字符，`trim` 不会去掉，首行第一个 token 会变成 "\u{feff}camera"，
    // 报错指向第 1 行却说"必须是 camera"，非常误导——所以先剥掉它。
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    // 过滤空行与 # 注释，保留真实的「原始行号」用于报错。
    let mut lines = source
        .lines()
        .enumerate()
        .filter_map(|(index, raw)| {
            let code = raw.split('#').next().unwrap_or("").trim();
            (!code.is_empty()).then_some((index + 1, code))
        })
        .peekable();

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
    let origin = Vec3::new(camera_values[0], camera_values[1], camera_values[2]);
    let target = Vec3::new(camera_values[3], camera_values[4], camera_values[5]);
    if (target - origin).length_sq() < 1.0e-12 {
        return Err(SceneParseError::at(
            camera_line,
            "camera 的起点与注视点重合，无法确定观察方向",
        ));
    }
    let mut camera = Camera::new(origin, target);

    // ---------- 2. 可选头部扩展：fov / tracer / offset，顺序任意 ----------
    let mut fov_seen = false;
    let mut tracer_seen = false;
    let mut offset_seen = false;
    let mut tracing_mode = TracingMode::default();
    while let Some((header_line, header_text)) = lines.peek().copied() {
        let keyword = header_text.split_whitespace().next().unwrap_or("");
        if keyword == "fov" {
            lines.next();
            if fov_seen {
                return Err(SceneParseError::at(header_line, "fov 已经出现过一次"));
            }
            fov_seen = true;
            let fov_tokens: Vec<&str> = header_text.split_whitespace().collect();
            if fov_tokens.len() != 2 {
                return Err(SceneParseError::at(
                    header_line,
                    format!(
                        "fov 需要且只能有 1 个角度参数（单位：度），实际有 {} 个",
                        fov_tokens.len() - 1
                    ),
                ));
            }
            let fov = parse_f32(fov_tokens[1], header_line, "视场角 fov")?;
            if !(fov > 0.0 && fov < 180.0) {
                return Err(SceneParseError::at(
                    header_line,
                    format!("fov 必须在 0° 与 180° 之间（不含端点），当前为 {fov}°"),
                ));
            }
            // `.scn` 的 `fov` 是原版成像平面缩放（度），不是界面显示的实际视场角。
            camera.set_legacy_fov_degrees(fov);
        } else if keyword == "tracer" {
            lines.next();
            if tracer_seen {
                return Err(SceneParseError::at(header_line, "tracer 已经出现过一次"));
            }
            tracer_seen = true;
            let tracer_tokens: Vec<&str> = header_text.split_whitespace().collect();
            if tracer_tokens.len() != 2 {
                return Err(SceneParseError::at(
                    header_line,
                    format!(
                        "tracer 需要且只能有 1 个名字（gpu、smallpt 或 smallpaint），实际有 {} 个参数",
                        tracer_tokens.len() - 1
                    ),
                ));
            }
            tracing_mode = match tracer_tokens[1] {
                "gpu" => TracingMode::ExplicitLights,
                "smallpt" => TracingMode::ClassicSmallpt,
                "smallpaint" => TracingMode::SmallpaintPainterly,
                other => {
                    return Err(SceneParseError::at(
                        header_line,
                        format!("未知的 tracer `{other}`（可用：gpu、smallpt、smallpaint）"),
                    ));
                }
            };
        } else if keyword == "offset" {
            lines.next();
            if offset_seen {
                return Err(SceneParseError::at(header_line, "offset 已经出现过一次"));
            }
            offset_seen = true;
            let offset_tokens: Vec<&str> = header_text.split_whitespace().collect();
            if offset_tokens.len() != 2 {
                return Err(SceneParseError::at(
                    header_line,
                    format!(
                        "offset 需要且只能有 1 个距离参数（射线起点沿视线前移），实际有 {} 个",
                        offset_tokens.len() - 1
                    ),
                ));
            }
            let offset = parse_f32(offset_tokens[1], header_line, "射线起点前移距离 offset")?;
            if offset < 0.0 {
                return Err(SceneParseError::at(
                    header_line,
                    format!("offset 必须是非负数，当前为 {offset}"),
                ));
            }
            camera.ray_start_offset = offset;
        } else {
            break;
        }
    }

    // ---------- 3. size ----------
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

    // ---------- 4. 可选的 quads m（紧跟在 size 后） ----------
    let mut quad_count = 0_usize;
    if let Some(&(quads_line, quads_text)) = lines.peek() {
        let mut tokens = quads_text.split_whitespace();
        if tokens.next() == Some("quads") {
            lines.next();
            let args: Vec<&str> = tokens.collect();
            if args.len() != 1 {
                return Err(SceneParseError::at(
                    quads_line,
                    format!(
                        "quads 需要且只能有 1 个整数参数（Quad 数量），实际有 {} 个",
                        args.len()
                    ),
                ));
            }
            quad_count = args[0].parse().map_err(|_| {
                SceneParseError::at(
                    quads_line,
                    format!("Quad 数量不是合法的非负整数：`{}`", args[0]),
                )
            })?;
            if quad_count > MAX_QUADS {
                return Err(SceneParseError::at(
                    quads_line,
                    format!("Quad 数量 {quad_count} 超过安全上限 {MAX_QUADS}"),
                ));
            }
        }
    }

    // ---------- 5. sphere × n ----------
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

    // ---------- 6. quad × m ----------
    let mut quads = Vec::with_capacity(quad_count);
    for quad_index in 0..quad_count {
        let Some((line_no, text)) = lines.next() else {
            return Err(SceneParseError::at(
                size_line,
                format!("声明了 {quad_count} 个 Quad，但后面只找到 {quad_index} 行 quad 数据"),
            ));
        };

        let mut tokens = text.split_whitespace();
        if tokens.next() != Some("quad") {
            return Err(SceneParseError::at(
                line_no,
                format!("第 {} 个 Quad 所在行应该以 `quad` 开头", quad_index + 1),
            ));
        }
        let args: Vec<&str> = tokens.collect();
        if args.len() != 16 {
            return Err(SceneParseError::at(
                line_no,
                format!(
                    "quad 需要 16 个数字（起点 3 + 边向量 u 3 + 边向量 v 3 + 发光 3 + 颜色 3 + 材质 1），实际有 {} 个",
                    args.len()
                ),
            ));
        }

        let origin = Vec3::new(
            parse_f32(args[0], line_no, "起点 X")?,
            parse_f32(args[1], line_no, "起点 Y")?,
            parse_f32(args[2], line_no, "起点 Z")?,
        );
        let edge_u = Vec3::new(
            parse_f32(args[3], line_no, "边向量 u 的 X")?,
            parse_f32(args[4], line_no, "边向量 u 的 Y")?,
            parse_f32(args[5], line_no, "边向量 u 的 Z")?,
        );
        let edge_v = Vec3::new(
            parse_f32(args[6], line_no, "边向量 v 的 X")?,
            parse_f32(args[7], line_no, "边向量 v 的 Y")?,
            parse_f32(args[8], line_no, "边向量 v 的 Z")?,
        );
        if !quad_edges_are_valid(edge_u, edge_v) {
            return Err(SceneParseError::at(
                line_no,
                "Quad 的两条边向量不能是零向量或共线（会退化成零面积）",
            ));
        }
        let emission = Vec3::new(
            parse_f32(args[9], line_no, "发光 R")?,
            parse_f32(args[10], line_no, "发光 G")?,
            parse_f32(args[11], line_no, "发光 B")?,
        );
        let color = Vec3::new(
            parse_f32(args[12], line_no, "颜色 R")?,
            parse_f32(args[13], line_no, "颜色 G")?,
            parse_f32(args[14], line_no, "颜色 B")?,
        );
        let material = parse_material(args[15], line_no)?;
        if material == Material::Refractive {
            return Err(SceneParseError::at(
                line_no,
                "Quad 是没有厚度的有限平面，不支持折射材质 2；请改用封闭的玻璃球体",
            ));
        }
        quads.push(Quad {
            origin,
            edge_u,
            edge_v,
            emission,
            color,
            material,
        });
    }

    // ---------- 7. 多余的尾随内容 ----------
    if let Some((line_no, text)) = lines.next() {
        let preview: String = text.chars().take(48).collect();
        return Err(SceneParseError::at(
            line_no,
            format!(
                "声明的 {sphere_count} 个球体与 {quad_count} 个 Quad 已经读完，这里却还有多余内容：`{preview}`"
            ),
        ));
    }

    let mut scene = Scene::new(camera, spheres);
    scene.quads = quads;
    scene.tracing_mode = tracing_mode;
    // `tracer smallpaint` 的 .scn 采用原版 smallpaint 的原生约定（切平面墙 + 0.1 权重）。
    // 从界面把普通 smallpt 场景临时切到 smallpaint 时不会经过这里，兼容规则见架构文档。
    scene.smallpaint_native = tracing_mode == TracingMode::SmallpaintPainterly;
    Ok(scene)
}

/// 用 f64 检查两条边向量是否张成非退化平行四边形。
///
/// 比较 `|u × v|² > 1e-12 · |u|² · |v|²`，等价于两条边的夹角既不能小到
/// 约 1e-6 rad，也不能接近 π（反向共线），同时不受 f32 平方溢出的影响。
fn quad_edges_are_valid(edge_u: Vec3, edge_v: Vec3) -> bool {
    let ux = f64::from(edge_u.x);
    let uy = f64::from(edge_u.y);
    let uz = f64::from(edge_u.z);
    let vx = f64::from(edge_v.x);
    let vy = f64::from(edge_v.y);
    let vz = f64::from(edge_v.z);
    let cx = uy * vz - uz * vy;
    let cy = uz * vx - ux * vz;
    let cz = ux * vy - uy * vx;
    let cross_sq = cx * cx + cy * cy + cz * cz;
    let u_sq = ux * ux + uy * uy + uz * uz;
    let v_sq = vx * vx + vy * vy + vz * vz;
    cross_sq > 0.0 && cross_sq > 1.0e-12 * u_sq * v_sq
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
        assert_eq!(scene.camera.yaw_degrees(), 0.0);
        assert_eq!(scene.camera.pitch_degrees(), 0.0);
        assert!((scene.camera.legacy_fov_degrees() - 45.0).abs() < 1.0e-5);
        assert_eq!(scene.camera.ray_start_offset, 0.1);
        assert_eq!(scene.tracing_mode, TracingMode::ExplicitLights);
        assert_eq!(scene.spheres.len(), 1);
        let sphere = &scene.spheres[0];
        assert_eq!(sphere.radius, 1.0);
        assert_eq!(sphere.center, Vec3::ZERO);
        assert_eq!(sphere.color, Vec3::new(0.75, 0.25, 0.25));
        assert_eq!(sphere.material, Material::Diffuse);
        assert!(!sphere.is_emissive());
    }

    #[test]
    fn utf8_bom_before_the_first_line_is_ignored() {
        // 记事本保存的 UTF-8 带 BOM；不剥离的话首 token 是 "\u{feff}camera"，
        // 会报出指向第 1 行的「必须是 camera」，而用户看到的第 1 行就是 camera。
        let with_bom = format!("\u{feff}{}", tiny_scene());
        let scene = parse_scene(&with_bom).expect("带 BOM 的场景应能正常解析");
        assert_eq!(scene.camera.origin, Vec3::new(0.0, 0.0, 5.0));
        assert_eq!(scene.spheres.len(), 1);

        // 没有 BOM 的输入不受影响；BOM 只在开头有效，中间出现仍是非法字符。
        assert!(parse_scene(tiny_scene()).is_ok());
        let bom_in_the_middle = "camera 0 0 5 0 0 0\n\u{feff}size 1\n";
        assert!(parse_scene(bom_in_the_middle).is_err());
    }

    #[test]
    fn optional_fov_line_overrides_the_default_plane_scale() {
        let source = "# smallpt 原版视口：0.5135 rad\ncamera 50 52 295.6 50 51.957388 294.6\n\
            # fov 是本项目的可选扩展\nfov 29.421383\nsize 0\n";
        let scene = parse_scene(source).unwrap();
        assert!((scene.camera.legacy_fov_degrees() - 29.421383).abs() < 1.0e-5);
        let plane_scale = scene.camera.plane_scale();
        assert!(
            (plane_scale - 0.5135).abs() < 1.0e-6,
            "fov 应还原原版的 0.5135 弧度平面缩放，实际 {plane_scale}"
        );
    }

    #[test]
    fn fov_line_requires_exactly_one_angle() {
        for bad in ["fov", "fov 30 extra"] {
            let error = parse_scene(&format!("camera 0 0 5 0 0 0\n{bad}\nsize 0\n")).unwrap_err();
            assert_eq!(error.line, Some(2));
            assert!(
                error.message.contains("需要且只能有 1 个角度参数"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn fov_line_rejects_out_of_range_and_non_finite_angles() {
        for bad in ["0", "180", "-1", "NaN", "inf"] {
            let error =
                parse_scene(&format!("camera 0 0 5 0 0 0\nfov {bad}\nsize 0\n")).unwrap_err();
            assert_eq!(error.line, Some(2));
            assert!(
                error.message.contains("fov 必须在") || error.message.contains("必须是有限数"),
                "{bad}: {}",
                error.message
            );
        }
    }

    #[test]
    fn fov_line_still_reports_non_numeric_tokens() {
        let error = parse_scene("camera 0 0 5 0 0 0\nfov wide\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("视场角 fov"));
        assert!(error.message.contains("`wide`"));
    }

    #[test]
    fn tracer_line_selects_classic_smallpt_in_either_header_order() {
        for header in [
            "tracer smallpt\nfov 29.421383",
            "fov 29.421383\ntracer smallpt",
        ] {
            let source = format!("camera 0 0 5 0 0 0\n{header}\nsize 0\n");
            let scene = parse_scene(&source).unwrap();
            assert_eq!(scene.tracing_mode, TracingMode::ClassicSmallpt);
            assert!((scene.camera.legacy_fov_degrees() - 29.421383).abs() < 1.0e-5);
        }
        let gpu = parse_scene("camera 0 0 5 0 0 0\ntracer gpu\nsize 0\n").unwrap();
        assert_eq!(gpu.tracing_mode, TracingMode::ExplicitLights);
    }

    #[test]
    fn tracer_line_can_select_smallpaint_in_either_header_order() {
        for header in [
            "tracer smallpaint\nfov 114.59156",
            "fov 114.59156\ntracer smallpaint",
        ] {
            let source = format!("camera 0 0 5 0 0 0\n{header}\nsize 0\n");
            let scene = parse_scene(&source).unwrap();
            assert_eq!(scene.tracing_mode, TracingMode::SmallpaintPainterly);
            assert!(scene.smallpaint_native);
            assert!((scene.camera.legacy_fov_degrees() - 114.59156).abs() < 1.0e-5);
        }
    }

    #[test]
    fn offset_line_sets_the_camera_ray_advance() {
        let source = "camera 50 52 295.6 50 51.957388 294.6\n\
            fov 29.421383\ntracer smallpt\noffset 140\nsize 0\n";
        let scene = parse_scene(source).unwrap();
        assert_eq!(scene.camera.ray_start_offset, 140.0);
        assert!((scene.camera.legacy_fov_degrees() - 29.421383).abs() < 1.0e-5);
        assert_eq!(scene.tracing_mode, TracingMode::ClassicSmallpt);

        let zero = parse_scene("camera 0 0 5 0 0 0\noffset 0\nsize 0\n").unwrap();
        assert_eq!(zero.camera.ray_start_offset, 0.0);
    }

    #[test]
    fn offset_line_rejects_negative_and_non_numeric_values() {
        let error = parse_scene("camera 0 0 5 0 0 0\noffset -1\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("offset 必须是非负数"));

        let error = parse_scene("camera 0 0 5 0 0 0\noffset far\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("射线起点前移距离 offset"));

        let error = parse_scene("camera 0 0 5 0 0 0\noffset\nsize 0\n").unwrap_err();
        assert!(error.message.contains("offset 需要且只能有 1 个距离参数"));
    }

    #[test]
    fn tracer_line_rejects_unknown_names_and_extra_tokens() {
        for bad in ["tracer", "tracer smallpt extra"] {
            let error = parse_scene(&format!("camera 0 0 5 0 0 0\n{bad}\nsize 0\n")).unwrap_err();
            assert_eq!(error.line, Some(2));
            assert!(error.message.contains("tracer 需要且只能有 1 个名字"));
        }
        let error = parse_scene("camera 0 0 5 0 0 0\ntracer mystery\nsize 0\n").unwrap_err();
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("未知的 tracer `mystery`"));
        assert!(error.message.contains("gpu、smallpt、smallpaint"));
    }

    #[test]
    fn duplicate_header_lines_are_rejected() {
        for (line, message) in [
            ("fov 45\nfov 30", "fov 已经出现过一次"),
            ("tracer gpu\ntracer gpu", "tracer 已经出现过一次"),
        ] {
            let error = parse_scene(&format!("camera 0 0 5 0 0 0\n{line}\nsize 0\n")).unwrap_err();
            assert_eq!(error.line, Some(3));
            assert!(error.message.contains(message), "{}", error.message);
        }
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

    #[test]
    fn parses_spheres_and_finite_quads_together() {
        let source = "camera 0 0 5 0 0 0\nsize 1\nquads 1\n\
            sphere 1 0 0 0 0 0 0 1 1 1 0\n\
            quad 0 0 0 2 0 0 0 2 0 5 5 5 0.8 0.2 0.2 1\n";
        let scene = parse_scene(source).unwrap();
        assert_eq!(scene.spheres.len(), 1);
        assert_eq!(scene.quads.len(), 1);
        let quad = &scene.quads[0];
        assert_eq!(quad.origin, Vec3::ZERO);
        assert_eq!(quad.edge_u, Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(quad.edge_v, Vec3::new(0.0, 2.0, 0.0));
        assert_eq!(quad.normal(), Vec3::Z);
        assert_eq!(quad.area(), 4.0);
        assert_eq!(quad.emission, Vec3::splat(5.0));
        assert_eq!(quad.color, Vec3::new(0.8, 0.2, 0.2));
        assert_eq!(quad.material, Material::Specular);
        assert!(quad.is_emissive());
        assert_eq!(scene.emissive_count(), 1);
        assert_eq!(
            scene.emissive_indices(),
            vec![1],
            "发光 Quad 用球数偏移后的统一下标"
        );
    }

    #[test]
    fn quad_only_scene_is_allowed_and_omitted_quads_default_to_zero() {
        let source = "camera 0 0 5 0 0 0\nsize 0\nquads 1\n\
            quad -1 -1 0 2 0 0 0 2 0 0 0 0 1 1 1 0\n";
        let scene = parse_scene(source).unwrap();
        assert!(scene.spheres.is_empty());
        assert_eq!(scene.quads.len(), 1);

        let legacy = parse_scene("camera 0 0 5 0 0 0\nsize 0\n").unwrap();
        assert!(legacy.quads.is_empty());
        assert_eq!(legacy.primitive_count(), 0);
    }

    #[test]
    fn degenerate_and_refractive_quads_are_rejected() {
        for (edges, message) in [
            ("0 0 0 0 2 0", "不能是零向量或共线"),
            ("0 0 0 0 0 0", "不能是零向量或共线"),
            ("1 0 0 2 0 0", "不能是零向量或共线"),
        ] {
            let source =
                format!("camera 0 0 5 0 0 0\nsize 0\nquads 1\nquad 0 0 0 {edges} 0 0 0 1 1 1 0\n");
            let error = parse_scene(&source).unwrap_err();
            assert_eq!(error.line, Some(4));
            assert!(error.message.contains(message), "{}", error.message);
        }

        let refractive = "camera 0 0 5 0 0 0\nsize 0\nquads 1\n\
            quad 0 0 0 1 0 0 0 1 0 0 0 0 1 1 1 2\n";
        let error = parse_scene(refractive).unwrap_err();
        assert_eq!(error.line, Some(4));
        assert!(error.message.contains("不支持折射材质 2"));
    }

    #[test]
    fn malformed_quad_counts_and_lines_report_useful_errors() {
        let bad_count = parse_scene("camera 0 0 5 0 0 0\nsize 0\nquads many\n").unwrap_err();
        assert_eq!(bad_count.line, Some(3));
        assert!(bad_count.message.contains("不是合法的非负整数"));

        let extra_count_token = parse_scene("camera 0 0 5 0 0 0\nsize 0\nquads 1 2\n").unwrap_err();
        assert!(
            extra_count_token
                .message
                .contains("需要且只能有 1 个整数参数")
        );

        let missing = parse_scene(
            "camera 0 0 5 0 0 0\nsize 0\nquads 2\n\
            quad 0 0 0 1 0 0 0 1 0 0 0 0 1 1 1 0\n",
        )
        .unwrap_err();
        assert_eq!(missing.line, Some(2));
        assert!(missing.message.contains("只找到 1 行"));

        let wrong_arity = parse_scene(
            "camera 0 0 5 0 0 0\nsize 0\nquads 1\n\
            quad 0 0 0 1 0 0 0 1 0\n",
        )
        .unwrap_err();
        assert_eq!(wrong_arity.line, Some(4));
        assert!(wrong_arity.message.contains("需要 16 个数字"));

        let wrong_keyword = parse_scene(
            "camera 0 0 5 0 0 0\nsize 0\nquads 1\n\
            sphere 0 0 0 0 0 0 0 1 1 1 0\n",
        )
        .unwrap_err();
        assert_eq!(wrong_keyword.line, Some(4));
        assert!(wrong_keyword.message.contains("应该以 `quad` 开头"));
    }
}
