//! 相机：自由相机姿态、镜头参数，以及像素到场景射线的转换。
//!
//! # 和原版保持一致的三件事
//!
//! 1. **坐标系**：世界空间右手系，`+Y` 朝上，相机默认看向 `-Z`。
//! 2. **视场缩放**：原版 SmallptGPU 把「45° 换算成弧度」后**直接**当作成像平面的
//!    缩放系数（而不是先取 `tan(半视角)`）。本项目为了保真沿用这个公式：
//!    成像平面全高 = `fov_radians`（`kcx`/`kcy` 范围是 `[-0.5, 0.5]`，所以半高是
//!    `fov_radians / 2`），全宽 = `fov_radians * 宽 / 高`。这里的 `fov_radians`
//!    是缩放系数，不是平面半高。标称 45° 对应的实际垂直半视角约为
//!    `atan(0.785/2) ≈ 21.4°`。
//! 3. **起点前移**：原版把相机射线的起点沿归一化后的射线方向前移 `0.1`，避免求交
//!    立刻撞到相机所在位置的几何体。这个常量也保留在 [`CAMERA_RAY_START_OFFSET`]。
//!
//! # 自由相机与场景兼容
//!
//! 运行时相机只保存眼睛看到的姿态：位置、偏航、俯仰和镜头。旧 `.scn` 的
//! `camera ox oy oz tx ty tz` 仍由 [`Camera::new`] 读取，但 `target` 只在创建时
//! 用来求方向，**不再持久保存，也不参与环绕、平移或推拉**。
//!
//! 界面上的「实际垂直 FOV」与原版平面缩放是两套表达：内部继续保存
//! `plane_scale`（弧度），[`Camera::vertical_fov_degrees`] 只在界面显示与编辑时
//! 做 `2 * atan(plane_scale / 2)` 换算。这样改相机模型不会改变原版场景的出图结果。
//!
//! # 其它改进
//!
//! - 原版像素坐标的原点在左下（GLUT 的 `glDrawPixels`），这里统一改成
//!   **左上角原点**，与 PNG、egui 贴图的约定一致；`y` 方向因此取负号。
//! - 增加实际视场角换算，允许界面调节视野；`.scn` 加载默认仍按原版 45° 平面缩放。
//! - 相机几乎正对天顶/地底时，叉积会退化。这里提供了备用参考上方向。

use crate::math::{Ray, Vec3};

/// 原版 `.scn` 缺省 `fov` 的数值（度）。注意它是旧式成像平面缩放系数，不是实际视场角。
pub const DEFAULT_FOV_DEGREES: f32 = 45.0;
/// 原版为了避免自相交，把相机射线起点沿归一化后的射线方向前移的距离。
pub const CAMERA_RAY_START_OFFSET: f32 = 0.1;
/// 相机俯仰角的上限：约 89°，避免「正对头顶」导致朝向信息丢失。
pub const MAX_PITCH_DEGREES: f32 = 89.0;
/// 界面实际垂直视场角的最小值。
pub const MIN_VIEW_FOV_DEGREES: f32 = 15.0;
/// 界面实际垂直视场角的最大值。
pub const MAX_VIEW_FOV_DEGREES: f32 = 120.0;

/// 可编辑的自由相机姿态与镜头参数。
///
/// 位置可以随平移/飞行直接修改；朝向和镜头只能通过这里的方法设置，
/// 这样偏航归一化、俯仰限制和内部平面缩放始终由同一处维护。
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    /// 相机位置（眼睛的位置，世界空间单位）。
    pub origin: Vec3,
    /// 偏航角（度）：0 度看向 `-Z`，正数向左转。
    yaw_degrees: f32,
    /// 俯仰角（度）：0 度水平，正数抬头；普通交互限制在 ±89 度。
    pitch_degrees: f32,
    /// 原版成像平面缩放系数（弧度）：`CameraBasis::up` 的长度直接等于该值；
    /// 像素坐标的半范围对应平面半高为该值的一半。保留旧场景出图不变。
    plane_scale: f32,
    /// 相机射线起点沿归一化后的射线方向前移的距离；默认是原版的 `0.1`。
    ///
    /// 原版 smallpt 的相机把射线起点写成 `cam.o + d * 140`（`d` 是未归一化的成像平面
    /// 方向），`extraScenes` 大多也依赖这个 140 的前移（例如 wada 的射线起点因此落在
    /// 玻璃前球内部）。`.scn` 的 `offset <数>` 行可以改这里；overlap 按作者参考图仍用默认 0.1。
    pub ray_start_offset: f32,
}

