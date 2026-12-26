//! 相机：把屏幕上的像素变成一条穿过场景的射线。
//!
//! # 和原版保持一致的三件事
//!
//! 1. **坐标系**：世界空间右手系，`+Y` 朝上，相机默认看向 `-Z`。
//! 2. **视场缩放**：原版 SmallptGPU 把「45° 换算成弧度」后**直接**当作成像平面的
//!    缩放系数（而不是先取 `tan(半视角)`）。本项目为了保真沿用这个公式：
//!    `平面半高 = fov_radians`，`平面半宽 = fov_radians * 宽 / 高`。
//!    所以标称 45° 对应的实际垂直半视角约为 `atan(0.785/2) ≈ 21.4°`。
//! 3. **起点前移**：原版把相机射线的起点沿方向前移 `0.1`，避免求交立刻撞到
//!    相机所在位置的几何体。这个常量也保留在 [`CAMERA_RAY_START_OFFSET`]。
//!
//! # 我们做的改进
//!
//! - 原版像素坐标的原点在左下（GLUT 的 `glDrawPixels`），我们统一改成
//!   **左上角原点**，与 PNG、egui 贴图的约定一致；`y` 方向因此取负号。
//! - 增加 `fov_degrees` 字段，允许界面调节视野；默认仍是 45。
//! - 相机几乎正对天顶/地底时，叉积会退化。这里提供了备用参考上方向。

use crate::math::{Ray, Vec3};

/// 默认视场角（沿用原版的 45°）。
pub const DEFAULT_FOV_DEGREES: f32 = 45.0;
/// 原版为了避免自相交，把相机射线起点沿方向前移的距离。
pub const CAMERA_RAY_START_OFFSET: f32 = 0.1;
/// 相机俯仰角的上限：约 89°，避免「正对头顶」导致朝向信息丢失。
pub const MAX_PITCH_DEGREES: f32 = 89.0;

/// 可编辑的相机参数：从哪看、看向哪、视野多大。
///
/// 注意这里只保存**用户输入的参数**；方向向量等派生数据每次用 [`Camera::basis`]
/// 或 [`Camera::axes`] 计算，避免出现「改了 target 却忘了同步 dir」的旧式 bug。
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    /// 相机位置（眼睛的位置）。
    pub origin: Vec3,
    /// 相机注视的点。
    pub target: Vec3,
    /// 标称视场角（度），默认 45；含义见模块文档。
    pub fov_degrees: f32,
    /// 相机射线起点沿视线方向前移的距离；默认是原版的 `0.1`。
    ///
    /// 原版 smallpt 的相机把射线起点写成 `cam.o + d * 140`（`d` 是未归一化的成像平面
    /// 方向），`extraScenes` 大多也依赖这个 140 的前移（例如 wada 的相机因此落在玻璃前球
    /// 内部）。`.scn` 的 `offset <数>` 行可以改这里；overlap 按作者参考图仍用默认 0.1。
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
    /// 已缩放的「右」向量：长度 = 弧度制 fov * 宽 / 高。
    pub right: Vec3,
    /// 已缩放的「上」向量：长度 = 弧度制 fov。
    pub up: Vec3,
    /// 射线起点沿成像平面方向前移的距离（见 [`Camera::ray_start_offset`]）。
    pub ray_start_offset: f32,
    /// 渲染目标宽度（像素）。
    pub width: u32,
    /// 渲染目标高度（像素）。
    pub height: u32,
}

