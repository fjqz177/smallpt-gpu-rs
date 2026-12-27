//! `smallpt-gpu-rs` 的库入口。
//!
//! 把全部逻辑放进库 crate，而不是只写在 `main.rs` 里，有两个好处：
//! 1. `main.rs` 只负责启动界面，渲染代码可以被集成测试直接调用；
//! 2. 模块边界更清楚：数学 → 相机/随机数 → 场景 → 渲染 → 界面。
//!
//! 各层职责见仓库的 `docs/architecture.md` 与各模块顶部的说明。

#![forbid(unsafe_code)]

pub mod app;
pub mod branding;
pub mod camera;
pub mod export;
pub mod history;
pub mod logging;
pub mod math;
pub mod navigation;
pub mod render;
pub mod rng;
pub mod sampling;
pub mod scene;
pub mod ui;
pub mod windowing;