/// 相机在某个分辨率下的完整成像参数。
///
/// `right` / `up` **已经包含**视场与宽高比缩放，直接参与光线方向的线性组合：
///
/// ```text
/// 平面坐标 kcx, kcy ∈ [-0.5, 0.5]
/// 方向 = forward + right * kcx + up * kcy
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraBasis {
    /// 射线起点偏移前的位置（相机位置）。
    pub origin: Vec3,
    /// 单位前向向量。
    pub forward: Vec3,
    /// 已缩放的「右」向量：长度 = 原版平面缩放系数 * 宽 / 高（成像平面全宽；
    /// 半宽为该值的一半）。
    pub right: Vec3,
    /// 已缩放的「上」向量：长度 = 原版平面缩放系数（成像平面全高；
    /// 半高为该值的一半）。
    pub up: Vec3,
    /// 射线起点沿归一化后的相机射线方向前移的距离（见 [`Camera::ray_start_offset`]）。
    pub ray_start_offset: f32,
    /// 渲染目标宽度（像素）。
    pub width: u32,
    /// 渲染目标高度（像素）。
    pub height: u32,
}

/// 未缩放的相机单位轴，主要用于相机移动、旋转与画面投影。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraAxes {
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Camera {
    /// 用旧 `.scn` 的起点与注视点方向、默认 45°（原版平面缩放）创建一个相机。
    ///
    /// 旧「注视点」只在这里用于确定朝向；实际距离不会被保存或用于导航。
    pub fn new(origin: Vec3, target: Vec3) -> Self {
        let (yaw_degrees, pitch_degrees) = yaw_pitch_from_direction(target - origin);
        Self {
            origin,
            yaw_degrees,
            pitch_degrees,
            plane_scale: DEFAULT_FOV_DEGREES.to_radians(),
            ray_start_offset: CAMERA_RAY_START_OFFSET,
        }
    }

    /// 偏航角（度），范围约 `[-180, 180)`。
    pub fn yaw_degrees(&self) -> f32 {
        self.yaw_degrees
    }

    /// 俯仰角（度）。从 `.scn` 载入的退化竖直相机可能暂时是 ±90°。
    pub fn pitch_degrees(&self) -> f32 {
        self.pitch_degrees
    }

    /// 设置偏航角；非有限值会被忽略。
    pub fn set_yaw_degrees(&mut self, degrees: f32) {
        if degrees.is_finite() {
            self.yaw_degrees = normalize_degrees(degrees);
        }
    }

    /// 设置俯仰角并限制在 ±[`MAX_PITCH_DEGREES`]；非有限值会被忽略。
    pub fn set_pitch_degrees(&mut self, degrees: f32) {
        if degrees.is_finite() {
            self.pitch_degrees = degrees.clamp(-MAX_PITCH_DEGREES, MAX_PITCH_DEGREES);
        }
    }

    /// 让相机朝向一个世界空间点；方向与起点重合时返回 `false`。
    ///
    /// 这是「聚焦所选」和测试用的一次性取景辅助，不会保存注视点。
    pub fn look_at(&mut self, target: Vec3) -> bool {
        let direction = target - self.origin;
        if !direction.is_finite() || direction.length_sq() < 1.0e-12 {
            return false;
        }
        let (yaw, pitch) = yaw_pitch_from_direction(direction);
        self.yaw_degrees = yaw;
        self.pitch_degrees = pitch;
        true
    }

    /// 原版成像平面缩放（弧度）；用于 `.scn` 加载、渲染测试与内部换算。
    pub fn plane_scale(&self) -> f32 {
        self.plane_scale
    }

    /// 直接设置原版平面缩放（弧度）；只接受正的有限值。
    pub fn set_plane_scale(&mut self, plane_scale: f32) -> bool {
        if plane_scale.is_finite() && plane_scale > 0.0 {
            self.plane_scale = plane_scale;
            true
        } else {
            false
        }
    }

    /// 用旧 `.scn` 的 `fov <度>` 数值设置原版平面缩放。
    pub fn set_legacy_fov_degrees(&mut self, degrees: f32) -> bool {
        if degrees.is_finite() && degrees > 0.0 && degrees < 180.0 {
            self.plane_scale = degrees.to_radians();
            true
        } else {
            false
        }
    }

    /// 旧式 `fov` 数值（度）：`plane_scale.to_degrees()`，不是实际视场角。
    pub fn legacy_fov_degrees(&self) -> f32 {
        self.plane_scale.to_degrees()
    }

    /// 当前画幅实际的垂直视场角（度）。
    pub fn vertical_fov_degrees(&self) -> f32 {
        vertical_fov_from_plane_scale(self.plane_scale)
    }

    /// 设置实际垂直视场角（度），并反算内部原版平面缩放。
    ///
    /// 界面范围是 [`MIN_VIEW_FOV_DEGREES`]..=[`MAX_VIEW_FOV_DEGREES`]；这里只兜底
    /// 到合理的开区间，避免 `.scn` 或测试传入极端值时出现无穷大。
    pub fn set_vertical_fov_degrees(&mut self, degrees: f32) -> bool {
        if !degrees.is_finite() || degrees <= 0.0 || degrees >= 180.0 {
            return false;
        }
        let clamped = degrees.clamp(1.0, 179.0);
        let scale = 2.0 * (clamped.to_radians() * 0.5).tan();
        if scale.is_finite() && scale > 0.0 {
            self.plane_scale = scale;
            true
        } else {
            false
        }
    }

    /// 给定宽高比时实际的水平视场角（度）。
    pub fn horizontal_fov_degrees(&self, aspect: f32) -> f32 {
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            1.0
        };
        (2.0 * (self.plane_scale * aspect * 0.5).atan()).to_degrees()
    }

    /// 把相机注视方向投影到当前宽高比的成像平面上，得到渲染用的基向量。
    ///
    /// 宽高为 0 时会被收拢为 1，避免除零；真实渲染调用方应当保证分辨率非零。
    pub fn basis(&self, width: u32, height: u32) -> CameraBasis {
        let width = width.max(1);
        let height = height.max(1);
        let axes = self.axes();

        // 复刻原版：x = normalize(cross(dir, up)) * (width * fov / height)；
        // y = normalize(cross(x, dir)) * fov。这里的 fov 是旧式弧度缩放系数
        // （对应成像平面全高），不是半高。
        let right = axes.right * (width as f32 * self.plane_scale / height as f32);
        let up = axes.up * self.plane_scale;

        CameraBasis {
            origin: self.origin,
            forward: axes.forward,
            right,
            up,
            ray_start_offset: self.ray_start_offset,
            width,
            height,
        }
    }

    /// 计算不带视场缩放的三个单位轴。
    ///
    /// 这里包含退化保护：如果相机恰好正对 `+Y` 或 `-Y`，用 `+Z` 作为备用参考方向，
    /// 仍然能得到互相垂直的三根轴，而不是 NaN。
    pub fn axes(&self) -> CameraAxes {
        let forward = forward_from_yaw_pitch(
            self.yaw_degrees.to_radians(),
            self.pitch_degrees.to_radians(),
        );
        let mut right_raw = forward.cross(Vec3::Y);
        if right_raw.length_sq() < 1.0e-12 {
            // 正上 / 正下方：换一根参考「上」方向。
            right_raw = forward.cross(Vec3::Z);
        }
        let right = right_raw.normalize();
        let up = right.cross(forward).normalize();
        CameraAxes { forward, right, up }
    }

    /// 平移相机位置（保持朝向不变）。
    ///
    /// 自由相机没有持久注视点；这个函数只改变位置，保留为平移类操作的清晰名称。
    pub fn translate(&mut self, delta: Vec3) {
        if delta.is_finite() {
            self.origin += delta;
        }
    }

    /// 以相机自身为参考系移动：`forward` 沿视线、`right` 向右、`up` 沿世界 Y 轴。
    ///
    /// 注意这里的向上移动用的是**世界 Y 轴**（和原版 `r` / `f` 键以及
    /// `PageUp/PageDown` 的习惯一致），而不是俯仰后的局部上方向。
    pub fn fly(&mut self, forward: f32, right: f32, up: f32) {
        if !forward.is_finite() || !right.is_finite() || !up.is_finite() {
            return;
        }
        let axes = self.axes();
        let delta = axes.forward * forward + axes.right * right + Vec3::Y * up;
        self.translate(delta);
    }

    /// 原地环顾：位置不动，只改偏航与俯仰。
    ///
    /// - `yaw_radians > 0`：向左转（从 +Y 俯视是逆时针）；
    /// - `pitch_radians > 0`：抬头。
    ///
    /// 俯仰会被限制在 ±[`MAX_PITCH_DEGREES`]，不会翻过头顶。
    pub fn look(&mut self, yaw_radians: f32, pitch_radians: f32) {
        if !yaw_radians.is_finite() || !pitch_radians.is_finite() {
            return;
        }
        self.set_yaw_degrees(self.yaw_degrees + yaw_radians.to_degrees());
        self.set_pitch_degrees(self.pitch_degrees + pitch_radians.to_degrees());
    }

    /// 绕世界空间中的明确支点做刚性旋转：位置和朝向一起转，俯仰仍受限。
    ///
    /// 这不是默认的中键动作，只供 `Alt`+中键的显式「环绕」使用。支点由调用方
    /// 按可见表面命中给出，不随相机保存；返回是否真的发生了变化。
    pub fn orbit_about_pivot(&mut self, pivot: Vec3, yaw_radians: f32, pitch_radians: f32) -> bool {
        if !pivot.is_finite() || !yaw_radians.is_finite() || !pitch_radians.is_finite() {
            return false;
        }
        let old = self.clone();
        let yawed_forward = rotate_about_y(old.axes().forward, yaw_radians);
        let yawed_offset = rotate_about_y(old.origin - pivot, yaw_radians);

        // 和旧式旋转保持一致：以偏航后的俯仰为基准，再叠加本次俯仰并夹到 ±89°。
        let elevation = yawed_forward.y.clamp(-1.0, 1.0).asin().to_degrees();
        let target_elevation =
            (elevation + pitch_radians.to_degrees()).clamp(-MAX_PITCH_DEGREES, MAX_PITCH_DEGREES);
        let effective_pitch = (target_elevation - elevation).to_radians();

        let mut right = yawed_forward.cross(Vec3::Y);
        if right.length_sq() < 1.0e-12 {
            right = Vec3::X;
        }
        let right = right.normalize();
        let next_forward = rotate_about_axis(yawed_forward, right, effective_pitch).normalize();
        let next_offset = rotate_about_axis(yawed_offset, right, effective_pitch);

        let (yaw, pitch) = yaw_pitch_from_direction(next_forward);
        self.origin = pivot + next_offset;
        self.yaw_degrees = yaw;
        self.pitch_degrees = pitch;
        *self != old
    }

    /// 在屏幕平面里平移：`right_amount` 向右、`up_amount` 向上（单位与场景一致）。
    pub fn pan(&mut self, right_amount: f32, up_amount: f32) {
        if !right_amount.is_finite() || !up_amount.is_finite() {
            return;
        }
        let axes = self.axes();
        self.translate(axes.right * right_amount + axes.up * up_amount);
    }

    /// 朝固定的世界空间锚点推近 / 拉远视图。
    ///
    /// 与「改变 FOV」不同，这里只沿当前前向移动位置，朝向与镜头不变。倍率 `factor < 1`
    /// 靠近，`factor > 1` 后退；单次倍率限制在 `0.1..=10`。只使用锚点在视线方向的
    /// 投影距离，所以锚点不必在画面正中心。锚点在相机后方或无效时保持不变。
    ///
    /// 连续滚轮时，调用方会把第一步算出的世界锚点固定下来，避免每帧重新取最近命中：
    /// 相机缩到封闭房间外壳之外时，固定锚点仍指向原来的房间内部，反向滚动就能沿原路
    /// 穿回，而不会把近处的墙外表面当成新的尺度。
    pub fn dolly_toward(&mut self, anchor: Vec3, factor: f32) -> bool {
        if !factor.is_finite() || factor <= 0.0 || !anchor.is_finite() {
            return false;
        }
        let before = self.clone();
        let forward = self.axes().forward;
        let view_distance = (anchor - self.origin).dot(forward);
        if !view_distance.is_finite() || view_distance <= 0.0 {
            return false;
        }
        let step = view_distance * (1.0 - factor.clamp(0.1, 10.0));
        self.translate(forward * step);
        *self != before
    }
}

