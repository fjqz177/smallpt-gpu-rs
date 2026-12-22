//! 采样工具：均匀球面采样与余弦加权半球采样。
//!
//! 路径追踪的「魔法」大多发生在采样器里：我们不可能枚举所有入射方向，
//! 只能用随机方向做蒙特卡洛估计。这里的两个函数与 WGSL 内核里的同名函数一一对应，
//! 随机数消耗顺序也完全相同，GPU/CPU 才能在同一组种子上做对照。

use crate::math::Vec3;
use crate::rng::Rng;

/// 在单位球面上**按面积均匀**地取一个方向。
///
/// 原版内核用它来给球形光源的表面均匀选点（直接光采样）。
///
/// 思路：球面上的面积微元 `dA = sinθ dθ dφ`。令 `z = cosθ` 在 `[-1, 1)` 上均匀分布，
/// 再让 `φ` 在 `[0, 2π)` 上均匀分布，就能得到面积均匀的方向：
///
/// ```text
/// z = 1 - 2·u₁          （即 cosθ 均匀）
/// r = sqrt(1 - z²)      （sinθ，避免开方负数）
/// φ = 2π·u₂
/// (r·cosφ, r·sinφ, z)
/// ```
///
/// 注意：结果方向本身是球面坐标，与场景无关；调用方再加上光源中心并乘半径。
pub fn sample_uniform_sphere(rng: &mut Rng) -> Vec3 {
    let u1 = rng.next_f32();
    let u2 = rng.next_f32();
    let z = 1.0 - 2.0 * u1;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let phi = 2.0 * std::f32::consts::PI * u2;
    Vec3::new(r * phi.cos(), r * phi.sin(), z)
}

/// 按余弦加权在单位法线 `normal` 指向的半球内采样一个新方向。
///
/// 这对应漫反射（Lambertian）的 BRDF：`f(ω) ∝ cosθ`。
/// 如果按概率密度 `p(ω) = cosθ / π` 采样，那么「BRDF × 余弦 / 概率」正好等于 1，
/// 于是漫反射弹射只需要把路径吞吐量乘以物体颜色，不必额外加权——这就是常见的
/// 「Malley 方法」/余弦加权半球采样。
///
/// 实现刻意沿用原版的 `u, v, w` 局部正交基构造与随机数消耗顺序：
///
/// ```text
/// r1 = 2π·u₁, r2 = u₂
/// dir = u·cos(r1)·sqrt(r2) + v·sin(r1)·sqrt(r2) + w·sqrt(1 - r2)
/// ```
///
/// 其中 `w = normal`，`u`、`v` 与 `w` 构成右手正交基。
/// 因为 `sqrt(1 - r2) = cosθ`，这个方向天然落在 `normal` 一侧，且越靠近法线越密。
pub fn sample_cosine_hemisphere(normal: Vec3, rng: &mut Rng) -> Vec3 {
    let r1 = 2.0 * std::f32::consts::PI * rng.next_f32();
    let r2 = rng.next_f32();
    let r2s = r2.sqrt();

    let w = normal;
    // 选一根和 w 不（几乎）平行的参考轴，再叉积出正交基。阈值 0.1 沿用原版。
    let a = if w.x.abs() > 0.1 { Vec3::Y } else { Vec3::X };
    let u = a.cross(w).normalize();
    let v = w.cross(u);

    let dir = u * (r1.cos() * r2s) + v * (r1.sin() * r2s) + w * (1.0 - r2).max(0.0).sqrt();
    dir.normalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::seed_for_pixel;

    fn rng() -> Rng {
        Rng::new(seed_for_pixel(12_345, 0, 0))
    }

    #[test]
    fn uniform_sphere_directions_have_unit_length() {
        let mut r = rng();
        for _ in 0..4096 {
            let d = sample_uniform_sphere(&mut r);
            assert!(
                (d.length() - 1.0).abs() < 1.0e-5,
                "球面采样方向不是单位向量: {d:?}"
            );
            assert!(d.is_finite());
            assert!(d.z >= -1.0001 && d.z <= 1.0001);
        }
    }

    #[test]
    fn uniform_sphere_is_balanced_around_zero() {
        let mut r = rng();
        let n = 8192;
        let mut mean = Vec3::ZERO;
        for _ in 0..n {
            mean += sample_uniform_sphere(&mut r);
        }
        mean /= n as f32;
        // 每个分量的标准差约为 1/sqrt(3n) ≈ 0.0064，0.03 是很宽松的容差。
        assert!(
            mean.length() < 0.03,
            "均匀球面样本的方向均值应接近零: {mean:?}"
        );
    }

    #[test]
    fn cosine_hemisphere_stays_on_the_normal_side() {
        let normals = [
            Vec3::Y,
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(1.0, 2.0, -0.5).normalize(),
            Vec3::new(-0.2, 0.1, 0.9).normalize(),
        ];
        let mut r = rng();
        for normal in normals {
            for _ in 0..2048 {
                let d = sample_cosine_hemisphere(normal, &mut r);
                assert!((d.length() - 1.0).abs() < 1.0e-4, "半球样本不是单位向量");
                assert!(d.dot(normal) >= -1.0e-5, "样本跑到了法线的背面: {d:?}");
            }
        }
    }

    #[test]
    fn cosine_hemisphere_mean_points_along_the_normal() {
        // 对 p(ω) ∝ cosθ/π 的分布，E[ω] 沿法线方向，大小是 2/3。
        let normal = Vec3::new(0.3, 0.8, -0.5).normalize();
        let mut r = rng();
        let n = 16_384;
        let mut mean = Vec3::ZERO;
        for _ in 0..n {
            mean += sample_cosine_hemisphere(normal, &mut r);
        }
        mean /= n as f32;
        let expected = normal * (2.0 / 3.0);
        assert!(
            (mean - expected).length() < 0.02,
            "均值 {mean:?} 应接近 {expected:?}"
        );
    }

    #[test]
    fn samplers_are_reproducible_from_the_same_rng_state() {
        let mut a = rng();
        let mut b = rng();
        for _ in 0..64 {
            assert_eq!(sample_uniform_sphere(&mut a), sample_uniform_sphere(&mut b));
        }

        let mut a = rng();
        let mut b = rng();
        for _ in 0..64 {
            assert_eq!(
                sample_cosine_hemisphere(Vec3::Y, &mut a),
                sample_cosine_hemisphere(Vec3::Y, &mut b)
            );
        }
    }
}
