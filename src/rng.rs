//! 可复现的伪随机数：PCG 哈希 + 每样本独立的随机数流。
//!
//! # 为什么不再照搬原版的种子缓冲？
//!
//! 原版内核为每个像素保存一对着色的 32 位种子，每执行一次内核就原地更新并写回显存。
//! 那样做能工作，但有一个教学上的麻烦：**结果依赖「之前跑过几次」**，
//! 如果调度顺序变了，图像也会跟着变；重置采样时还得小心恢复种子。
//!
//! Rust 版保留「每个像素、每个样本都有独立随机数流」的思想，但改成：
//!
//! 1. 用纯函数 [`pcg_hash`] 把 **用户种子 + 像素编号 + 样本编号** 混合成一个 32 位状态；
//! 2. 每条光路只在自己函数内的 [`Rng`] 上消耗随机数，不需要种子缓冲。
//!
//! 这样同样的场景、分辨率、种子和样本编号永远得到同样的结果（CPU 与 GPU 也能逐样本对齐），
//! 方便做回归测试，也更容易讲清楚「蒙特卡洛估计」到底在估计什么。
//!
//! 算法来自 Melissa O'Neill 的 PCG 系列：`pcg_hash` 是 32 位状态的 PCG hash，
//! 输出使用 RXS-M-XS-32 置换（不是 64 位状态 `pcg32` 的 XSH-RR）。
//! 它足够用于渲染采样，**但绝不适合密码学或安全用途**。

/// 单次 PCG 哈希：把任意 32 位输入雪崩成一个看起来毫无规律的 32 位输出。
///
/// 常数来自 PCG 论文附带的参考实现。Rust 在开启溢出检查的构建（如 dev profile）里
/// 会让 `u32` 溢出 panic，release 默认回绕；所以这里全部显式使用 `wrapping_*`，
/// 与 WGSL 的 `u32` 自然回绕保持一致。
#[inline]
pub fn pcg_hash(input: u32) -> u32 {
    let state = input.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28).wrapping_add(4))) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// 为「某个像素的某个样本」混合出一份独立的初始随机数状态。
///
/// - `seed`：用户在界面里可以更换的全局种子；
/// - `pixel_index`：按行优先排列的像素编号 `y * width + x`；
/// - `sample_index`：从 0 开始的样本编号。
///
/// 三个输入先各自混合再异或，避免相邻像素、相邻样本的随机序列高度相关。
/// WGSL 内核里有一份逐字对应的 `seed_for_pixel`，两边必须保持一致。
#[inline]
pub fn seed_for_pixel(seed: u32, pixel_index: u32, sample_index: u32) -> u32 {
    let pixel_mix = pcg_hash(pixel_index ^ 0x9E37_79B9);
    let sample_mix = pcg_hash(sample_index.wrapping_add(0x85EB_CA6B));
    pcg_hash(seed ^ pixel_mix ^ sample_mix)
}

/// 32 位状态的 PCG 随机数流。
///
/// 一条路径（一次 `radiance` 调用）持有一个 `Rng`，每次弹射、每次采样都从它取数。
/// 克隆它就能在同一位置分叉做 A/B 实验，这在对拍 CPU/GPU 时很有用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u32,
}

impl Rng {
    /// 用给定的 32 位状态创建随机数流。
    pub fn new(state: u32) -> Self {
        Self { state }
    }

    /// 生成下一个 32 位无符号整数。
    ///
    /// 这是 PCG 32 位 hash 的输出函数（PCG-RXS-M-XS-32）：状态先做一次 LCG 推进，
    /// 再经随机移位、乘法与异或移位输出；它不是 `pcg32` 的 XSH-RR 输出置换。
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(747_796_405)
            .wrapping_add(2_891_336_453);
        let word = ((self.state >> ((self.state >> 28).wrapping_add(4))) ^ self.state)
            .wrapping_mul(277_803_737);
        (word >> 22) ^ word
    }

    /// 生成 `[0, 1)` 上的均匀单精度浮点数。
    ///
    /// 取高 24 位（尾数精度），乘以 `2^-24`：结果永远小于 1，可以安心地当概率使用。
    /// 不使用 `as f32 / u32::MAX as f32`，因为那样有极小概率恰好得到 1.0。
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    /// 生成 `[-0.5, 0.5)` 上的对称抖动，用于像素内的抗锯齿采样。
    #[inline]
    pub fn next_signed(&mut self) -> f32 {
        self.next_f32() - 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcg_hash_matches_an_independent_python_implementation() {
        // 这几个向量由一份独立的 Python 实现算出，用来防止改坏常量或移位。
        let cases = [
            (0, 129_708_002),
            (1, 2_831_084_092),
            (42, 1_223_963_391),
            (2026, 745_572_388),
        ];
        for (input, expected) in cases {
            assert_eq!(pcg_hash(input), expected, "pcg_hash({input}) 不匹配");
        }
    }

    #[test]
    fn rng_stream_is_stable_and_deterministic() {
        let mut a = Rng::new(42);
        let got: Vec<u32> = (0..5).map(|_| a.next_u32()).collect();
        assert_eq!(
            got,
            [
                1_223_963_391,
                1_180_595_976,
                2_715_732_808,
                1_427_904_528,
                2_166_696_709
            ]
        );

        let mut b = Rng::new(42);
        let again: Vec<u32> = (0..5).map(|_| b.next_u32()).collect();
        assert_eq!(got, again, "同一状态必须产生同一序列");
    }

    #[test]
    fn different_seeds_produce_different_streams() {
        let mut a = Rng::new(1);
        let mut b = Rng::new(2);
        let differ = (0..8).any(|_| a.next_u32() != b.next_u32());
        assert!(differ);
    }

    #[test]
    fn floats_stay_in_range_and_are_roughly_uniform() {
        let mut rng = Rng::new(7);
        let mut sum = 0.0_f64;
        let count = 100_000;
        for _ in 0..count {
            let value = rng.next_f32();
            assert!((0.0..1.0).contains(&value), "next_f32 越界: {value}");
            sum += f64::from(value);
        }
        let mean = sum / f64::from(count);
        assert!((mean - 0.5).abs() < 0.01, "均值应接近 0.5，实际 {mean}");

        for _ in 0..1000 {
            let signed = rng.next_signed();
            assert!((-0.5..0.5).contains(&signed));
        }
    }

    #[test]
    fn seed_for_pixel_matches_expected_vector_and_varies() {
        // 与 rng.rs 顶部描述的混合公式相同的独立实现算出的结果。
        assert_eq!(seed_for_pixel(2026, 192_400, 0), 0x5458_497D);

        let base = seed_for_pixel(2026, 100, 0);
        assert_ne!(base, seed_for_pixel(2026, 101, 0), "相邻像素的种子应不同");
        assert_ne!(base, seed_for_pixel(2026, 100, 1), "相邻样本的种子应不同");
        assert_ne!(base, seed_for_pixel(2027, 100, 0), "不同用户种子应不同");
    }

    #[test]
    fn factory_is_equivalent_to_manual_history() {
        // 文档里的承诺：seed_for_pixel 只是给 Rng 一个初始状态，之后完全确定。
        let seed = seed_for_pixel(9, 77, 3);
        let first: Vec<u32> = (0..3).map(|_| Rng::new(seed).next_u32()).collect();
        let rng = Rng::new(seed);
        let mut second = Vec::new();
        for _ in 0..3 {
            second.push(rng.clone().next_u32());
        }
        assert_eq!(first, second);
        assert_eq!(first[0], pcg_hash(seed));
    }
}