/// 实际垂直视场角（度）到原版平面缩放的换算。
pub fn plane_scale_from_vertical_fov(degrees: f32) -> f32 {
    2.0 * (degrees.to_radians() * 0.5).tan()
}

/// 原版平面缩放到实际垂直视场角（度）的换算。
pub fn vertical_fov_from_plane_scale(plane_scale: f32) -> f32 {
    (2.0 * (plane_scale * 0.5).atan()).to_degrees()
}

impl CameraBasis {
    /// 生成穿过像素 `(x, y)` 的相机射线。
    ///
    /// - `(x, y)` 是**左上角为原点**的像素坐标，`x ∈ [0, width)`、`y ∈ [0, height)`；
    /// - `jitter_x` / `jitter_y` 是像素内的偏移，取值范围 `[-0.5, 0.5]`。
    ///   渲染时传入随机抖动实现抗锯齿；鼠标拾取时传 `0.0` 取像素中心；
    /// - 先归一化方向，再沿这条射线前移偏移量（默认 0.1）。
    ///
    /// 不能像早期实现那样用未归一化的 `direction * offset`：顶部像素的
    /// `direction` 更长，会多前移几百像素，把起点推到天花板外，直接看到灯。
    /// 原版 C++ 的 `Ray(cam.o+d*140, d.norm())` 在 GCC 下也先执行 `d.norm()`。
    pub fn ray(&self, x: u32, y: u32, jitter_x: f32, jitter_y: f32) -> Ray {
        let inv_width = 1.0 / self.width as f32;
        let inv_height = 1.0 / self.height as f32;

        // 像素中心在 [-0.5, 0.5] 的成像平面里的位置。
        // 原版 y 轴向上（画面底行 y=0），这里 y 轴向下（顶行 y=0），故取反。
        let kcx = (x as f32 + 0.5 + jitter_x) * inv_width - 0.5;
        let kcy = 0.5 - (y as f32 + 0.5 + jitter_y) * inv_height;

        let direction = (self.forward + self.right * kcx + self.up * kcy).normalize();
        let origin = self.origin + direction * self.ray_start_offset;
        Ray::new(origin, direction)
    }

