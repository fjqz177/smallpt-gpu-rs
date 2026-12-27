//! 三维向量、颜色与射线。
//!
//! 这是整个渲染器最基础的一层，刻意不借助外部数学库：
//! 路径追踪只用得到加减乘、点积、叉积和归一化，手写一遍能让每个公式都摆在明面上。
//! 在本项目里，`Vec3` 同时扮演三种角色：
//!
//! - **位置**：球心、相机位置；
//! - **方向**：光线方向、法线；
//! - **颜色**：RGB 辐射亮度（radiance）、材质反照率。
//!
//! 两个 `Vec3` 相乘时是**逐分量相乘**（`a * b`），因为着色器里最常见的
//! 颜色调制就是「光线能量 × 物体颜色」。标量缩放写作 `v * 2.0`。

use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

use bytemuck::{Pod, Zeroable};

/// 三维单精度浮点向量，也用作 RGB 颜色。
///
/// `#[repr(C)]` 保证它就是连续的三个 `f32`，因此可以安全地（通过 `bytemuck`）
/// 直接上传到 GPU 缓冲。`Vec3` 没有填充字节，大小永远是 12 字节。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

// 编译期确认 GPU 数据布局的前提：三个 f32 紧密排列、无填充。
const _: () = assert!(size_of::<Vec3>() == 12);

impl Vec3 {
    /// 原点、黑色或「零向量」。
    pub const ZERO: Self = Self::splat(0.0);
    /// 三个分量都为 1。
    pub const ONE: Self = Self::splat(1.0);
    /// +X 方向的单位向量。
    pub const X: Self = Self::new(1.0, 0.0, 0.0);
    /// +Y 方向的单位向量（本项目的「世界向上」）。
    pub const Y: Self = Self::new(0.0, 1.0, 0.0);
    /// +Z 方向的单位向量。
    pub const Z: Self = Self::new(0.0, 0.0, 1.0);

    /// 逐分量构造一个向量。
    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// 三个分量都等于 `value`。
    #[inline]
    pub const fn splat(value: f32) -> Self {
        Self::new(value, value, value)
    }

    /// 从数组构造，方便与 GPU 缓冲或常量表互转。
    #[inline]
    pub const fn from_array(values: [f32; 3]) -> Self {
        Self::new(values[0], values[1], values[2])
    }

    /// 转为 `[f32; 3]`，用于写入 GPU 结构体或测试断言。
    #[inline]
    pub const fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    /// 点积。几何上等于两向量长度乘以夹角余弦。
    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// 叉积。结果同时垂直于两个输入向量，长度等于二者张成平行四边形的面积。
    ///
    /// 遵循右手定则；原版相机模型依赖它来确定「右」和「上」的方向。
    #[inline]
    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// 长度的平方。比较长度时优先用它，省一次开方。
    #[inline]
    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    /// 欧氏长度（模长）。
    #[inline]
    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    /// 归一化为单位向量；零向量会得到 NaN。
    ///
    /// 相机等可能遇到退化输入的地方会用 [`Self::normalized_or_zero`]。
    #[inline]
    pub fn normalize(self) -> Self {
        self / self.length()
    }

    /// 尽量归一化；长度小到无法确定方向时返回零向量。
    #[inline]
    pub fn normalized_or_zero(self) -> Self {
        let len_sq = self.length_sq();
        if len_sq > 1.0e-20 {
            self / len_sq.sqrt()
        } else {
            Self::ZERO
        }
    }

    /// 逐分量取较小值。
    #[inline]
    pub fn min(self, other: Self) -> Self {
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    /// 逐分量取较大值。
    #[inline]
    pub fn max(self, other: Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }

    /// 逐分量限制到 `[low, high]`。
    #[inline]
    pub fn clamp(self, low: f32, high: f32) -> Self {
        Self::new(
            self.x.clamp(low, high),
            self.y.clamp(low, high),
            self.z.clamp(low, high),
        )
    }

    /// 线性插值：`t = 0` 返回 `self`，`t = 1` 返回 `other`。
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        self + (other - self) * t
    }

    /// 是否三个分量都是有限数（既非无穷也非 NaN）。
    #[inline]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// 最大分量。用于把颜色亮度压成单个指标做统计。
    #[inline]
    pub fn max_component(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }
}

impl Add for Vec3 {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl AddAssign for Vec3 {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl Sub for Vec3 {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl SubAssign for Vec3 {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}

impl Neg for Vec3 {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;

    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl Mul<Vec3> for f32 {
    type Output = Vec3;

    #[inline]
    fn mul(self, rhs: Vec3) -> Vec3 {
        rhs * self
    }
}

/// 逐分量相乘：颜色调制的常用写法。
impl Mul<Vec3> for Vec3 {
    type Output = Self;

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::new(self.x * rhs.x, self.y * rhs.y, self.z * rhs.z)
    }
}

impl MulAssign<f32> for Vec3 {
    #[inline]
    fn mul_assign(&mut self, rhs: f32) {
        *self = *self * rhs;
    }
}

impl MulAssign<Vec3> for Vec3 {
    #[inline]
    fn mul_assign(&mut self, rhs: Vec3) {
        *self = *self * rhs;
    }
}

impl Div<f32> for Vec3 {
    type Output = Self;

