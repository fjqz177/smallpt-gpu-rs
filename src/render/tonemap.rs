//! 色调映射与显示编码：把线性辐射亮度变成能放进 8 位显示器的像素。
//!
//! 路径追踪器内部一直在**线性空间**计算：两个颜色相加就代表两束光能量相加。
//! 但显示器期待的是经过伽马编码的 sRGB 数值。如果直接把线性值乘 255，
//! 暗部会显得过暗——这就是原版最后一步 `pow(clamp(c, 0, 1), 1/2.2)` 存在的原因。
//!
//! 本项目默认的 [`ToneMap::Clamp`] + `gamma = 2.2`（`EV = 0`）与原版逐像素等价；
//! 另外提供两种常见的电影感色调映射，只是**显示变换**，不会改动采样结果或累积缓冲。
//! 切换色调映射无需重新采样：GPU 的 `present` 入口会用同一份累积缓冲重新出图。

use crate::math::Vec3;

/// 默认伽马值（原版写死 2.2）。
pub const DEFAULT_GAMMA: f32 = 2.2;
/// 默认曝光补偿（单位 EV，0 表示不作调整）。
pub const DEFAULT_EXPOSURE_EV: f32 = 0.0;

/// 可选的色调映射曲线。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum ToneMap {
    /// 原版做法：先压掉负值并按 EV 曝光（乘 `2^EV`），再把映射结果钳制到 `[0, 1]`，
    /// 最后做伽马编码；默认 `EV = 0` 时与原版先截断后伽马等价。
    #[default]
    Clamp = 0,
    /// Reinhard：`x / (1 + x)`，让高光平缓滚降、不容易整片死白。
    Reinhard = 1,
    /// ACES 电影的近似拟合（Narkowicz 2015），对比度更高、颜色更「胶片」。
    Aces = 2,
}

impl ToneMap {
    /// 界面下拉框里的全部选项。
    pub const ALL: [ToneMap; 3] = [ToneMap::Clamp, ToneMap::Reinhard, ToneMap::Aces];

    /// 传给 WGSL 的 `globals.tone_map` 的整数编号。
    #[inline]
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// 从编号还原；未知编号按默认的 `Clamp` 处理。
    #[inline]
    pub const fn from_code(code: u32) -> Self {
        match code {
            1 => ToneMap::Reinhard,
            2 => ToneMap::Aces,
            _ => ToneMap::Clamp,
        }
    }

    /// 界面显示名。
    pub const fn label(self) -> &'static str {
        match self {
            ToneMap::Clamp => "原版截断（Clamp）",
            ToneMap::Reinhard => "Reinhard 柔和滚降",
            ToneMap::Aces => "ACES 电影近似",
        }
    }

    /// 给界面用的简短说明。
    pub const fn description(self) -> &'static str {
        match self {
            ToneMap::Clamp => "曝光后直接截断超过 1 的亮度，EV = 0 时与原版 C++/Python 的观感一致",
            ToneMap::Reinhard => "x / (1 + x)，高光更柔和，亮部细节更多",
            ToneMap::Aces => "Krzysztof Narkowicz 的 ACES 拟合，对比更强、更有胶片感",
        }
    }
}

/// 对线性亮度做曝光与色调映射，返回线性显示值（尚未伽马编码），范围 `[0, 1]`。
///
/// 曝光用 EV（档）表示：`exposure_ev = 1.0` 表示亮度乘 2，`-1.0` 表示减半。
/// 这与相机上的「加一档曝光」含义相同，方便从零开始理解。
pub fn map_tone(linear: f32, tone_map: ToneMap, exposure_ev: f32) -> f32 {
    // 先压掉负值（数值误差可能产生 −1e-7），再统一乘曝光系数。
    let exposed = linear.max(0.0) * 2.0_f32.powf(exposure_ev);
    let mapped = match tone_map {
        ToneMap::Clamp => exposed,
        ToneMap::Reinhard => exposed / (1.0 + exposed),
        ToneMap::Aces => {
            let x = exposed;
            (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)
        }
    };
    mapped.clamp(0.0, 1.0)
}