/// 未缩放的相机单位轴，主要用于相机移动与旋转操作。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraAxes {
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Camera {
    /// 用起点、注视点和默认 45° 视野创建一个相机。
    pub fn new(origin: Vec3, target: Vec3) -> Self {
        Self {
            origin,
            target,
            fov_degrees: DEFAULT_FOV_DEGREES,
            ray_start_offset: CAMERA_RAY_START_OFFSET,
        }
    }

    /// 把相机注视方向投影到当前宽高比的成像平面上，得到渲染用的基向量。
    ///
    /// 宽高为 0 时会被收拢为 1，避免除零；真实渲染调用方应当保证分辨率非零。
    pub fn basis(&self, width: u32, height: u32) -> CameraBasis {
        let width = width.max(1);
        let height = height.max(1);
        let axes = self.axes();
        let fov_radians = self.fov_degrees.to_radians();

        // 复刻原版：x = normalize(cross(dir, up)) * (width * fov / height)；
        // y = normalize(cross(x, dir)) * fov。cross(x, dir) 与 x 的长度无关，
        // 所以先归一化 right 再缩放，结果完全一致。
        let right = axes.right * (width as f32 * fov_radians / height as f32);
        let up = axes.up * fov_radians;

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
        let forward = (self.target - self.origin).normalized_or_zero();
        let mut right_raw = forward.cross(Vec3::Y);
        if right_raw.length_sq() < 1.0e-12 {
            // 正上 / 正下方：换一根参考「上」方向。
            right_raw = forward.cross(Vec3::Z);
        }
        let right = right_raw.normalize();
        let up = right.cross(forward).normalize();
        CameraAxes { forward, right, up }
    }

    /// 同时平移相机位置和注视点（保持朝向不变）。
    pub fn translate(&mut self, delta: Vec3) {
        self.origin += delta;
        self.target += delta;
    }

    /// 以相机自身为参考系移动：`forward` 沿视线、`right` 向右、`up` 沿世界 Y 轴。
    ///
    /// 注意这里的向上移动用的是**世界 Y 轴**（和原版 `r` / `f` 键以及
    /// `PageUp/PageDown` 的习惯一致），而不是俯仰后的局部上方向。
    pub fn fly(&mut self, forward: f32, right: f32, up: f32) {
        let axes = self.axes();
        let delta = axes.forward * forward + axes.right * right + Vec3::Y * up;
        self.translate(delta);
    }

    /// 原地环顾：转动注视点，相机位置不动。
    ///
    /// - `yaw_radians > 0`：向左转（从 +Y 俯视是逆时针）；
    /// - `pitch_radians > 0`：抬头。
    ///
    /// 俯仰会被限制在 ±[`MAX_PITCH_DEGREES`]，不会翻过头顶。
    pub fn look(&mut self, yaw_radians: f32, pitch_radians: f32) {
        let distance = (self.target - self.origin).length();
        let forward = rotated_forward(self.axes().forward, yaw_radians, pitch_radians);
        self.target = self.origin + forward * distance;
    }

    /// 绕着注视点公转：注视点保持不动，相机位置沿球面移动。
    ///
    /// 旋转量与 [`Camera::look`] 相同，因此右拖动时视觉方向的变化是一致的，
    /// 区别只是「转眼睛」还是「绕物体走」。
    pub fn orbit(&mut self, yaw_radians: f32, pitch_radians: f32) {
        let distance = (self.target - self.origin).length();
        let forward = rotated_forward(self.axes().forward, yaw_radians, pitch_radians);
        self.origin = self.target - forward * distance;
    }

    /// 在屏幕平面里平移：`right_amount` 向右、`up_amount` 向上（单位与场景一致）。
    pub fn pan(&mut self, right_amount: f32, up_amount: f32) {
        let axes = self.axes();
        self.translate(axes.right * right_amount + axes.up * up_amount);
    }

    /// 拉近 / 推远相机：`factor > 0` 朝目标前进，`factor < 0` 后退。
    ///
    /// `factor` 是当前相机到目标距离的比例；例如 0.1 表示走完距离的 10%。
    /// 最多走到离目标还差原距离的 1%，避免穿过注视点。
    pub fn dolly(&mut self, factor: f32) {
        let offset = self.target - self.origin;
        let distance = offset.length();
        if distance <= 1.0e-6 {
            return;
        }
        let clamped = factor.clamp(-0.98, 0.98);
        self.origin += offset * clamped;
    }

    /// 沿视线方向推近 / 拉远视图：`factor < 1` 推近，`factor > 1` 拉远。
    ///
    /// `view_distance` 是「注视深度」：相机沿视线到当前画面焦点的距离。smallpt 风格
    /// 场景的 `target` 往往只是相机前方 1 个单位的方向锚点（真正的几何在几百个单位外），
    /// 如果拿 `|target - origin|` 当缩放尺度，滚轮就几乎推不动画面。所以这里把
    /// `origin` 与 `target` **一起**沿视线平移 `view_distance * (1 - factor)`：
    /// 视线方向不变，`target` 相对相机的位置也不变，画面则按接近 Blender 缩放的手感
    /// 朝屏幕中心进退。这个函数只负责**一步**；需要连续缩放时请用
    /// [`Camera::zoom_about_anchor`] 固定第一步算出的世界空间锚点，避免每帧重新取
    /// 最近命中导致缩放尺度跳变。
    ///
    /// 单次倍率限制在 0.1..=10，一帧内最多前进到注视点前 10% 的位置，不会一下穿过
    /// 正在看的表面。
    pub fn zoom(&mut self, factor: f32, view_distance: f32) {
        if !factor.is_finite()
            || factor <= 0.0
            || !view_distance.is_finite()
            || view_distance <= 0.0
        {
            return;
        }
        let forward = (self.target - self.origin).normalized_or_zero();
        if forward.length_sq() < 0.5 {
            return;
        }
        let anchor = self.origin + forward * view_distance;
        self.zoom_about_anchor(factor, anchor);
    }

    /// 围绕一个固定的世界空间锚点推近 / 拉远视图。
    ///
    /// 与 [`Camera::zoom`] 的区别是：连续滚动时调用方可以把第一步的中心命中点保存下来，
    /// 后续每一帧都朝同一个 `anchor` 缩放，而不是重新取「此刻射线最近命中的表面」。
    /// 这对于 smallpt 的封闭场景很重要：相机缩到房间外壳之外时，中心射线会先撞到
    /// 近处的前墙外表面；若把它当成新尺度，向内缩放只会越来越慢地逼近墙面，
    /// 永远穿不回场景。固定锚点仍位于最初的场景中心，滚回去时就能穿过前墙。
    ///
    /// 只使用锚点在视线方向上的投影距离，所以 `anchor` 不需要恰好落在当前画面中心。
    /// 单次倍率同样限制在 0.1..=10；锚点在相机后方或无效时保持不变。
    pub fn zoom_about_anchor(&mut self, factor: f32, anchor: Vec3) {
        if !factor.is_finite() || factor <= 0.0 || !anchor.is_finite() {
            return;
        }
        let forward = (self.target - self.origin).normalized_or_zero();
        if forward.length_sq() < 0.5 {
            return;
        }
        let view_distance = (anchor - self.origin).dot(forward);
        if !view_distance.is_finite() || view_distance <= 0.0 {
            return;
        }
        let step = view_distance * (1.0 - factor.clamp(0.1, 10.0));
        self.translate(forward * step);
    }

    /// 原地旋转相机而不改变位置与距离的辅助函数（供 UI 的拖拽操作复用）。
    ///
    /// 返回的是旋转后的单位前向向量。
    pub fn rotate_forward(&self, yaw_radians: f32, pitch_radians: f32) -> Vec3 {
        rotated_forward(self.axes().forward, yaw_radians, pitch_radians)
    }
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
    /// 落在画面外时仍返回坐标，由调用方决定是否裁掉。瞄准圈与 QA 脚本的点击定位共用它。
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

/// 把前向向量绕世界 Y 轴转 `yaw`，再绕相机的「右」轴转 `pitch`（受俯仰上限约束）。
fn rotated_forward(forward: Vec3, yaw_radians: f32, pitch_radians: f32) -> Vec3 {
    let forward = forward.normalized_or_zero();
    let yawed = rotate_about_y(forward, yaw_radians);

    // 计算偏航后相机的右轴。正对天顶/地底时叉积退化，用 +X 兜底。
    let mut right = yawed.cross(Vec3::Y);
    if right.length_sq() < 1.0e-12 {
        right = Vec3::X;
    }
    let right = right.normalize();

    let elevation = yawed.y.clamp(-1.0, 1.0).asin();
    let limit = MAX_PITCH_DEGREES.to_radians();
    let target_elevation = (elevation + pitch_radians).clamp(-limit, limit);
    let effective_pitch = target_elevation - elevation;

    rotate_about_axis(yawed, right, effective_pitch).normalize()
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
    fn look_rotates_target_but_keeps_origin_and_distance() {
        let mut camera = test_camera();
        let before = camera.clone();
        camera.look(90.0_f32.to_radians(), 0.0);
        assert_vec_near(camera.origin, before.origin);
        assert_near(
            (camera.target - camera.origin).length(),
            (before.target - before.origin).length(),
        );
        // 向右转 90°（正 yaw 是向左）之前先验证正方向：朝 -X。
        assert_vec_near(camera.axes().forward, Vec3::new(-1.0, 0.0, 0.0));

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
    }

    #[test]
    fn orbit_keeps_target_and_distance() {
        let mut camera = test_camera();
        let target = camera.target;
        let distance = (camera.target - camera.origin).length();
        camera.orbit(45.0_f32.to_radians(), 0.0);
        assert_eq!(camera.target, target);
        assert_near((camera.target - camera.origin).length(), distance);
        assert!(camera.origin.x > 0.0 || camera.origin.z > 0.0);
        assert_near(camera.axes().forward.length(), 1.0);
    }

    #[test]
    fn fly_translate_and_pan_move_both_points_consistently() {
        let mut camera = test_camera();
        camera.fly(2.0, 1.0, 0.5);
        assert_vec_near(camera.origin, Vec3::new(1.0, 0.5, 3.0));
        assert_vec_near(camera.target, Vec3::new(1.0, 0.5, -2.0));

        let mut panned = test_camera();
        panned.pan(2.0, 3.0);
        assert_vec_near(panned.origin, Vec3::new(2.0, 3.0, 5.0));

        let mut walked = test_camera();
        walked.dolly(0.2);
        assert_near(walked.origin.z, 4.0);
        assert_eq!(walked.target, Vec3::ZERO);
    }

    #[test]
    fn zoom_moves_the_camera_along_the_view_without_turning() {
        let mut camera = test_camera();
        let target = camera.target;
        let before = camera.axes().forward;
        let original_offset = target - camera.origin;
        camera.zoom(0.5, 100.0);
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, -45.0));
        assert_vec_near(camera.target, Vec3::new(0.0, 0.0, -50.0));
        // origin 与 target 同向平移，因此方向和「方向锚点」的相对位置都不变。
        assert_near(
            (camera.target - camera.origin).length(),
            original_offset.length(),
        );
        assert_vec_near(camera.axes().forward, before);

        camera.zoom(2.0, 100.0);
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, 55.0));
        assert_vec_near(camera.target, Vec3::new(0.0, 0.0, 50.0));
        assert_vec_near(camera.axes().forward, before);
    }

    #[test]
    fn zoom_ignores_invalid_inputs_and_clamps_its_step() {
        let mut camera = test_camera();
        let untouched = camera.clone();
        camera.zoom(0.0, 100.0);
        camera.zoom(-1.0, 100.0);
        camera.zoom(f32::NAN, 100.0);
        camera.zoom(0.5, 0.0);
        camera.zoom(0.5, f32::NAN);
        assert_eq!(camera, untouched);

        // 一次极端滚轮最多前进 90%，不会越过注视点。
        camera.zoom(0.000_001, 10.0);
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, -4.0));
        assert_vec_near(camera.target, Vec3::new(0.0, 0.0, -9.0));
        assert!(camera.axes().forward.is_finite());
    }

    #[test]
    fn zoom_about_a_fixed_anchor_is_reversible() {
        let mut camera = test_camera();
        let original = camera.clone();
        let anchor = original.origin + original.axes().forward * 100.0;

        camera.zoom_about_anchor(2.0, anchor);
        assert_vec_near(camera.origin, Vec3::new(0.0, 0.0, 105.0));
        assert_vec_near(camera.target, Vec3::new(0.0, 0.0, 100.0));

        camera.zoom_about_anchor(0.5, anchor);
        assert_vec_near(camera.origin, original.origin);
        assert_vec_near(camera.target, original.target);
        assert_vec_near(camera.axes().forward, original.axes().forward);
    }

    #[test]
    fn zoom_about_anchor_ignores_invalid_or_behind_anchors() {
        let mut camera = test_camera();
        let untouched = camera.clone();

        camera.zoom_about_anchor(0.5, Vec3::new(0.0, 0.0, 10.0));
        camera.zoom_about_anchor(0.5, camera.origin);
        camera.zoom_about_anchor(f32::NAN, Vec3::new(0.0, 0.0, -95.0));
        camera.zoom_about_anchor(0.0, Vec3::new(0.0, 0.0, -95.0));
        camera.zoom_about_anchor(0.5, Vec3::new(f32::NAN, 0.0, 0.0));
        assert_eq!(camera, untouched);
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
    fn fov_changes_how_wide_the_image_plane_is() {
        let mut camera = test_camera();
        let narrow = camera.basis(400, 400).right.length();
        camera.fov_degrees = 90.0;
        let wide = camera.basis(400, 400).right.length();
        assert_near(wide / narrow, 2.0);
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