    #[inline]
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs, self.z / rhs)
    }
}

impl DivAssign<f32> for Vec3 {
    #[inline]
    fn div_assign(&mut self, rhs: f32) {
        *self = *self / rhs;
    }
}

/// 一条射线：`origin + t * direction`，其中 `t > 0` 的部分才在「前方」。
///
/// 常规路径（相机、显式与经典模式）约定 `direction` 是单位向量（相机生成光线、
/// 弹射反射/折射方向时都会归一化），这样 `t` 就直接等于传播距离。
/// 例外是 smallpaint 绘画感模式：为复刻上游 bug，它会把 `normal + local` 这类
/// 未归一化方向直接作为下一条射线，因此该模式下 `t` 不一定等于几何距离，
/// smallpaint 求交器也刻意沿用「方向是单位向量」的错误假设。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    /// 用起点和方向构造射线。
    #[inline]
    pub const fn new(origin: Vec3, direction: Vec3) -> Self {
        Self { origin, direction }
    }

    /// 射线上距离起点为 `t` 的点。
    #[inline]
    pub fn at(self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 比较浮点数时允许一点舍入误差。
    fn assert_near(a: f32, b: f32) {
        assert!((a - b).abs() < 1.0e-5, "{a} 与 {b} 不接近");
    }

    #[test]
    fn arithmetic_works_component_wise() {
        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(0.5, -1.0, 4.0);
        assert_eq!(a + b, Vec3::new(1.5, 1.0, 7.0));
        assert_eq!(a - b, Vec3::new(0.5, 3.0, -1.0));
        assert_eq!(a * 2.0, Vec3::new(2.0, 4.0, 6.0));
        assert_eq!(2.0 * a, a * 2.0);
        assert_eq!(a * b, Vec3::new(0.5, -2.0, 12.0));
        assert_eq!(a / 2.0, Vec3::new(0.5, 1.0, 1.5));
        assert_eq!(-a, Vec3::new(-1.0, -2.0, -3.0));
    }

    #[test]
    fn dot_and_cross_follow_geometry() {
        let x = Vec3::X;
        let y = Vec3::Y;
        let z = Vec3::Z;

        // 右手坐标系：X × Y = Z；垂直向量点积为 0。
        assert_eq!(x.cross(y), z);
        assert_eq!(y.cross(z), x);
        assert_eq!(z.cross(x), y);
        assert_eq!(x.cross(x), Vec3::ZERO);
        assert_near(x.dot(y), 0.0);

        // 点积与叉积模长的经典恒等式：|a × b|² = |a|²|b|² - (a·b)²。
        let a = Vec3::new(1.0, -2.0, 0.5);
        let b = Vec3::new(-0.25, 3.0, 2.0);
        let lhs = a.cross(b).length_sq();
        let rhs = a.length_sq() * b.length_sq() - a.dot(b) * a.dot(b);
        assert_near(lhs, rhs);
    }

    #[test]
    fn normalize_produces_unit_length() {
        let v = Vec3::new(3.0, 4.0, 12.0);
        let n = v.normalize();
        assert_near(n.length(), 1.0);
        // 方向不变：与原向量的叉积应为零。
        assert!(n.cross(v.normalized_or_zero()).length() < 1.0e-5);
    }

    #[test]
    fn normalized_or_zero_rejects_degenerate_vector() {
        assert_eq!(Vec3::ZERO.normalized_or_zero(), Vec3::ZERO);
        let n = Vec3::new(0.0, 5.0, 0.0).normalized_or_zero();
        assert_eq!(n, Vec3::Y);
    }

    #[test]
    fn color_and_clamp_helpers() {
        let c = Vec3::new(-0.5, 0.5, 2.0).clamp(0.0, 1.0);
        assert_eq!(c, Vec3::new(0.0, 0.5, 1.0));
        assert_eq!(c.max_component(), 1.0);
        assert_eq!(Vec3::ZERO.lerp(Vec3::ONE, 0.25), Vec3::splat(0.25));
        assert!(c.is_finite());
        assert!(!Vec3::new(f32::NAN, 0.0, 0.0).is_finite());
    }

    #[test]
    fn ray_evaluates_points_along_direction() {
        let ray = Ray::new(Vec3::new(1.0, 2.0, 3.0), Vec3::X);
        let p = ray.at(4.0);
        assert_eq!(p, Vec3::new(5.0, 2.0, 3.0));
    }

    #[test]
    fn vec3_has_the_expected_gpu_friendly_layout() {
        assert_eq!(size_of::<Vec3>(), 12);
        assert_eq!(align_of::<Vec3>(), 4);
        assert_eq!(bytemuck::bytes_of(&Vec3::new(1.0, 2.0, 3.0)).len(), 12);
    }
}
