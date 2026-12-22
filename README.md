# smallpt-gpu-rs

用 Rust 重写的 **SmallptGPU2** 教学演示：保留经典的蒙特卡洛路径追踪算法，
用现代的 **wgpu / WGSL** 计算着色器在 GPU 上加速，并配上一套全新的
**egui 中文界面**、中文注释与配套文档。项目同时提供一份清晰的 CPU 参考实现，
方便对照学习算法本身以及验证 GPU 的输出。

> 项目正在按可运行的小里程碑逐步搭建中：先做数学、相机、场景与 CPU 参考实现，
> 再接 wgpu 内核、界面与文档。完整说明会在稳定后补齐。

## 许可与致谢

- 本项目采用 MIT 许可证，见 [LICENSE](LICENSE)。
- 原版 SmallptGPU2：© 2009 David Bucciarelli（MIT）。
- 原始 smallpt：© 2008 Kevin Beason（MIT）。
- 算法移植过程中参考了作者自己的 Python 移植版 smallpt-gpu-py。
