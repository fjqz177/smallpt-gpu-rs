//! 渲染层：把「场景 + 相机」变成每个像素的辐射亮度估计。
//!
//! 目前提供两条路线：
//!
//! - [`cpu`]：逐行可读的 CPU 参考实现，用来教学、单元测试、拾取与对照快照；
//! - [`gpu`]：WGSL 计算着色器版本，管理 GPU 资源、显示纹理与读回，并与 CPU 版消费同样的随机数序列。
//!
//! 两条路线共享 [`crate::camera`]（射线生成）、[`crate::sampling`]（采样分布）与
//! [`crate::rng`]（随机数）的约定，也共享 [`tonemap`] 的显示编码；两者都支持显式
//! SmallptGPU、经典 smallpt 与 smallpaint 绘画感三种追踪语义。

pub mod cpu;
pub mod gpu;
pub mod tonemap;
