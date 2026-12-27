# 第三方许可说明

## smallpaint（MITNC-1.0）

本仓库的 **smallpaint 绘画感模式**源自 Károly Zsolnai-Fehér 的 smallpaint（2010），
2026-12-20 由作者在 <https://github.com/twominutepapers/smallpaint> 公开。涉及：

- [`scenes/smallpaint.scn`](../scenes/smallpaint.scn)：根据 `smallpaint_painterly.cpp` 的
  10 个图元（六个平面用巨型球面近似、坐标旋转到 +Y 朝上）改写；
- `src/render/cpu.rs` 的 `radiance_smallpaint_painterly` 与 smallpaint 专用求交/法线；
- `src/render/shader.wgsl` 的 `radiance_smallpaint` 及对应的 WGSL 辅助函数；
- `src/sampling.rs` 的 `radical_inverse_base2` 与 `smallpaint_correlated_hemisphere`。

这些部分按上游的 **MIT + NO CLAUDE License（MITNC-1.0）** 使用；完整许可见
[`MITNC-1.0.txt`](MITNC-1.0.txt)。上游条款要求副本保留其版权与许可声明，并包含其
第 2 条（针对 Anthropic / Claude 相关方的排除条款）。该条排除对相关方的许可，并要求其他
被许可方不得向这些排除方转许可或提供作品（第 2(c) 条）；遵守这些条件时，其他独立使用者
的使用不受影响；本项目其余原创部分继续采用根目录的 MIT License。