    /// [`Self::ray`] 的逆运算：把世界空间的一点投影成**像素坐标**（左上角原点，可为小数）。
    ///
    /// 由 `offset = point − origin` 在三根轴上分解得到
    /// `kcx = offset·right / (depth·|right|²)`、`kcy = offset·up / (depth·|up|²)`，
    /// 其中 `depth = offset·forward`。点在相机后方（`depth ≤ 0.05`）时返回 `None`；
    /// 落在画面外时仍返回坐标，由调用方决定是否裁掉。瞄准圈、临时环绕支点与 QA
    /// 脚本的点击定位共用它。
    pub fn project(&self, point: Vec3) -> Option<(f32, f32)> {
        let offset = point - self.origin;
        let depth = offset.dot(self.forward);
        if depth <= 0.05 {
            return None;
        }
        let kcx = offset.dot(self.right) / (depth * self.right.length_sq());
        let kcy = offset.dot(self.up) / (depth * self.up.length_sq());
        Some((
            (kcx + 0.5) * self.width as f32,
            (0.5 - kcy) * self.height as f32,
        ))
    }
}

/// 单位前向向量 -> (偏航度, 俯仰度)。零向量退化到看向 `-Z`。
fn yaw_pitch_from_direction(direction: Vec3) -> (f32, f32) {
    let forward = direction.normalized_or_zero();
    if forward.length_sq() < 0.5 {
        return (0.0, 0.0);
    }
    let yaw = (-forward.x).atan2(-forward.z).to_degrees();
    let pitch = forward.y.clamp(-1.0, 1.0).asin().to_degrees();
    (normalize_degrees(yaw), pitch.clamp(-90.0, 90.0))
}