/// 单个通道的完整显示编码：曝光 → 色调映射 → 伽马编码，结果在 `[0, 1]`。
///
/// 这必须与 `shader.wgsl` 里的 `tone_map_channel` 保持一致。
pub fn encode_channel(linear: f32, tone_map: ToneMap, exposure_ev: f32, gamma: f32) -> f32 {
    let mapped = map_tone(linear, tone_map, exposure_ev);
    mapped.powf(1.0 / gamma.max(0.05))
}

/// 把线性 RGB 编码成 0–255 的显示像素（写 PNG 与 CPU 对照时用）。
///
/// 默认 `ToneMap::Clamp`、`exposure_ev = 0`、`gamma = 2.2` 时，
/// 就是原版的 `toInt(x) = (int)(pow(clamp(x, 0, 1), 1/2.2) * 255 + 0.5)`。
pub fn encode_rgb8(linear: Vec3, tone_map: ToneMap, exposure_ev: f32, gamma: f32) -> [u8; 3] {
    let encode = |channel: f32| -> u8 {
        (encode_channel(channel, tone_map, exposure_ev, gamma) * 255.0 + 0.5) as u8
    };
    [encode(linear.x), encode(linear.y), encode(linear.z)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(a: f32, b: f32) {
        assert!((a - b).abs() < 1.0e-5, "{a} 与 {b} 不接近");
    }

    #[test]
    fn clamp_mode_reproduces_the_original_gamma_curve() {
        let value = 0.5_f32;
        let expected: u8 = ((value.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u32) as u8;
        assert_eq!(
            encode_rgb8(Vec3::splat(value), ToneMap::Clamp, 0.0, 2.2)[0],
            expected
        );
    }

    #[test]
    fn out_of_range_values_are_handled_predictably() {
        assert_eq!(
            encode_rgb8(Vec3::splat(-4.0), ToneMap::Clamp, 0.0, 2.2),
            [0, 0, 0]
        );
        assert_eq!(
            encode_rgb8(Vec3::splat(4.0), ToneMap::Clamp, 0.0, 2.2),
            [255, 255, 255]
        );
        // 任何模式下都不允许 panic 或越界。
        for tone_map in ToneMap::ALL {
            for value in [-1.0, 0.0, 0.5, 1.0, 10.0, 1000.0] {
                for ev in [-4.0, 0.0, 4.0] {
                    // 调用本身不应 panic；u8 的取值天然在 0..=255。
                    let _ = encode_rgb8(Vec3::splat(value), tone_map, ev, 2.2);
                }
            }
        }
    }

    #[test]
    fn exposure_ev_one_doubles_the_linear_signal() {
        let base = map_tone(0.1, ToneMap::Clamp, 0.0);
        let brighter = map_tone(0.1, ToneMap::Clamp, 1.0);
        assert_near(brighter, (base * 2.0).min(1.0));
        assert_near(map_tone(0.1, ToneMap::Clamp, -1.0), base * 0.5);
    }

    #[test]
    fn reinhard_and_aces_never_exceed_one_and_are_monotonic() {
        for tone_map in [ToneMap::Reinhard, ToneMap::Aces] {
            let mut previous = -1.0;
            for step in 0..200 {
                let value = step as f32 * 0.25;
                let mapped = map_tone(value, tone_map, 0.0);
                assert!((0.0..=1.0).contains(&mapped));
                assert!(mapped + 1.0e-6 >= previous, "色调映射应单调不减");
                previous = mapped;
            }
        }
    }

    #[test]
    fn gamma_changes_encoding_not_linear_mapping() {
        let linear = map_tone(0.5, ToneMap::Clamp, 0.0);
        let g22 = encode_channel(0.5, ToneMap::Clamp, 0.0, 2.2);
        let g10 = encode_channel(0.5, ToneMap::Clamp, 0.0, 1.0);
        assert_near(g10, linear);
        assert!(g22 > g10, "大于 1 的伽马值会提亮显示编码");
    }
}