/// 偏航/俯仰（弧度） -> 单位前向向量。
fn forward_from_yaw_pitch(yaw_radians: f32, pitch_radians: f32) -> Vec3 {
    let (sy, cy) = yaw_radians.sin_cos();
    let (sp, cp) = pitch_radians.sin_cos();
    Vec3::new(-sy * cp, sp, -cy * cp)
}

/// 将角度归一化到 `[-180, 180)`。
fn normalize_degrees(degrees: f32) -> f32 {
    let mut normalized = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if normalized >= 180.0 {
        normalized -= 360.0;
    }
    // rem_euclid 在浮点边界上可能给出 -180.0，保留它作为合法的左向端点。
    normalized
}

/// 绕 +Y 轴按右手定则旋转（对向量做主动旋转）。
fn rotate_about_y(v: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    Vec3::new(cos * v.x + sin * v.z, v.y, -sin * v.x + cos * v.z)
}

/// 罗德里格斯旋转公式：把 `v` 绕单位轴 `axis` 旋转 `angle` 弧度。
fn rotate_about_axis(v: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    v * cos + axis.cross(v) * sin + axis * (axis.dot(v) * (1.0 - cos))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(a: f32, b: f32) {
        assert!((a - b).abs() < 1.0e-4, "{a} 与 {b} 不接近");
    }

    fn assert_vec_near(a: Vec3, b: Vec3) {
        assert!((a - b).length() < 1.0e-4, "{a:?} 与 {b:?} 不接近");
    }

    fn test_camera() -> Camera {
        // 从 +Z 方向看向原点，和 Cornell 盒的朝向同类，便于心算。
        Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO)
    }

    #[test]
    fn axes_are_orthonormal_and_follow_handedness() {
        let axes = test_camera().axes();
        assert_vec_near(axes.forward, Vec3::new(0.0, 0.0, -1.0));
        assert_vec_near(axes.right, Vec3::X);
        assert_vec_near(axes.up, Vec3::Y);
        assert_near(axes.forward.length(), 1.0);
        assert_near(axes.right.length(), 1.0);
        assert_near(axes.up.length(), 1.0);
        assert_near(axes.forward.dot(axes.right), 0.0);
    }

    #[test]
    fn basis_matches_original_fov_and_aspect_scaling() {
        let camera = Camera::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0));
        let basis = camera.basis(800, 600);
        let fov = DEFAULT_FOV_DEGREES.to_radians();

        // 与原版公式一致：right 长度 = fov * width / height，up 长度 = fov。
        assert_near(basis.right.length(), fov * 800.0 / 600.0);
        assert_near(basis.up.length(), fov);
        assert_near(basis.right.dot(basis.up), 0.0);
    }

    #[test]
    fn new_keeps_legacy_target_direction_but_does_not_store_distance() {
        let origin = Vec3::new(50.0, 52.0, 295.6);
        let target = Vec3::new(50.0, 51.957_39, 294.6);
        let camera = Camera::new(origin, target);
        assert_vec_near(camera.axes().forward, (target - origin).normalize());
        assert_eq!(camera.origin, origin);
        // 实际垂直 FOV 与内部旧式平面缩放是两种值。
        assert_near(camera.vertical_fov_degrees(), 42.879_78);
        assert_near(camera.plane_scale(), 45.0_f32.to_radians());
    }

    #[test]
    fn legacy_origin_target_pair_maps_to_the_same_rendering_basis() {
        // 模拟旧实现仅保存 origin/target/fov 时计算出的基向量，确认 `.scn` 迁移
        // 到 yaw/pitch + plane_scale 后，CPU/GPU 使用的三根轴与平面缩放完全不变。
        for (origin, target, legacy_fov) in [
            (
                Vec3::new(50.0, 52.0, 295.6),
                Vec3::new(50.0, 51.957_39, 294.6),
                29.421383_f32,
            ),
            (
                Vec3::new(0.0, 50.0, 205.0),
                Vec3::new(0.0, 50.0, 0.0),
                47.465378,
            ),
            (
                Vec3::new(20.0, 80.0, 150.0),
                Vec3::new(0.0, 15.0, 0.0),
                45.0,
            ),
        ] {
            let mut camera = Camera::new(origin, target);
            assert!(camera.set_legacy_fov_degrees(legacy_fov));
            let basis = camera.basis(960, 720);

            let old_forward = (target - origin).normalize();
            let old_right = old_forward.cross(Vec3::Y).normalize();
            let old_up = old_right.cross(old_forward).normalize();
            let old_scale = legacy_fov.to_radians();
            let old_right_plane = old_right * (960.0 * old_scale / 720.0);
            let old_up_plane = old_up * old_scale;

            assert_vec_near(basis.forward, old_forward);
            assert_vec_near(basis.right, old_right_plane);
            assert_vec_near(basis.up, old_up_plane);
            assert_vec_near(basis.origin, origin);
        }
    }

    #[test]
    fn center_ray_points_forward_and_corner_rays_span_the_plane() {
        let camera = test_camera();
        // 用奇数分辨率，让 (400, 300) 恰好落在正中间的像素中心上。
        let basis = camera.basis(801, 601);
        let center = basis.ray(400, 300, 0.0, 0.0);
        assert_vec_near(center.direction, Vec3::new(0.0, 0.0, -1.0));

        // 起点被前移了 0.1，方向是单位向量。
        assert_near(center.origin.z, 5.0 - CAMERA_RAY_START_OFFSET);
        assert_near(center.direction.length(), 1.0);

        let top = basis.ray(400, 0, 0.0, 0.0);
        let bottom = basis.ray(400, 600, 0.0, 0.0);
        let left = basis.ray(0, 300, 0.0, 0.0);
        let right = basis.ray(800, 300, 0.0, 0.0);
        assert!(top.direction.y > 0.0, "原点在左上角，顶部像素应朝上");
        assert!(bottom.direction.y < 0.0);
        assert!(left.direction.x < 0.0);
        assert!(right.direction.x > 0.0);
        assert!(top.direction.y.abs() < 0.5, "原版视场比 90° 窄得多");
    }

    #[test]
    fn pixel_jitter_stays_inside_the_pixel_footprint() {
        let basis = test_camera().basis(640, 480);
        let center = basis.ray(100, 100, 0.0, 0.0);
        // 偏移 ±0.5 应恰好到相邻像素中心之间的边界，不会越界到更远的像素。
        let up = basis.ray(100, 100, 0.0, -0.5);
        let down = basis.ray(100, 100, 0.0, 0.5);
        assert!(up.direction.y > center.direction.y);
        assert!(down.direction.y < center.direction.y);
    }

    #[test]
    fn look_changes_direction_but_keeps_origin_fixed() {
        let mut camera = test_camera();
        let before = camera.clone();
        camera.look(90.0_f32.to_radians(), 0.0);
        assert_vec_near(camera.origin, before.origin);
        assert_vec_near(camera.axes().forward, Vec3::new(-1.0, 0.0, 0.0));
        assert_near(camera.yaw_degrees(), 90.0);

        let mut up = test_camera();
        up.look(0.0, 30.0_f32.to_radians());
        assert!(up.axes().forward.y > 0.4);
        assert_near(up.axes().forward.length(), 1.0);
    }

    #[test]
    fn pitch_is_clamped_before_flipping_overhead() {
        let mut camera = test_camera();
        camera.look(0.0, 10.0);
        let forward = camera.axes().forward;
        assert!(forward.y <= MAX_PITCH_DEGREES.to_radians().sin() + 1.0e-4);
        assert!(forward.y > 0.99);
        assert!(forward.z < 0.0, "仍应面向前方，而不是翻到背面");
        assert_near(camera.pitch_degrees(), MAX_PITCH_DEGREES);
    }

    #[test]
    fn explicit_orbit_keeps_distance_and_pivot_projection() {
        let mut camera = test_camera();
        let pivot = Vec3::new(0.0, 0.0, -3.0);
        let before_distance = (camera.origin - pivot).length();
        let before_pivot = camera.basis(800, 600).project(pivot).unwrap();
        let before_direction = camera.axes().forward;

        assert!(camera.orbit_about_pivot(pivot, 45.0_f32.to_radians(), 10.0_f32.to_radians()));
        assert_near((camera.origin - pivot).length(), before_distance);
        let after_pivot = camera.basis(800, 600).project(pivot).unwrap();
        assert!((after_pivot.0 - before_pivot.0).abs() < 1.0e-2);
        assert!((after_pivot.1 - before_pivot.1).abs() < 1.0e-2);
        assert!((camera.axes().forward - before_direction).length() > 0.05);
        assert!(camera.axes().forward.length().is_finite());
    }

    #[test]
    fn explicit_orbit_without_input_does_not_change_camera() {
        let mut camera = test_camera();
        let before = camera.clone();
        assert!(!camera.orbit_about_pivot(Vec3::ZERO, 0.0, 0.0));
        assert_eq!(camera, before);
        assert!(!camera.orbit_about_pivot(Vec3::new(f32::NAN, 0.0, 0.0), 1.0, 1.0));
        assert_eq!(camera, before);
    }

    #[test]
    fn fly_and_pan_translate_without_changing_orientation() {
        let mut camera = test_camera();
        camera.fly(2.0, 1.0, 0.5);
        assert_vec_near(camera.origin, Vec3::new(1.0, 0.5, 3.0));
        assert_vec_near(camera.axes().forward, Vec3::new(0.0, 0.0, -1.0));

        let mut panned = test_camera();
        panned.pan(2.0, 3.0);
        assert_vec_near(panned.origin, Vec3::new(2.0, 3.0, 5.0));
        assert_vec_near(panned.axes().forward, Vec3::new(0.0, 0.0, -1.0));
        assert_eq!(panned.vertical_fov_degrees(), camera.vertical_fov_degrees());
    }

    #[test]
    fn dolly_moves_along_forward_without_turning_or_changing_lens() {
        let mut camera = test_camera();
        let before_forward = camera.axes().forward;
        let before_fov = camera.plane_scale();
        let anchor = Vec3::new(0.0, 0.0, -95.0);

        assert!(camera.dolly_toward(anchor, 0.5));
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, -45.0));
        assert_vec_near(camera.axes().forward, before_forward);
        assert_eq!(camera.plane_scale(), before_fov);

        assert!(camera.dolly_toward(anchor, 2.0));
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, 5.0));
        assert_vec_near(camera.axes().forward, before_forward);
    }

    #[test]
    fn dolly_ignores_invalid_inputs_and_clamps_its_step() {
        let mut camera = test_camera();
        let untouched = camera.clone();
        let valid_anchor = Vec3::new(0.0, 0.0, -95.0);
        assert!(!camera.dolly_toward(valid_anchor, 0.0));
        assert!(!camera.dolly_toward(valid_anchor, -1.0));
        assert!(!camera.dolly_toward(valid_anchor, f32::NAN));
        assert!(!camera.dolly_toward(Vec3::new(0.0, 0.0, 10.0), 0.5));
        assert!(!camera.dolly_toward(Vec3::new(f32::NAN, 0.0, 0.0), 0.5));
        assert_eq!(camera, untouched);

        // 一次极端滚轮最多前进 90%，不会越过锚点。
        assert!(camera.dolly_toward(Vec3::new(0.0, 0.0, -5.0), 0.000_001));
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, -4.0));
        assert!(camera.axes().forward.is_finite());
    }

    #[test]
    fn dolly_about_a_fixed_anchor_is_reversible() {
        let mut camera = test_camera();
        let original = camera.clone();
        let anchor = original.origin + original.axes().forward * 100.0;

        assert!(camera.dolly_toward(anchor, 2.0));
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, 105.0));
        assert!(camera.dolly_toward(anchor, 0.5));
        assert_vec_near(camera.origin, original.origin);
        assert_vec_near(camera.axes().forward, original.axes().forward);
        assert_eq!(
            camera.vertical_fov_degrees(),
            original.vertical_fov_degrees()
        );
    }

    #[test]
    fn vertical_camera_does_not_produce_nan() {
        let camera = Camera::new(Vec3::ZERO, Vec3::Y);
        let basis = camera.basis(100, 100);
        assert!(basis.right.is_finite() && basis.up.is_finite());
        assert_near(basis.right.length(), 45.0_f32.to_radians());
        let ray = basis.ray(50, 50, 0.0, 0.0);
        assert!(ray.direction.is_finite());
        assert_near(ray.direction.length(), 1.0);

        let camera_down = Camera::new(Vec3::ZERO, -Vec3::Y);
        assert!(camera_down.basis(100, 100).right.is_finite());
    }

    #[test]
    fn actual_fov_round_trips_through_legacy_plane_scale() {
        let mut camera = test_camera();
        assert_near(camera.vertical_fov_degrees(), 42.879_78);
        assert_near(camera.horizontal_fov_degrees(4.0 / 3.0), 55.273_0);

        assert!(camera.set_vertical_fov_degrees(45.0));
        assert_near(camera.legacy_fov_degrees(), 47.465_378);
        assert_near(camera.vertical_fov_degrees(), 45.0);
        assert_near(camera.horizontal_fov_degrees(4.0 / 3.0), 57.822_4);

        assert!(camera.set_vertical_fov_degrees(90.0));
        assert_near(camera.legacy_fov_degrees(), 114.591_56);
        assert_near(camera.vertical_fov_degrees(), 90.0);

        let scale = camera.plane_scale();
        assert_near(plane_scale_from_vertical_fov(90.0), scale);
        assert_near(vertical_fov_from_plane_scale(scale), 90.0);
        assert!(!camera.set_vertical_fov_degrees(0.0));
        assert!(!camera.set_vertical_fov_degrees(180.0));
        assert!(!camera.set_vertical_fov_degrees(f32::NAN));
        assert_near(camera.plane_scale(), scale);
    }

    #[test]
    fn horizontal_fov_changes_with_aspect_but_vertical_does_not() {
        let camera = test_camera();
        let wide = camera.horizontal_fov_degrees(16.0 / 9.0);
        let square = camera.horizontal_fov_degrees(1.0);
        assert!(wide > square);
        assert_near(square, camera.vertical_fov_degrees());
        assert_eq!(camera.vertical_fov_degrees(), camera.vertical_fov_degrees());
    }

    #[test]
    fn ray_start_offset_advances_along_the_normalized_ray_direction() {
        let mut camera = test_camera();
        camera.ray_start_offset = 140.0;
        let basis = camera.basis(800, 600);
        let ray = basis.ray(123, 45, 0.0, 0.0);

        let kcx = (123.0 + 0.5) / 800.0 - 0.5;
        let kcy = 0.5 - (45.0 + 0.5) / 600.0;
        let direction = basis.forward + basis.right * kcx + basis.up * kcy;
        // 起点必须沿单位方向前移；未归一化的 direction 在画面顶部会把起点推过天花板。
        let expected_origin = camera.origin + direction.normalize() * 140.0;
        assert_vec_near(ray.origin, expected_origin);
        assert_vec_near(ray.direction, direction.normalize());
        assert_eq!(basis.ray_start_offset, 140.0);
    }

    #[test]
    fn smallpt_cornell_top_camera_rays_start_below_the_ceiling() {
        let scene = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let basis = scene.camera.basis(960, 720);
        // 顶部像素的未归一化 direction 会把起点推到 y≈81.95，越过 y≈81.6 的天花板。
        for x in [0, 480, 959] {
            for jitter_y in [-0.5, 0.0, 0.5] {
                let ray = basis.ray(x, 0, 0.0, jitter_y);
                assert!(
                    ray.origin.y < 81.6,
                    "({x}, 0) 的起点 y={} 不应越过天花板",
                    ray.origin.y
                );
            }
        }
    }

    #[test]
    fn project_inverts_ray_generation() {
        let basis = test_camera().basis(800, 600);
        // 画面中心正前方 5 单位的点落在正中像素。
        let center = Vec3::new(0.0, 0.0, 0.0);
        let (px, py) = basis.project(center).unwrap();
        assert_near(px, 400.0);
        assert_near(py, 300.0);

        // 任取一个像素，沿它中心射线走一段，再投影回来应回到同一个像素。
        for (x, y) in [(120_u32, 90_u32), (779, 12), (400, 599)] {
            let ray = basis.ray(x, y, 0.0, 0.0);
            let point = ray.at(37.0);
            let (px, py) = basis.project(point).unwrap();
            assert!(
                (px - (x as f32 + 0.5)).abs() < 1.0e-2,
                "x 方向偏差 {} px",
                px - x as f32
            );
            assert!(
                (py - (y as f32 + 0.5)).abs() < 1.0e-2,
                "y 方向偏差 {} px",
                py - y as f32
            );
        }

        // 相机后方的点不投影；前方但偏离画面的点仍给出画外坐标。
        assert!(basis.project(Vec3::new(0.0, 0.0, 9.0)).is_none());
        let (far_x, _) = basis.project(Vec3::new(50.0, 0.0, 0.0)).unwrap();
        assert!(far_x > 800.0);
    }
}
