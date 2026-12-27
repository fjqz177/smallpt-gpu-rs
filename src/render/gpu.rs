//! wgpu 计算后端：把 `shader.wgsl` 跑在 GPU 上，并管理所有缓冲与纹理。
//!
//! # 为什么用 wgpu？
//!
//! 原版依赖 2010 年代的 OpenCL SDK 和 GLUT，今天的机器上往往凑不齐编译环境。
//! `wgpu` 是 Rust 生态里成熟的跨平台图形/计算抽象：同一份 WGSL 代码在 Windows 上
//! 走 DX12 或 Vulkan，在 macOS 上走 Metal，在 Linux 上走 Vulkan。我们只需要
//! `cargo run`，不用安装任何厂商 SDK。
//!
//! # 一次「渲染一批样本」发生了什么？
//!
//! 一次 `render_samples(K)` 的提交顺序：
//!
//! ```text
//! 宿主写 Globals（样本编号、本批样本数等）
//!     │
//!     ▼
//! compute pass 1 · accumulate
//!     每像素采样 K 次（按 tracing_mode 分派）→ 累加缓冲
//!     │
//!     ▼
//! compute pass 2 · present
//!     累积值 / 样本数 → 色调映射 → RGBA8 显示纹理
//!     │
//!     ▼
//! 提交队列 → 等待 GPU 完成（同步，便于计时与读回）
//! ```
//!
//! 显示纹理（`display_texture`）可以被 egui 直接采样绘制，也可以被读回保存成 PNG。
//! 累积缓冲用 `vec4<f32>`：xyz 是辐射亮度总和，w 是已采样次数。这样切换色调映射
//! 只需要重新跑 `present`，不会丢掉已经积累的样本。
//!
//! # 与 CPU 参考实现的关系
//!
//! 本模块不改变算法：随机数顺序、像素坐标、材质分支都严格照着 `cpu.rs` 写。
//! `gpu_and_cpu_agree_for_cornell_statistically` 测试会拿同一组种子对比两条路径的累积结果。

use std::borrow::Cow;
use std::mem::size_of;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use crate::camera::CameraBasis;
use crate::math::Vec3;
use crate::render::cpu::CLASSIC_SUBPIXEL_COUNT;
use crate::render::tonemap::{DEFAULT_EXPOSURE_EV, DEFAULT_GAMMA, ToneMap};
use crate::scene::{Quad, Scene, Sphere};

/// 计算着色器的工作组边长：`@workgroup_size(8, 8, 1)`。
///
/// 主机端按 8×8 的块向上取整来派发工作组。边界像素会在着色器里直接 return。
pub const WORKGROUP_SIZE: u32 = 8;

/// 默认随机种子（界面可以改；同一个种子 + 同一场景 + 同一分辨率的输出可复现）。
pub const DEFAULT_SEED: u32 = 2026;

/// 渲染分辨率的硬上限，避免误输入导致显存分配失控。
pub const MAX_DIMENSION: u32 = 8192;

// ============================================================================
// 与 WGSL 对应的数据结构
// ============================================================================

/// GPU 版本的球体。与 WGSL 的 `GpuSphere` 必须**逐字节**一致。
///
/// 把字段排成 `vec3 + 标量` 的节奏，正好填满 WGSL 里 `vec3<f32>` 的 16 字节对齐空位，
/// 所以 Rust 侧的 `#[repr(C)]` 结构体没有额外填充，大小为 48 字节。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuSphere {
    /// 球心 (xyz)。
    pub center: Vec3,
    /// 半径。
    pub radius: f32,
    /// 自发光 RGB。
    pub emission: Vec3,
    /// 材质编号：0 漫反射，1 镜面，2 折射。
    pub material: u32,
    /// 反照率 / 染色 RGB。
    pub color: Vec3,
    /// 显式补齐到 48 字节；WGSL 里同名字段也是占位用。
    pub _pad: f32,
}

impl From<&Sphere> for GpuSphere {
    fn from(sphere: &Sphere) -> Self {
        Self {
            center: sphere.center,
            radius: sphere.radius,
            emission: sphere.emission,
            material: sphere.material.code(),
            color: sphere.color,
            _pad: 0.0,
        }
    }
}

/// GPU 版本的有限面积平行四边形。与 WGSL 的 `GpuQuad` 必须**逐字节**一致。
///
/// `P(s, t) = origin + s·edge_u + t·edge_v`，`s, t ∈ [0, 1]`。每个 `vec3` 后面
/// 跟一个标量填满 16 字节对齐空位，五个 `vec3` 各带一个标量（每组 16 字节），
/// 共 80 字节。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuQuad {
    /// 参数平面原点。
    pub origin: Vec3,
    pub _pad0: f32,
    /// 第一条边向量。
    pub edge_u: Vec3,
    /// 材质编号：0 漫反射，1 镜面（解析场景禁止 Quad 使用 2）。
    pub material: u32,
    /// 第二条边向量。
    pub edge_v: Vec3,
    pub _pad1: f32,
    /// 自发光 RGB。
    pub emission: Vec3,
    pub _pad2: f32,
    /// 反照率 / 染色 RGB。
    pub color: Vec3,
    pub _pad3: f32,
}

impl From<&Quad> for GpuQuad {
    fn from(quad: &Quad) -> Self {
        Self {
            origin: quad.origin,
            _pad0: 0.0,
            edge_u: quad.edge_u,
            material: quad.material.code(),
            edge_v: quad.edge_v,
            _pad1: 0.0,
            emission: quad.emission,
            _pad2: 0.0,
            color: quad.color,
            _pad3: 0.0,
        }
    }
}

/// GPU 版本的相机基向量，4 个 `vec4<f32>`，共 64 字节。
///
/// `origin.w` 存放相机射线起点沿归一化后的相机射线方向前移的距离（通常 0.1，
/// extraScenes 为 140），
/// 其余三个 `w` 不参与运算，只为满足 WGSL 的 16 字节对齐要求而存在。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuCamera {
    pub origin: [f32; 4],
    pub forward: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
}

impl GpuCamera {
    /// 从 CPU 计算好的相机基向量打包成 GPU uniform。
    pub fn from_basis(basis: &CameraBasis) -> Self {
        Self {
            origin: [
                basis.origin.x,
                basis.origin.y,
                basis.origin.z,
                basis.ray_start_offset,
            ],
            forward: [basis.forward.x, basis.forward.y, basis.forward.z, 0.0],
            right: [basis.right.x, basis.right.y, basis.right.z, 0.0],
            up: [basis.up.x, basis.up.y, basis.up.z, 0.0],
        }
    }
}

/// 每帧写入的全局参数，与 WGSL 的 `Globals` 对应，共 64 字节。
///
/// 字段顺序**不能**随意改动：布局必须与 `shader.wgsl` 的 `Globals` 完全一致，
/// 否则 GPU 会把宽度读成高度、把曝光读成样本编号。`gpu_struct_layouts_...`
/// 测试用 `offset_of!` 把这些偏移逐项钉死。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuGlobals {
    /// 渲染目标宽度。
    pub width: u32,
    /// 渲染目标高度。
    pub height: u32,
    /// 逻辑球体数量（可能小于缓冲容量）。
    pub sphere_count: u32,
    /// 本次批处理的第一个样本编号（从 0 开始）。
    pub sample_index: u32,
    /// 用户随机种子。
    pub seed: u32,
    /// 本批每像素新增的样本数；`present` 不使用。
    pub samples_to_add: u32,
    /// 色调映射编号（见 [`ToneMap::code`]）。
    pub tone_map: u32,
    /// 曝光，单位 EV。
    pub exposure_ev: f32,
    /// 伽马值。
    pub gamma: f32,
    /// 路径追踪语义编号（[`crate::scene::TracingMode::code`]）。
    pub tracing_mode: u32,
    /// `light_indices` 缓冲里的条目数（发光图元个数：球体 + Quad）。
    pub light_count: u32,
    /// smallpaint 原生场景标志：1 = 原版 smallpaint 的切平面墙 + 0.1 系数 + ÷255；
    /// 0 = 给普通 smallpt 场景用的通用绘画感兼容规则。
    pub smallpaint_native: u32,
    /// 通用绘画感模式的亮度倍率（原生模式不使用）。
    pub smallpaint_compat_scale: f32,
    /// 逻辑 Quad 数量。
    pub quad_count: u32,
    /// 余下的对齐留白（WGSL 的 vec4 对齐），恒写 0。
    pub _pad4: u32,
    pub _pad5: u32,
}

// 编译期确认四个结构体的大小与 WGSL 约定一致。
const _: () = {
    assert!(size_of::<GpuSphere>() == 48);
    assert!(size_of::<GpuQuad>() == 80);
    assert!(size_of::<GpuCamera>() == 64);
    assert!(size_of::<GpuGlobals>() == 64);
};

// ============================================================================
// 渲染器
// ============================================================================

/// GPU 侧的一整条渲染管线：着色器、缓冲、显示纹理与同步调度。
///
/// 使用顺序（也是界面会使用的顺序）：
///
/// ```ignore
/// let mut gpu = GpuRenderer::new(device, queue, 960, 720);
/// gpu.set_seed(2026);
/// gpu.set_scene(&scene, 960, 720); // 上传场景和相机，清空累积
/// gpu.render_samples(4);            // 累加 4 个样本并更新显示纹理
/// let rgba = gpu.read_display_rgba8();
/// ```
pub struct GpuRenderer {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,

    bind_group_layout: wgpu::BindGroupLayout,
    accumulate_pipeline: wgpu::ComputePipeline,
    present_pipeline: wgpu::ComputePipeline,

    globals_buffer: wgpu::Buffer,
    camera_buffer: wgpu::Buffer,
    sphere_buffer: wgpu::Buffer,
    sphere_capacity: usize,
    quad_buffer: wgpu::Buffer,
    quad_capacity: usize,
    /// 发光图元统一图元下标（升序：先球体，再 Quad）的只读存储缓冲；
    /// `accumulate` 的直接光采样只遍历它。
    light_index_buffer: wgpu::Buffer,
    light_index_capacity: usize,
    light_count: u32,
    /// `df_guard` 的零值来源：只读存储槽，始终为 0，但编译期不知道其内容。
    /// 不能改回用普通 uniform 字段（例如 smallpaint 的标志/倍率）当守卫：uniform 字段
    /// 的守卫在部分驱动编译中会失效。
    df_zero_buffer: wgpu::Buffer,
    accumulation_buffer: wgpu::Buffer,
    display_texture: wgpu::Texture,
    display_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,

    width: u32,
    height: u32,
    sphere_count: u32,
    quad_count: u32,
    seed: u32,
    tone_map: ToneMap,
    exposure_ev: f32,
    gamma: f32,
    tracing_mode: u32,
    smallpaint_native: u32,
    smallpaint_compat_scale: f32,
    /// 已经成功累积、写入累积缓冲的样本数。也是下一批的起始 `sample_index`。
    sample_count: u32,
}

impl GpuRenderer {
    /// 创建渲染器以及一组给定尺寸的资源。
    ///
    /// 这里只编译管线、分配缓冲；真正渲染前请调用 [`Self::set_scene`] 上传场景。
    /// 设备与队列通常来自 eframe 的 `wgpu_render_state`，或由测试自己创建。
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
    ) -> Self {
        assert_valid_dimensions(width, height);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smallpt-gpu-rs shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smallpt bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smallpt pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let accumulate_pipeline =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("smallpt accumulate pipeline"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("accumulate"),
                compilation_options: Default::default(),
                cache: None,
            });
        let present_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("smallpt present pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("present"),
            compilation_options: Default::default(),
            cache: None,
        });

        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt globals"),
            size: size_of::<GpuGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt camera"),
            size: size_of::<GpuCamera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sphere_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt spheres"),
            size: size_of::<GpuSphere>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let quad_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt quads"),
            size: size_of::<GpuQuad>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // 存储缓冲不能是 0 字节：没有灯的场景也占 1 个 u32。
        let light_index_buffer = create_light_index_buffer(&device, 1);
        let df_zero_buffer = create_df_zero_buffer(&device);
        let accumulation_buffer = create_accumulation_buffer(&device, width, height, 0);
        let (display_texture, display_view) = create_display_texture(&device, width, height);

        let bind_group = create_bind_group(
            &device,
            &bind_group_layout,
            &globals_buffer,
            &camera_buffer,
            &sphere_buffer,
            &quad_buffer,
            &light_index_buffer,
            &accumulation_buffer,
            &display_view,
            &df_zero_buffer,
        );

        let renderer = Self {
            device,
            queue,
            bind_group_layout,
            accumulate_pipeline,
            present_pipeline,
            globals_buffer,
            camera_buffer,
            sphere_buffer,
            sphere_capacity: 1,
            quad_buffer,
            quad_capacity: 1,
            light_index_buffer,
            light_index_capacity: 1,
            light_count: 0,
            df_zero_buffer,
            accumulation_buffer,
            display_texture,
            display_view,
            bind_group,
            width,
            height,
            sphere_count: 0,
            quad_count: 0,
            seed: DEFAULT_SEED,
            tone_map: ToneMap::Clamp,
            exposure_ev: DEFAULT_EXPOSURE_EV,
            gamma: DEFAULT_GAMMA,
            tracing_mode: 0,
            smallpaint_native: 0,
            smallpaint_compat_scale: 1.0,
            sample_count: 0,
        };

        // 先写一份全零的相机与全局参数，保证缓冲不是未初始化状态。
        renderer.write_globals(0, 0);
        renderer.queue.write_buffer(
            &renderer.camera_buffer,
            0,
            bytemuck::bytes_of(&GpuCamera::default()),
        );
        renderer
            .queue
            .write_buffer(&renderer.df_zero_buffer, 0, bytemuck::bytes_of(&0u32));
        renderer
    }

    /// 渲染目标尺寸 `(width, height)`。
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 已经累积成功的样本数。
    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    /// 显示纹理的视图，交给 egui 的 `register_native_texture` 即可直接显示。
    pub fn display_view(&self) -> &wgpu::TextureView {
        &self.display_view
    }

    /// 当前随机种子。
    pub fn seed(&self) -> u32 {
        self.seed
    }

    /// 设置全局随机种子。**不会**自动清空累积；界面在重置采样时会再调用
    /// [`Self::set_scene`] 或 [`Self::clear_accumulation`]。
    pub fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }

    /// 一次性更新场景、相机与分辨率；三者任一变化都会清空累积缓冲并重置样本计数。
    ///
    /// 这是界面「场景/相机/球体/Quad 被修改、分辨率被调整」之后的统一入口：
    /// 它自动判断是否需要重建尺寸相关资源，然后重新上传相机、球体与 Quad
    /// （并同步发光图元索引、追踪语义与 smallpaint 亮度字段）。
    pub fn set_scene(&mut self, scene: &Scene, width: u32, height: u32) {
        assert_valid_dimensions(width, height);
        if (width, height) != (self.width, self.height) {
            self.resize(width, height);
        }
        self.upload_scene(scene);
    }

    /// 在尺寸不变的前提下重新上传相机、球体与 Quad，同步发光图元索引、追踪语义
    /// 与 smallpaint 亮度字段，并清空累积。
    ///
    /// 相机的 `right/up` 基向量依赖分辨率，所以修改相机后应通过
    /// [`Self::set_scene`]（或先 `upload_scene`）让 GPU 拿到新基向量。
    pub fn upload_scene(&mut self, scene: &Scene) {
        let gpu_spheres: Vec<GpuSphere> = scene.spheres.iter().map(GpuSphere::from).collect();
        let gpu_quads: Vec<GpuQuad> = scene.quads.iter().map(GpuQuad::from).collect();
        let next_tracing_mode = scene.tracing_mode.code();
        self.smallpaint_native = u32::from(scene.smallpaint_native);
        self.smallpaint_compat_scale = if scene.smallpaint_compat_scale.is_finite() {
            scene.smallpaint_compat_scale.max(1.0e-8)
        } else {
            1.0
        };

        // 经典 smallpt 每像素有 4 个子像素累积槽（2×2），非经典模式（显式与
        // smallpaint）只有 1 个。
        // 切换语义时必须同步重建累积缓冲，因为 present 会按 tracing_mode 读取不同布局。
        if next_tracing_mode != self.tracing_mode {
            self.tracing_mode = next_tracing_mode;
            self.accumulation_buffer = create_accumulation_buffer(
                &self.device,
                self.width,
                self.height,
                self.tracing_mode,
            );
            self.rebuild_bind_group();
        }

        // 容量不够时才重新分配球体缓冲。小球场景（比如 9 个球）上传新相机时
        // 只需写几十字节，不需要反复分配显存。
        if gpu_spheres.len() > self.sphere_capacity {
            self.sphere_capacity = gpu_spheres.len();
            let size = (self.sphere_capacity as u64) * size_of::<GpuSphere>() as u64;
            self.sphere_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smallpt spheres"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebuild_bind_group();
        }

        if !gpu_spheres.is_empty() {
            self.queue
                .write_buffer(&self.sphere_buffer, 0, bytemuck::cast_slice(&gpu_spheres));
        }
        if gpu_quads.len() > self.quad_capacity {
            self.quad_capacity = gpu_quads.len();
            let size = (self.quad_capacity as u64) * size_of::<GpuQuad>() as u64;
            self.quad_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smallpt quads"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebuild_bind_group();
        }
        if !gpu_quads.is_empty() {
            self.queue
                .write_buffer(&self.quad_buffer, 0, bytemuck::cast_slice(&gpu_quads));
        }
        self.upload_light_indices(&scene.emissive_indices());

        let basis = scene.camera.basis(self.width, self.height);
        let gpu_camera = GpuCamera::from_basis(&basis);
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&gpu_camera));
        self.sphere_count = gpu_spheres.len() as u32;
        self.quad_count = gpu_quads.len() as u32;

        self.clear_accumulation();
    }

    /// 清空累积缓冲与样本计数，并让显示纹理恢复成黑色。
    ///
    /// 场景内容、相机、随机种子与累积计数是分开的状态：只换种子时界面会调用本方法；
    /// 改场景时 [`Self::set_scene`] 内部也会调用它。
    pub fn clear_accumulation(&mut self) {
        self.write_globals(0, 0);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt clear accumulation"),
            });
        encoder.clear_buffer(&self.accumulation_buffer, 0, None);
        self.encode_present(&mut encoder);
        self.queue.submit(Some(encoder.finish()));
        self.wait_for_gpu();
        self.sample_count = 0;
    }

    /// 在 GPU 上累积 `samples` 个新样本（每像素各 `samples` 个），然后刷新显示纹理。
    ///
    /// 这是渐进渲染的基本推进单位：界面每帧决定要推进几个样本（见界面的自动批处理），
    /// 本方法会同步等待 GPU 完成，方便随后调用 [`Self::read_display_rgba8`] 保存图像。
    pub fn render_samples(&mut self, samples: u32) {
        if samples == 0 {
            return;
        }
        // 防止 u32 回绕：样本计数是「下一批的起始编号」，到顶就停止推进。
        let samples = samples.min(u32::MAX - self.sample_count);
        if samples == 0 {
            return;
        }

        let base_sample = self.sample_count;
        self.write_globals(base_sample, samples);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt sample batch"),
            });
        self.encode_compute(
            &mut encoder,
            &self.accumulate_pipeline,
            "smallpt accumulate",
        );
        self.encode_present(&mut encoder);
        self.queue.submit(Some(encoder.finish()));
        self.wait_for_gpu();

        self.sample_count = base_sample + samples;
    }

    /// 修改色调映射 / 曝光 / 伽马，并立即重画显示纹理；**不**清空已累积的样本。
    ///
    /// 参数会被收拢到安全范围：曝光 EV 限制在 `[-16, 16]`，非有限 EV 回落为 0；
    /// 伽马至少 0.05，非有限伽马回落为默认 [`DEFAULT_GAMMA`]。这样可以避免
    /// 着色器里出现除以 0 或溢出。如果只是改了这些显示参数，无需重新采样。
    pub fn set_tone_mapping(&mut self, tone_map: ToneMap, exposure_ev: f32, gamma: f32) {
        self.tone_map = tone_map;
        self.exposure_ev = if exposure_ev.is_finite() {
            exposure_ev.clamp(-16.0, 16.0)
        } else {
            0.0
        };
        self.gamma = if gamma.is_finite() {
            gamma.max(0.05)
        } else {
            DEFAULT_GAMMA
        };

        // sample_index / samples_to_add 对 present 没有意义，写 0 即可。
        self.write_globals(0, 0);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt tone mapping refresh"),
            });
        self.encode_present(&mut encoder);
        self.queue.submit(Some(encoder.finish()));
        self.wait_for_gpu();
    }

    /// 读回累积缓冲：每个像素一个 `[x, y, z, w]`（xyz 是辐射亮度总和，w 是样本数）。
    ///
    /// 经典 smallpt 的 4 个子像素槽会在这里合并成逐像素总和（w 仍等于 `sample_count()`），
    /// 与 CPU 的 [`crate::render::cpu::render_reference`] 对拍时用 `xyz / w` 求口径
    /// 一致的原始平均。返回的是未做子像素 clamp 的总和与计数，不是平均本身；
    /// 界面显示与 16 位 PNG/HDR 导出请用 [`Self::read_display_linear`]。主要给测试
    /// 与教学观察用；正常显示不需要它。
    pub fn read_accumulation(&self) -> Vec<[f32; 4]> {
        let slots = self.read_accumulation_slots();
        let slots_per_pixel = self.accumulation_slots() as usize;
        if slots_per_pixel == 1 {
            return slots;
        }
        let mut pixels = Vec::with_capacity(slots.len() / slots_per_pixel);
        for chunk in slots.chunks_exact(slots_per_pixel) {
            let mut pixel = [0.0_f32; 4];
            for slot in chunk {
                for (channel, value) in pixel.iter_mut().zip(slot) {
                    *channel += *value;
                }
            }
            pixels.push(pixel);
        }
        pixels
    }

    /// 读回与显示纹理同一口径的逐像素线性颜色（未做 EV、色调映射和伽马）。
    ///
    /// 非经典模式（显式与 smallpaint）就是原始平均；经典 smallpt 模式则按原版语义，
    /// 把每个 2×2 子像素先
    /// clamp 到 `[0, 1]` 再按路径数加权平均。16 位 PNG / HDR 导出与这条曲线一致；
    /// 原始未截断的总和请用 [`Self::read_accumulation`]。
    pub fn read_display_linear(&self) -> Vec<Vec3> {
        let slots = self.read_accumulation_slots();
        let slots_per_pixel = self.accumulation_slots() as usize;
        let mut pixels = Vec::with_capacity(slots.len() / slots_per_pixel);
        if slots_per_pixel == 1 {
            for slot in slots {
                pixels.push(Vec3::new(slot[0], slot[1], slot[2]) / slot[3].max(1.0));
            }
            return pixels;
        }

        for chunk in slots.chunks_exact(slots_per_pixel) {
            let mut weighted = Vec3::ZERO;
            let mut weight = 0.0_f32;
            for slot in chunk {
                if slot[3] > 0.0 {
                    let mean = Vec3::new(slot[0], slot[1], slot[2]) / slot[3];
                    weighted += mean.clamp(0.0, 1.0) * slot[3];
                    weight += slot[3];
                }
            }
            pixels.push(weighted / weight.max(1.0));
        }
        pixels
    }

    /// 累积缓冲的原始槽数据（不合并子像素）。经典模式每像素 4 个槽，非经典模式
    /// （显式与 smallpaint）1 个。
    fn read_accumulation_slots(&self) -> Vec<[f32; 4]> {
        let byte_count =
            (self.width as u64) * (self.height as u64) * u64::from(self.accumulation_slots()) * 16;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt accumulation readback"),
            size: byte_count,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt accumulation copy"),
            });
        encoder.copy_buffer_to_buffer(&self.accumulation_buffer, 0, &staging, 0, byte_count);
        self.queue.submit(Some(encoder.finish()));
        let bytes = self.read_staging(&staging, byte_count as usize);
        bytemuck::cast_slice(&bytes).to_vec()
    }

    /// 当前累积缓冲每像素的槽数：非经典模式（显式与 smallpaint）1，经典 smallpt 4
    /// （2×2 子像素）。
    fn accumulation_slots(&self) -> u32 {
        accumulation_slots_for(self.tracing_mode)
    }

    /// 读回显示纹理为紧致的 RGBA8 行优先字节（左上角原点、alpha=255）。
    ///
    /// 返回值可以直接交给 `image` 库写 PNG。GPU 拷贝要求每行 256 字节对齐，
    /// 所以这里会先把带填充的行读回来，再去掉行尾的填充字节。
    pub fn read_display_rgba8(&self) -> Vec<u8> {
        let unpadded_row = self.width * 4;
        let padded_row = unpadded_row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let staging_size = (padded_row as u64) * (self.height as u64);

        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smallpt display readback"),
            size: staging_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt display copy"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.display_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        let padded = self.read_staging(&staging, staging_size as usize);

        let mut pixels = Vec::with_capacity((unpadded_row as usize) * (self.height as usize));
        for row in 0..self.height as usize {
            let start = row * padded_row as usize;
            pixels.extend_from_slice(&padded[start..start + unpadded_row as usize]);
        }
        pixels
    }

    // ------------------------------------------------------------------------
    // 内部辅助
    // ------------------------------------------------------------------------

    /// 重建与尺寸相关的资源（累积缓冲 + 显示纹理），然后更新全局参数。
    ///
    /// 调用方完成 resize 后还应调用 [`Self::upload_scene`] 重新计算相机基向量；
    /// 公开入口 [`Self::set_scene`] 会自动完成这两步。
    fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.accumulation_buffer =
            create_accumulation_buffer(&self.device, width, height, self.tracing_mode);
        let (texture, view) = create_display_texture(&self.device, width, height);
        self.display_texture = texture;
        self.display_view = view;
        self.rebuild_bind_group();
        self.sample_count = 0;
        self.write_globals(0, 0);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smallpt resize present"),
            });
        self.encode_present(&mut encoder);
        self.queue.submit(Some(encoder.finish()));
        self.wait_for_gpu();
    }

    fn rebuild_bind_group(&mut self) {
        self.bind_group = create_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.globals_buffer,
            &self.camera_buffer,
            &self.sphere_buffer,
            &self.quad_buffer,
            &self.light_index_buffer,
            &self.accumulation_buffer,
            &self.display_view,
            &self.df_zero_buffer,
        );
    }

    /// 上传发光图元统一图元下标（升序：先球体，再 Quad；来自
    /// [`Scene::emissive_indices`]）。容量不够时才重新分配缓冲并重建绑定组。
    fn upload_light_indices(&mut self, indices: &[u32]) {
        if indices.len() > self.light_index_capacity {
            self.light_index_capacity = indices.len();
            self.light_index_buffer =
                create_light_index_buffer(&self.device, self.light_index_capacity);
            self.rebuild_bind_group();
        }
        if !indices.is_empty() {
            self.queue
                .write_buffer(&self.light_index_buffer, 0, bytemuck::cast_slice(indices));
        }
        self.light_count = indices.len() as u32;
    }

    fn write_globals(&self, sample_index: u32, samples_to_add: u32) {
        let globals = GpuGlobals {
            width: self.width,
            height: self.height,
            sphere_count: self.sphere_count,
            sample_index,
            seed: self.seed,
            samples_to_add,
            tone_map: self.tone_map.code(),
            exposure_ev: self.exposure_ev,
            gamma: self.gamma,
            tracing_mode: self.tracing_mode,
            light_count: self.light_count,
            smallpaint_native: self.smallpaint_native,
            smallpaint_compat_scale: self.smallpaint_compat_scale,
            quad_count: self.quad_count,
            _pad4: 0,
            _pad5: 0,
        };
        self.queue
            .write_buffer(&self.globals_buffer, 0, bytemuck::bytes_of(&globals));
    }

    fn encode_compute(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        label: &str,
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.dispatch_workgroups(
            self.width.div_ceil(WORKGROUP_SIZE),
            self.height.div_ceil(WORKGROUP_SIZE),
            1,
        );
    }

    fn encode_present(&self, encoder: &mut wgpu::CommandEncoder) {
        self.encode_compute(encoder, &self.present_pipeline, "smallpt present");
    }

    fn wait_for_gpu(&self) {
        if let Err(error) = self.device.poll(wgpu::PollType::wait_indefinitely()) {
            panic!("等待 GPU 完成工作时出错：{error}");
        }
    }

    /// 等待 `map_async` 完成并读出 staging 缓冲的全部字节，随后解除映射。
    fn read_staging(&self, staging: &wgpu::Buffer, byte_count: usize) -> Vec<u8> {
        let slice = staging.slice(0..byte_count as u64);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            // 发送失败只说明接收端已经不再等待，没什么可补救的。
            let _ = sender.send(result);
        });
        self.wait_for_gpu();
        receiver
            .recv()
            .expect("读回缓冲的映射回调没有执行")
            .expect("GPU 缓冲映射失败");
        let view = slice.get_mapped_range().expect("读取已映射的缓冲失败");
        let bytes = view.to_vec();
        drop(view);
        staging.unmap();
        bytes
    }
}

fn assert_valid_dimensions(width: u32, height: u32) {
    assert!(
        (1..=MAX_DIMENSION).contains(&width) && (1..=MAX_DIMENSION).contains(&height),
        "渲染分辨率必须在 1..={MAX_DIMENSION} 之间，收到 {width}×{height}"
    );
}

/// 当前追踪语义下每像素需要的累积槽数。
fn accumulation_slots_for(tracing_mode: u32) -> u32 {
    if tracing_mode == crate::scene::TracingMode::ClassicSmallpt.code() {
        CLASSIC_SUBPIXEL_COUNT as u32
    } else {
        1
    }
}

fn create_accumulation_buffer(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    tracing_mode: u32,
) -> wgpu::Buffer {
    let slots = u64::from(accumulation_slots_for(tracing_mode));
    let size = (width as u64) * (height as u64) * slots * 16;
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smallpt accumulation"),
        size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_display_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smallpt display texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_light_index_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smallpt light indices"),
        size: (capacity.max(1) as u64) * size_of::<u32>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// 给 WGSL `df_guard` 提供「运行时恒为 0、编译期未知」的存储值。
/// 它不随场景、尺寸或重采样变化，创建后写一次 0 即可。
fn create_df_zero_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smallpt df guard zero"),
        size: size_of::<u32>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    camera: &wgpu::Buffer,
    spheres: &wgpu::Buffer,
    quads: &wgpu::Buffer,
    light_indices: &wgpu::Buffer,
    accumulation: &wgpu::Buffer,
    display_view: &wgpu::TextureView,
    df_zero: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("smallpt bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: camera.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: spheres.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: accumulation.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(display_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: light_indices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: df_zero.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: quads.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::cpu::{
        intersect_scene_precise, render_reference, render_reference_display, sample_pixel_radiance,
    };
    use crate::render::tonemap::encode_rgb8;
    use crate::scene::library::default_scene;
    use std::time::Instant;

    struct TestGpu {
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        info: wgpu::AdapterInfo,
    }

    /// 测试里自己创建一个无窗口的 wgpu 设备。没有可用适配器时返回 None，测试会跳过。
    fn create_test_gpu() -> Option<TestGpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .ok()?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("smallpt-gpu-rs test device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: Default::default(),
            memory_hints: Default::default(),
            trace: wgpu::Trace::Off,
        }))
        .ok()?;
        Some(TestGpu {
            device: Arc::new(device),
            queue: Arc::new(queue),
            info,
        })
    }

    #[test]
    fn gpu_struct_layouts_match_the_wgsl_contract() {
        use std::mem::offset_of;

        assert_eq!(size_of::<GpuSphere>(), 48);
        assert_eq!(offset_of!(GpuSphere, center), 0);
        assert_eq!(offset_of!(GpuSphere, radius), 12);
        assert_eq!(offset_of!(GpuSphere, emission), 16);
        assert_eq!(offset_of!(GpuSphere, material), 28);
        assert_eq!(offset_of!(GpuSphere, color), 32);
        assert_eq!(offset_of!(GpuSphere, _pad), 44);

        assert_eq!(size_of::<GpuQuad>(), 80);
        assert_eq!(offset_of!(GpuQuad, origin), 0);
        assert_eq!(offset_of!(GpuQuad, _pad0), 12);
        assert_eq!(offset_of!(GpuQuad, edge_u), 16);
        assert_eq!(offset_of!(GpuQuad, material), 28);
        assert_eq!(offset_of!(GpuQuad, edge_v), 32);
        assert_eq!(offset_of!(GpuQuad, _pad1), 44);
        assert_eq!(offset_of!(GpuQuad, emission), 48);
        assert_eq!(offset_of!(GpuQuad, _pad2), 60);
        assert_eq!(offset_of!(GpuQuad, color), 64);
        assert_eq!(offset_of!(GpuQuad, _pad3), 76);

        assert_eq!(size_of::<GpuCamera>(), 64);
        assert_eq!(offset_of!(GpuCamera, origin), 0);
        assert_eq!(offset_of!(GpuCamera, forward), 16);
        assert_eq!(offset_of!(GpuCamera, right), 32);
        assert_eq!(offset_of!(GpuCamera, up), 48);

        assert_eq!(size_of::<GpuGlobals>(), 64);
        assert_eq!(offset_of!(GpuGlobals, width), 0);
        assert_eq!(offset_of!(GpuGlobals, height), 4);
        assert_eq!(offset_of!(GpuGlobals, sphere_count), 8);
        assert_eq!(offset_of!(GpuGlobals, sample_index), 12);
        assert_eq!(offset_of!(GpuGlobals, seed), 16);
        assert_eq!(offset_of!(GpuGlobals, samples_to_add), 20);
        assert_eq!(offset_of!(GpuGlobals, tone_map), 24);
        assert_eq!(offset_of!(GpuGlobals, exposure_ev), 28);
        assert_eq!(offset_of!(GpuGlobals, gamma), 32);
        assert_eq!(offset_of!(GpuGlobals, tracing_mode), 36);
        assert_eq!(offset_of!(GpuGlobals, light_count), 40);
        assert_eq!(offset_of!(GpuGlobals, smallpaint_native), 44);
        assert_eq!(offset_of!(GpuGlobals, smallpaint_compat_scale), 48);
        assert_eq!(offset_of!(GpuGlobals, quad_count), 52);
        assert_eq!(offset_of!(GpuGlobals, _pad4), 56);
        assert_eq!(offset_of!(GpuGlobals, _pad5), 60);
    }

    #[test]
    fn gpu_sphere_conversion_preserves_every_scene_field() {
        let scene = default_scene().load();
        for (source, gpu) in scene
            .spheres
            .iter()
            .zip(scene.spheres.iter().map(GpuSphere::from))
        {
            assert_eq!(gpu.center, source.center);
            assert_eq!(gpu.radius, source.radius);
            assert_eq!(gpu.emission, source.emission);
            assert_eq!(gpu.material, source.material.code());
            assert_eq!(gpu.color, source.color);
            assert_eq!(gpu._pad, 0.0);
        }
    }

    #[test]
    fn gpu_quad_conversion_preserves_every_scene_field() {
        let scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("Quad 示例场景应存在")
            .load();
        assert_eq!(scene.quads.len(), 9);
        for (source, gpu) in scene
            .quads
            .iter()
            .zip(scene.quads.iter().map(GpuQuad::from))
        {
            assert_eq!(gpu.origin, source.origin);
            assert_eq!(gpu.edge_u, source.edge_u);
            assert_eq!(gpu.edge_v, source.edge_v);
            assert_eq!(gpu.emission, source.emission);
            assert_eq!(gpu.material, source.material.code());
            assert_eq!(gpu.color, source.color);
            assert_eq!(
                (gpu._pad0, gpu._pad1, gpu._pad2, gpu._pad3),
                (0.0, 0.0, 0.0, 0.0)
            );
        }
    }

    #[test]
    fn gpu_and_cpu_agree_for_cornell_statistically() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        eprintln!(
            "[gpu] 适配器：{} / {:?} / {:?}",
            test_gpu.info.name, test_gpu.info.backend, test_gpu.info.device_type
        );

        let scene = default_scene().load();
        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;

        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        let start = Instant::now();
        renderer.render_samples(samples);
        let gpu_elapsed = start.elapsed();
        eprintln!(
            "[gpu] {width}×{height} × {samples} spp 用时 {:.2?}",
            gpu_elapsed
        );
        assert_eq!(renderer.sample_count(), samples);

        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_and_cpu_agree_for_classic_smallpt_statistically() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        // overlap 同时含经典模式的三个关键元素：镜面、玻璃与不门控的发光。
        // 它没有 wada2 那种对浮点极敏感的万花筒路径，所以适合做逐像素统计对拍。
        let scene = crate::scene::library::find_builtin("overlap")
            .expect("extraScenes 的 overlap 应存在")
            .load();
        assert_eq!(
            scene.tracing_mode,
            crate::scene::TracingMode::ClassicSmallpt,
            "这个测试必须覆盖经典语义的 shader 分支"
        );

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;

        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu classic parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_and_cpu_agree_for_quad_cornell_statistically() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU Quad 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("Quad 示例场景应存在")
            .load();
        assert_eq!(scene.quads.len(), 9, "测试必须覆盖 Quad 求交与矩形面光源");
        assert_eq!(
            scene.emissive_indices(),
            vec![10],
            "唯一光源是统一下标 2 + 8 = 10 的发光 Quad"
        );

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;

        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu quad cornell parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_and_cpu_agree_for_classic_quad_cornell_statistically() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU Quad 经典模式对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let mut scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("Quad 示例场景应存在")
            .load();
        scene.tracing_mode = crate::scene::TracingMode::ClassicSmallpt;
        scene.smallpaint_native = false;

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu classic quad cornell parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_classic_depth_cap_stops_glass_tir_trap() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 经典深度上限测试：没有可用的 wgpu 适配器");
            return;
        };
        // 相机位于玻璃球内部，经典语义下所有光线都在球内全内反射；没有深度上限的
        // 旧实现会让 GPU 无限循环到设备丢失。固定上限 CPU/GPU 必须都返回有限 0。
        let mut scene = Scene::new(
            crate::camera::Camera::new(Vec3::new(0.0, 0.0, 9.9), Vec3::new(6.0, 0.0, 9.9)),
            vec![Sphere::new(
                Vec3::ZERO,
                10.0,
                Vec3::ONE,
                crate::scene::Material::Refractive,
            )],
        );
        scene.tracing_mode = crate::scene::TracingMode::ClassicSmallpt;

        let (width, height, samples, seed) = (16u32, 16u32, 1u32, 7u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        for (index, (g, c)) in gpu.iter().zip(cpu.iter()).enumerate() {
            assert_eq!(g[3], samples as f32, "像素 {index} 的样本计数不对");
            assert!(
                g[0].is_finite() && g[1].is_finite() && g[2].is_finite(),
                "像素 {index} 出现非有限值"
            );
            assert!(
                g[0].abs() < 1.0e-6 && g[1].abs() < 1.0e-6 && g[2].abs() < 1.0e-6,
                "像素 {index} 应被深度上限截断为 0，实际 {g:?}"
            );
            assert!(
                c.is_finite() && c.length() < 1.0e-6,
                "像素 {index} 的 CPU 结果不对：{c:?}"
            );
        }
    }

    #[test]
    fn gpu_and_cpu_agree_for_smallpaint_compat_on_quads() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU Quad 绘画感对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let mut scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("Quad 示例场景应存在")
            .load();
        scene.tracing_mode = crate::scene::TracingMode::SmallpaintPainterly;
        scene.smallpaint_native = false;
        scene.smallpaint_compat_scale = 0.1;

        let (width, height) = (64u32, 48u32);
        let samples = 2u32;
        let seed = 2026u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        // smallpaint 绘画感本身把非单位方向与假命中当作风格的一部分，f32 舍入差异
        // 会被指数放大成个别重尾像素（与 cornell 兼容模式对拍一样）。这里使用
        // 与 gpu_and_cpu_agree_for_smallpaint_compat_on_cornell 相同的宽松统计阈值。
        let inv = 1.0 / samples as f32;
        let mut absolute_sum = 0.0_f64;
        let mut reference_sum = 0.0_f64;
        let mut gpu_luma = Vec::with_capacity(gpu.len());
        let mut cpu_luma = Vec::with_capacity(cpu.len());
        for (index, (g, c)) in gpu.iter().zip(cpu.iter()).enumerate() {
            assert_eq!(g[3], samples as f32, "像素 {index} 的样本计数不对");
            let g = Vec3::new(g[0] * inv, g[1] * inv, g[2] * inv);
            assert!(
                g.is_finite() && c.is_finite() && g.x >= 0.0 && g.y >= 0.0 && g.z >= 0.0,
                "像素 {index} 的兼容模式颜色非法：GPU {g:?} / CPU {c:?}"
            );
            absolute_sum += (g - *c).length() as f64;
            reference_sum += c.length().max(1.0e-4) as f64;
            gpu_luma.push(g.x + g.y + g.z);
            cpu_luma.push(c.x + c.y + c.z);
        }
        let mean_gpu = gpu_luma.iter().sum::<f32>() / gpu_luma.len() as f32;
        let mean_cpu = cpu_luma.iter().sum::<f32>() / cpu_luma.len() as f32;
        let mut covariance = 0.0_f64;
        let mut var_gpu = 0.0_f64;
        let mut var_cpu = 0.0_f64;
        for (&g, &c) in gpu_luma.iter().zip(cpu_luma.iter()) {
            let dg = f64::from(g - mean_gpu);
            let dc = f64::from(c - mean_cpu);
            covariance += dg * dc;
            var_gpu += dg * dg;
            var_cpu += dc * dc;
        }
        let correlation = covariance / (var_gpu * var_cpu).sqrt();
        let relative_l1 = absolute_sum / reference_sum.max(f64::MIN_POSITIVE);
        eprintln!(
            "[gpu smallpaint quad parity] relative_l1={relative_l1:.6e}, corr={correlation:.6}, mean_gpu={mean_gpu:.5}, mean_cpu={mean_cpu:.5}"
        );
        assert!(
            relative_l1 < 0.05,
            "smallpaint Quad 兼容模式 GPU/CPU 平均相对误差过大：{relative_l1}"
        );
        assert!(
            correlation > 0.95,
            "smallpaint Quad 兼容模式 GPU/CPU 图像相关性过低：{correlation}"
        );
    }

    #[test]
    fn gpu_and_cpu_agree_when_sphere_and_quad_lights_are_mixed() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 混合光源对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let mut scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("Quad 示例场景应存在")
            .load();
        // 在房间里再放一颗发光球，让直接光采样同时遍历球灯与矩形灯：
        // 球灯统一下标 2，Quad 灯偏移 3 个球后是 3 + 8 = 11。
        scene.spheres.push(Sphere {
            center: Vec3::new(-40.0, 85.0, 20.0),
            radius: 3.0,
            emission: Vec3::splat(8.0),
            color: Vec3::ZERO,
            material: crate::scene::Material::Diffuse,
        });
        assert_eq!(scene.emissive_indices(), vec![2, 11]);

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu mixed sphere/quad light parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_and_cpu_agree_for_smallpaint_painterly_statistically() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = crate::scene::library::find_builtin("smallpaint")
            .expect("smallpaint 应存在")
            .load();
        assert_eq!(
            scene.tracing_mode,
            crate::scene::TracingMode::SmallpaintPainterly,
            "这个测试必须覆盖 smallpaint 绘画感分支"
        );

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;

        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);

        // smallpaint 的假命中会让个别 `cost` 变负，因此不能直接套用只接受非负色的
        // assert_parity；CPU/GPU 对拍按同一口径检查有限性、误差与亮度相关性。
        let mut finite = true;
        let mut absolute_sum = 0.0_f64;
        let mut reference_sum = 0.0_f64;
        let mut gpu_luma = Vec::with_capacity(gpu.len());
        let mut cpu_luma = Vec::with_capacity(cpu.len());
        let inv_samples = 1.0 / samples as f32;
        for (index, (g, c)) in gpu.iter().zip(cpu.iter()).enumerate() {
            assert_eq!(g[3], samples as f32, "像素 {index} 的样本计数不对");
            let g = Vec3::new(g[0] * inv_samples, g[1] * inv_samples, g[2] * inv_samples);
            finite &= g.is_finite() && c.is_finite();
            absolute_sum += (g - *c).length() as f64;
            reference_sum += c.length().max(1.0e-4) as f64;
            gpu_luma.push(g.x + g.y + g.z);
            cpu_luma.push(c.x + c.y + c.z);
        }
        assert!(finite, "smallpaint 对拍出现了非有限值");
        let mean_gpu = gpu_luma.iter().sum::<f32>() / gpu_luma.len() as f32;
        let mean_cpu = cpu_luma.iter().sum::<f32>() / cpu_luma.len() as f32;
        let mut covariance = 0.0_f64;
        let mut var_gpu = 0.0_f64;
        let mut var_cpu = 0.0_f64;
        for (&g, &c) in gpu_luma.iter().zip(cpu_luma.iter()) {
            let dg = f64::from(g - mean_gpu);
            let dc = f64::from(c - mean_cpu);
            covariance += dg * dc;
            var_gpu += dg * dg;
            var_cpu += dc * dc;
        }
        let correlation = covariance / (var_gpu * var_cpu).sqrt();
        let relative_l1 = absolute_sum / reference_sum.max(f64::MIN_POSITIVE);
        eprintln!(
            "[gpu smallpaint parity] relative_l1={relative_l1:.6e}, corr={correlation:.6}, mean_gpu={mean_gpu:.5}, mean_cpu={mean_cpu:.5}"
        );
        assert!(
            relative_l1 < 0.02,
            "smallpaint GPU/CPU 相对误差过大：{relative_l1}"
        );
        assert!(
            correlation > 0.99,
            "smallpaint GPU/CPU 相关性过低：{correlation}"
        );
    }

    #[test]
    fn gpu_and_cpu_agree_for_smallpaint_compat_on_cornell() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU smallpaint 兼容对拍：没有可用的 wgpu 适配器");
            return;
        };
        let mut scene = default_scene().load();
        scene.tracing_mode = crate::scene::TracingMode::SmallpaintPainterly;
        assert!(!scene.smallpaint_native, "cornell 是普通 smallpt 场景");
        // 这里固定使用 0.06 的兼容亮度倍率，不依赖界面自动曝光预采样；只验证
        // CPU/GPU 在该倍率下的一致性。
        scene.smallpaint_compat_scale = 0.06;

        let (width, height, samples, seed) = (64_u32, 48_u32, 4_u32, 2026_u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        // 兼容模式的非单位方向 + 假命中会把 f32 舍入差异指数放大，个别像素的路径
        // 选择会 CPU/GPU 分叉（与普通 smallpt 不同）。这里使用更宽的统计阈值：
        // 平均亮度与整体画面必须一致，但允许少量重尾像素离群。
        let inv = 1.0 / samples as f32;
        let mut absolute_sum = 0.0_f64;
        let mut reference_sum = 0.0_f64;
        let mut gpu_luma = Vec::with_capacity(gpu.len());
        let mut cpu_luma = Vec::with_capacity(cpu.len());
        for (index, (g, c)) in gpu.iter().zip(cpu.iter()).enumerate() {
            assert_eq!(g[3], samples as f32, "像素 {index} 的样本计数不对");
            let g = Vec3::new(g[0] * inv, g[1] * inv, g[2] * inv);
            assert!(g.is_finite() && c.is_finite(), "像素 {index} 出现非有限值");
            assert!(
                g.x >= 0.0 && g.y >= 0.0 && g.z >= 0.0,
                "像素 {index} 的兼容模式颜色为负：{g:?}"
            );
            absolute_sum += (g - *c).length() as f64;
            reference_sum += c.length().max(1.0e-4) as f64;
            gpu_luma.push(g.x + g.y + g.z);
            cpu_luma.push(c.x + c.y + c.z);
        }
        let mean_gpu = gpu_luma.iter().sum::<f32>() / gpu_luma.len() as f32;
        let mean_cpu = cpu_luma.iter().sum::<f32>() / cpu_luma.len() as f32;
        let mut covariance = 0.0_f64;
        let mut var_gpu = 0.0_f64;
        let mut var_cpu = 0.0_f64;
        for (&g, &c) in gpu_luma.iter().zip(cpu_luma.iter()) {
            let dg = f64::from(g - mean_gpu);
            let dc = f64::from(c - mean_cpu);
            covariance += dg * dc;
            var_gpu += dg * dg;
            var_cpu += dc * dc;
        }
        let correlation = covariance / (var_gpu * var_cpu).sqrt();
        let relative_l1 = absolute_sum / reference_sum.max(f64::MIN_POSITIVE);
        eprintln!(
            "[gpu smallpaint compat parity] relative_l1={relative_l1:.6e}, corr={correlation:.6}, mean_gpu={mean_gpu:.5}, mean_cpu={mean_cpu:.5}"
        );
        assert!(
            relative_l1 < 0.05,
            "smallpaint 兼容模式 GPU/CPU 平均相对误差过大：{relative_l1}"
        );
        assert!(
            correlation > 0.95,
            "smallpaint 兼容模式 GPU/CPU 图像相关性过低：{correlation}"
        );
    }

    #[test]
    fn gpu_smallpaint_display_matches_cpu_for_clamp_and_reinhard() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU smallpaint 显示对拍：没有可用的 wgpu 适配器");
            return;
        };
        let scene = crate::scene::library::find_builtin("smallpaint")
            .expect("smallpaint 应存在")
            .load();
        let (width, height, samples, seed) = (32_u32, 24_u32, 4_u32, 2026_u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);

        let gpu_linear = renderer.read_display_linear();
        let cpu_linear = render_reference_display(&scene, width, height, samples, seed);
        assert_eq!(gpu_linear.len(), cpu_linear.len());
        let mut absolute_sum = 0.0_f64;
        let mut reference_sum = 0.0_f64;
        let mut above_one = 0usize;
        for (g, c) in gpu_linear.iter().zip(cpu_linear.iter()) {
            assert!(g.is_finite() && c.is_finite());
            absolute_sum += (*g - *c).length() as f64;
            reference_sum += c.length().max(1.0e-4) as f64;
            above_one += usize::from(c.max_component() > 1.0);
        }
        assert!(
            above_one > 0,
            "smallpaint 的样本里应该有 >1 的均值，才能检验预 clamp 问题"
        );
        let relative_l1 = absolute_sum / reference_sum.max(f64::MIN_POSITIVE);
        assert!(
            relative_l1 < 0.02,
            "smallpaint 显示线性口径误差过大：{relative_l1}"
        );

        for tone_map in [ToneMap::Clamp, ToneMap::Reinhard] {
            renderer.set_tone_mapping(tone_map, 0.0, 2.2);
            let gpu_rgba = renderer.read_display_rgba8();
            let mut difference_sum = 0.0_f64;
            let mut maximum_difference = 0_u32;
            for (index, cpu) in cpu_linear.iter().enumerate() {
                let expected = encode_rgb8(*cpu, tone_map, 0.0, 2.2);
                for channel in 0..3 {
                    let actual = gpu_rgba[index * 4 + channel];
                    let difference = u32::from(actual.abs_diff(expected[channel]));
                    difference_sum += f64::from(difference);
                    maximum_difference = maximum_difference.max(difference);
                }
            }
            let mean_difference = difference_sum / (cpu_linear.len() * 3) as f64;
            eprintln!(
                "[smallpaint display parity] {tone_map:?}: mean={mean_difference:.4}/255 max={maximum_difference}/255 above_one={above_one}/{}",
                cpu_linear.len()
            );
            assert!(
                mean_difference < 0.5,
                "smallpaint CPU/GPU 显示口径平均差过大：{mean_difference}/255"
            );
            assert!(
                maximum_difference <= 8,
                "smallpaint CPU/GPU 显示口径最大差过大：{maximum_difference}/255"
            );
        }
    }

    #[test]
    fn gpu_classic_display_clamps_subpixels_and_matches_cpu_display_reference() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 经典显示对拍测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let (width, height) = (32u32, 24u32);
        let samples = 8u32;
        let seed = 2026u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);

        // read_accumulation 把 4 个子像素槽合并成逐像素总和，w 仍等于总样本数。
        let raw = renderer.read_accumulation();
        assert_eq!(raw.len(), (width * height) as usize);
        assert!(
            raw.iter().all(|pixel| pixel[3] == samples as f32),
            "经典模式的 4 个子像素槽应合并为同一个逐像素计数"
        );

        let gpu_linear = renderer.read_display_linear();
        let cpu_linear = render_reference_display(&scene, width, height, samples, seed);
        assert_eq!(gpu_linear.len(), cpu_linear.len());
        let mut changed_by_clamp = 0usize;
        let mut difference_sum = 0.0_f64;
        let mut outlier_pixels = 0usize;
        let mut maximum_difference = 0.0_f32;
        for (index, (gpu, cpu)) in gpu_linear.iter().zip(cpu_linear.iter()).enumerate() {
            let gpu_rgb = encode_rgb8(*gpu, ToneMap::Clamp, 0.0, 2.2);
            let cpu_rgb = encode_rgb8(*cpu, ToneMap::Clamp, 0.0, 2.2);
            let mut outlier = false;
            for channel in 0..3 {
                let difference = f32::from(gpu_rgb[channel].abs_diff(cpu_rgb[channel]));
                difference_sum += f64::from(difference);
                maximum_difference = maximum_difference.max(difference);
                outlier |= difference > 8.0;
            }
            outlier_pixels += usize::from(outlier);
            let raw_mean =
                Vec3::new(raw[index][0], raw[index][1], raw[index][2]) / raw[index][3].max(1.0);
            if (raw_mean.clamp(0.0, 1.0) - *gpu).length() > 0.05 {
                changed_by_clamp += 1;
            }
        }
        let mean_difference = difference_sum / (gpu_linear.len() * 3) as f64;
        eprintln!(
            "[classic display parity] mean={mean_difference:.4}/255 max={maximum_difference:.2}/255 outliers={outlier_pixels}/{} clamp_changed={changed_by_clamp}",
            gpu_linear.len()
        );
        assert!(
            changed_by_clamp > 0,
            "这个测试场景应包含亮灯边缘，否则检验不到子像素 clamp"
        );
        assert!(
            mean_difference < 0.5,
            "GPU 与 CPU 的经典显示口径平均差过大：{mean_difference:.4}/255"
        );
        assert!(
            outlier_pixels * 50 <= gpu_linear.len(),
            "GPU 与 CPU 的经典显示口径离群像素过多：{outlier_pixels}/{}，最大 {maximum_difference:.2}/255",
            gpu_linear.len()
        );

        // 显示纹理也必须来自同一条「子像素均值 → clamp → 加权平均 → tone map」曲线。
        let display = renderer.read_display_rgba8();
        for (index, expected) in gpu_linear.iter().enumerate() {
            let expected = encode_rgb8(*expected, ToneMap::Clamp, 0.0, 2.2);
            for channel in 0..3 {
                let actual = display[index * 4 + channel];
                assert!(
                    actual.abs_diff(expected[channel]) <= 1,
                    "像素 {index} 通道 {channel}: 显示纹理 {actual} 与线性回读 {} 不一致",
                    expected[channel]
                );
            }
        }
    }

    #[test]
    fn gpu_classic_smallpt_keeps_float_float_precision_in_render() {
        // 回归：`df_guard` 曾用 `GpuGlobals::_pad` 这个 uniform padding 充当
        // 「编译期未知的 0」。在真实窗口里偶尔会看到整个场景出现与
        // df_guard 被优化掉（或退回普通 f32 求交）完全一致的条纹与自交
        // 伪影；重新采样不修复、重启进程才恢复。这里用 320×240×64，把
        // df_guard 换成恒等函数时，显示均值会从 113.8/255 升到 151.6/255；
        // 现在零值来自只读存储槽（binding 6）并缓存在 per-invocation private
        // 变量里，两个种子都应留在正常范围。
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU float-float 精度回归：没有可用的 wgpu 适配器");
            return;
        };
        let scene = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let (width, height) = (320u32, 240u32);
        for seed in [2026u32, 7] {
            let mut renderer = GpuRenderer::new(
                test_gpu.device.clone(),
                test_gpu.queue.clone(),
                width,
                height,
            );
            renderer.set_seed(seed);
            renderer.set_scene(&scene, width, height);
            renderer.render_samples(64);
            let display = renderer.read_display_rgba8();
            let mean = display
                .chunks(4)
                .flat_map(|pixel| pixel[..3].iter())
                .map(|v| f64::from(*v))
                .sum::<f64>()
                / (f64::from(width) * f64::from(height) * 3.0);
            eprintln!("[df precision regression] seed={seed} mean={mean:.2}/255");
            assert!(
                mean < 125.0,
                "smallpt_cornell 的 float-float 求交精度丢失（seed={seed}，均值 {mean:.2}/255）；\
                 请确认 df_guard 的零来自存储缓冲 binding 6，而不是被优化成恒等函数"
            );
            assert!(
                mean > 108.0,
                "smallpt_cornell 显示异常偏暗（seed={seed}，均值 {mean:.2}/255）"
            );
        }
    }

    #[test]
    fn gpu_rebuilds_accumulation_layout_when_tracing_mode_changes() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 累积布局切换测试：没有可用的 wgpu 适配器");
            return;
        };
        let explicit = default_scene().load();
        let classic = crate::scene::library::find_builtin("smallpt_cornell")
            .expect("smallpt_cornell 应存在")
            .load();
        let (width, height) = (16u32, 12u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(77);
        renderer.set_scene(&explicit, width, height);
        renderer.render_samples(2);
        assert!(
            renderer
                .read_accumulation()
                .iter()
                .all(|pixel| pixel[3] == 2.0)
        );

        renderer.set_scene(&classic, width, height);
        assert_eq!(renderer.sample_count(), 0, "切换追踪语义必须清空积累");
        renderer.render_samples(4);
        let classic_accumulation = renderer.read_accumulation();
        assert_eq!(classic_accumulation.len(), (width * height) as usize);
        assert!(
            classic_accumulation.iter().all(|pixel| pixel[3] == 4.0),
            "经典模式的 4 个子像素槽应合并成一个总计数"
        );
        assert_eq!(
            renderer.read_display_linear().len(),
            (width * height) as usize
        );

        renderer.set_scene(&explicit, width, height);
        renderer.render_samples(1);
        assert!(
            renderer
                .read_accumulation()
                .iter()
                .all(|pixel| pixel[3] == 1.0),
            "从 4 槽切回单槽后继续渲染，单槽缓冲应被正确重建"
        );

        // smallpaint 也用单槽：分别验证 单槽→经典 4 槽、经典 4 槽→smallpaint 单槽。
        let smallpaint = crate::scene::library::find_builtin("smallpaint")
            .expect("smallpaint 应存在")
            .load();
        renderer.set_scene(&smallpaint, width, height);
        assert_eq!(renderer.sample_count(), 0, "切到 smallpaint 必须清空积累");
        renderer.render_samples(3);
        assert!(
            renderer
                .read_accumulation()
                .iter()
                .all(|pixel| pixel[3] == 3.0 && pixel[..3].iter().all(|v| v.is_finite())),
            "smallpaint 应使用单槽累积且得到有限的样本"
        );
        renderer.set_scene(&classic, width, height);
        renderer.render_samples(1);
        assert!(
            renderer
                .read_accumulation()
                .iter()
                .all(|pixel| pixel[3] == 1.0),
            "从 smallpaint 单槽切回经典 4 槽后，四槽缓冲应被正确重建"
        );
    }

    #[test]
    fn gpu_and_cpu_agree_for_classic_sky_with_huge_spheres() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        // sky 有半径 1e4~1e5 的巨型球，是 float-float 求交最敏感的 extraScenes 场景。
        // 如果 WGSL 的 Df 与 CPU 版顺序不一致（或忘了走 intersect_scene_precise），
        // 这里就会像修复前那样出现明显的蓝通道偏差。
        let scene = crate::scene::library::find_builtin("sky")
            .expect("extraScenes 的 sky 应存在")
            .load();
        assert_eq!(
            scene.tracing_mode,
            crate::scene::TracingMode::ClassicSmallpt
        );

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let seed = 2026u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, seed);
        assert_parity("gpu classic sky parity", &gpu, &cpu, samples);
    }

    #[test]
    fn gpu_and_cpu_agree_for_classic_vista_cloud_without_self_hit_band() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 对照测试：没有可用的 wgpu 适配器");
            return;
        };
        // 截图里的旧式拖动后相机：origin 变成 (49.81, 51.97, 295.58)，仍看向原来的
        // 注视点。新相机没有持久 target，这里用 look_at 复现完全相同的朝向。
        // 此时 vista_declaration 的云层（球 19/20）会暴露下面这个回归。
        let mut scene = crate::scene::library::find_builtin("vista_declaration")
            .expect("vista_declaration 应存在")
            .load();
        let old_target = scene.camera.origin + scene.camera.axes().forward;
        scene.camera.origin = Vec3::new(49.81, 51.97, 295.58);
        assert!(scene.camera.look_at(old_target));
        let (width, height) = (960u32, 720u32);
        let samples = 96u32;
        let seed = 2026u32;

        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let basis = scene.camera.basis(width, height);
        let inv_samples = 1.0 / samples as f32;

        // 只看云层：CPU 以相同的像素/样本编号重算这两颗球覆盖的像素。
        // 修复前它们平均差约 7/255，且差值集中在一条自命中暗带上。
        let (x0, y0, cw, ch) = (520u32, 150u32, 125u32, 120u32);
        let mut cloud_pixels = 0usize;
        let mut absolute_sum = 0.0_f64;
        let mut max_difference = 0.0_f32;
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                let center_ray = basis.ray(x, y, 0.0, 0.0);
                let Some(hit) = intersect_scene_precise(&scene, &center_ray) else {
                    continue;
                };
                if hit.index != 19 && hit.index != 20 {
                    continue;
                }
                cloud_pixels += 1;
                let mut cpu_sum = Vec3::ZERO;
                for sample_index in 0..samples {
                    cpu_sum += sample_pixel_radiance(&scene, &basis, seed, sample_index, x, y);
                }
                let cpu_mean = cpu_sum * inv_samples;
                let g = gpu[(y * width + x) as usize];
                let gpu_mean = Vec3::new(g[0], g[1], g[2]) * inv_samples;
                let cpu_rgb = encode_rgb8(cpu_mean, ToneMap::Clamp, 0.0, 2.2);
                let gpu_rgb = encode_rgb8(gpu_mean, ToneMap::Clamp, 0.0, 2.2);
                let difference = cpu_rgb
                    .iter()
                    .zip(gpu_rgb.iter())
                    .map(|(&a, &b)| f64::from(a.abs_diff(b)))
                    .sum::<f64>()
                    / 3.0;
                absolute_sum += difference;
                max_difference = max_difference.max(difference as f32);
            }
        }
        assert!(cloud_pixels > 2000, "云层掩码太小：{cloud_pixels} 像素");
        let mean_absolute_difference = absolute_sum / cloud_pixels as f64;
        eprintln!(
            "[vista cloud parity] {cloud_pixels} 像素，平均通道误差 {mean_absolute_difference:.3}/255，最大 {max_difference:.2}/255"
        );
        // 修复后 96 spp 实测平均约 0.08/255、最大约 1.3/255；
        // 旧求交公式会在这片云上留下 7/255 量级差（单像素最大差值 >30）。
        assert!(
            mean_absolute_difference < 0.5,
            "GPU/CPU 云层出现系统性亮度差：平均 {mean_absolute_difference:.3}/255"
        );
        assert!(
            max_difference < 4.0,
            "GPU/CPU 云层单个像素差过大：最大 {max_difference:.2}/255"
        );
    }

    #[test]
    fn gpu_and_cpu_agree_when_lights_are_separated_by_unlit_spheres() {
        // 直接光采样在 GPU 上只遍历 light_indices，在 CPU 上遍历全部球再跳过不发光的。
        // 三盏灯之间夹着不发光的球，正好检验两边第 k 盏灯拿到的是不是同一对随机数：
        // 顺序错位的典型症状是红/绿/蓝哪一盏的噪声对不上，relative L1 会明显抬高。
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 多光源对照测试：没有可用的 wgpu 适配器");
            return;
        };
        let light = |center: Vec3, emission: Vec3| Sphere {
            center,
            radius: 0.6,
            emission,
            color: Vec3::ZERO,
            material: crate::scene::Material::Diffuse,
        };
        let floor = Sphere::new(
            Vec3::new(0.0, -1001.0, 0.0),
            1000.0,
            Vec3::splat(0.7),
            crate::scene::Material::Diffuse,
        );
        let mirror = Sphere::new(
            Vec3::new(0.0, 1.0, 1.0),
            1.0,
            Vec3::splat(0.9),
            crate::scene::Material::Specular,
        );
        let scene = Scene::new(
            crate::camera::Camera::new(Vec3::new(0.0, 1.5, 7.0), Vec3::new(0.0, 1.0, 0.0)),
            vec![
                floor,
                light(Vec3::new(-2.0, 3.0, -1.0), Vec3::new(12.0, 0.0, 0.0)),
                mirror,
                light(Vec3::new(0.0, 3.5, -2.0), Vec3::new(0.0, 12.0, 0.0)),
                Sphere::new(
                    Vec3::new(2.5, 0.5, 0.5),
                    0.5,
                    Vec3::splat(0.6),
                    crate::scene::Material::Diffuse,
                ),
                light(Vec3::new(2.0, 3.0, -1.0), Vec3::new(0.0, 0.0, 12.0)),
            ],
        );
        assert_eq!(scene.emissive_indices(), vec![1, 3, 5]);

        let (width, height) = (64u32, 48u32);
        let samples = 4u32;
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(7);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        let gpu = renderer.read_accumulation();
        let cpu = render_reference(&scene, width, height, samples, 7);
        assert_parity("gpu multi-light parity", &gpu, &cpu, samples);
    }

    /// GPU 累积缓冲（xyz 总和、w 计数）与 CPU 参考（逐像素平均）的统计对拍。
    ///
    /// 先逐像素断言计数、有限、非负；再算 relative L1、亮度 Pearson 相关与离群像素比例。
    /// 阈值 `relative_l1 < 0.02`、`corr > 0.99` 为不同 GPU 的超越函数精度留足余量，
    /// 但足以抓住「某一盏灯被漏掉」这种系统性偏差。
    fn assert_parity(label: &str, gpu: &[[f32; 4]], cpu_mean: &[Vec3], samples: u32) {
        assert_eq!(gpu.len(), cpu_mean.len(), "{label}: 像素数不一致");
        // samples 取 2 的幂时「总和 ÷ 样本数」是精确的，不会引入额外的舍入差异。
        assert!(samples.is_power_of_two(), "{label}: 对拍样本数应为 2 的幂");
        let inv = 1.0 / samples as f32;

        let mut absolute_sum = 0.0_f64;
        let mut reference_sum = 0.0_f64;
        let mut bright = 0usize;
        let mut outliers = 0usize;
        let mut gpu_luma = Vec::with_capacity(gpu.len());
        let mut cpu_luma = Vec::with_capacity(cpu_mean.len());
        let mut worst_relative = 0.0_f32;
        let mut worst_index = 0usize;

        for (index, (g, c)) in gpu.iter().zip(cpu_mean.iter()).enumerate() {
            assert_eq!(g[3], samples as f32, "{label}: 像素 {index} 的样本计数不对");
            let g = Vec3::new(g[0] * inv, g[1] * inv, g[2] * inv);
            assert!(
                g.is_finite() && c.is_finite(),
                "{label}: 像素 {index} 出现非有限值"
            );
            assert!(
                g.x >= 0.0 && g.y >= 0.0 && g.z >= 0.0,
                "{label}: 像素 {index} GPU 为负色 {g:?}"
            );
            absolute_sum += (g - *c).length() as f64;
            reference_sum += c.length() as f64;
            let gl = g.x + g.y + g.z;
            let cl = c.x + c.y + c.z;
            gpu_luma.push(gl);
            cpu_luma.push(cl);
            let relative = (g - *c).length() / c.length().max(1.0e-3);
            if relative > 0.02 {
                outliers += 1;
            }
            if relative > worst_relative {
                worst_relative = relative;
                worst_index = index;
            }
            if gl > 0.01 || cl > 0.01 {
                bright += 1;
            }
        }
        assert!(bright > 100, "{label}: 有效像素太少，图像可能全黑");

        let mean_gpu = gpu_luma.iter().sum::<f32>() / gpu_luma.len() as f32;
        let mean_cpu = cpu_luma.iter().sum::<f32>() / cpu_luma.len() as f32;
        let mut covariance = 0.0_f64;
        let mut var_gpu = 0.0_f64;
        let mut var_cpu = 0.0_f64;
        for (&g, &c) in gpu_luma.iter().zip(cpu_luma.iter()) {
            let dg = f64::from(g - mean_gpu);
            let dc = f64::from(c - mean_cpu);
            covariance += dg * dc;
            var_gpu += dg * dg;
            var_cpu += dc * dc;
        }
        let correlation = covariance / (var_gpu * var_cpu).sqrt();
        let relative_l1 = absolute_sum / reference_sum.max(f64::MIN_POSITIVE);

        eprintln!(
            "[{label}] relative_l1={relative_l1:.6e}, corr={correlation:.6}, outliers={outliers}/{} ({:.2}%), worst_relative={worst_relative:.4} at px {worst_index}, mean_gpu={mean_gpu:.5}, mean_cpu={mean_cpu:.5}",
            gpu.len(),
            100.0 * outliers as f64 / gpu.len() as f64
        );

        assert!(
            relative_l1 < 0.02,
            "{label}: GPU 与 CPU 的平均相对误差过大 {relative_l1}"
        );
        assert!(
            correlation > 0.99,
            "{label}: GPU 与 CPU 图像相关性过低 {correlation}"
        );
    }

    #[test]
    fn gpu_render_is_deterministic_and_seed_sensitive() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 确定性测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = default_scene().load();
        let mut renderer =
            GpuRenderer::new(test_gpu.device.clone(), test_gpu.queue.clone(), 16, 12);

        renderer.set_seed(7);
        renderer.set_scene(&scene, 16, 12);
        renderer.render_samples(1);
        let first = renderer.read_accumulation();

        renderer.set_scene(&scene, 16, 12);
        renderer.render_samples(1);
        let second = renderer.read_accumulation();
        assert_eq!(first, second, "相同种子与场景应逐位复现");

        renderer.set_seed(8);
        renderer.set_scene(&scene, 16, 12);
        renderer.render_samples(1);
        let third = renderer.read_accumulation();
        assert_ne!(first, third, "换种子应改变采样结果");
    }

    #[test]
    fn gpu_accumulation_adds_samples_and_clear_resets_it() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 累积测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = default_scene().load();
        let (width, height) = (24, 18);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(99);
        renderer.set_scene(&scene, width, height);

        renderer.render_samples(1);
        let one = renderer.read_accumulation();
        renderer.render_samples(1);
        let two = renderer.read_accumulation();
        assert_eq!(renderer.sample_count(), 2);
        for (a, b) in one.iter().zip(two.iter()) {
            assert_eq!(b[3], 2.0, "累积样本计数应递增");
            assert!(b[0] >= a[0] - 1.0e-4 && b[1] >= a[1] - 1.0e-4 && b[2] >= a[2] - 1.0e-4);
        }

        renderer.clear_accumulation();
        assert_eq!(renderer.sample_count(), 0);
        let cleared = renderer.read_accumulation();
        assert!(
            cleared.iter().all(|pixel| pixel == &[0.0; 4]),
            "清空后累积缓冲应全为零"
        );
        let display = renderer.read_display_rgba8();
        assert!(
            display.iter().all(|&byte| byte == 0 || byte == 255),
            "清空后显示纹理应为纯黑且不透明"
        );
        assert!(
            display
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
    }

    #[test]
    fn gpu_display_texture_uses_the_same_tonemap_as_cpu_reference() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 显示测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = default_scene().load();
        // 17×13 的行字节数不是 256 的倍数，专门用来测试读回时去掉行填充。
        let (width, height) = (17u32, 13u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(2026);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(2);

        let accumulation = renderer.read_accumulation();
        let rgba = renderer.read_display_rgba8();
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        assert!(
            rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "alpha 应为不透明"
        );
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] > 0 || pixel[1] > 0 || pixel[2] > 0)
        );

        for &index in &[0usize, 31, 97, 150, (width * height - 1) as usize] {
            let pixel = &rgba[index * 4..index * 4 + 4];
            let wa = accumulation[index][3].max(1.0);
            let mean = Vec3::new(
                accumulation[index][0] / wa,
                accumulation[index][1] / wa,
                accumulation[index][2] / wa,
            );
            let expected = encode_rgb8(mean, ToneMap::Clamp, 0.0, 2.2);
            for channel in 0..3 {
                let delta = i32::from(pixel[channel]) - i32::from(expected[channel]);
                assert!(
                    delta.abs() <= 2,
                    "像素 {index} 通道 {channel}: GPU={} CPU={} (Δ={delta})",
                    pixel[channel],
                    expected[channel]
                );
            }
        }

        // 切换色调映射只应改变显示纹理，不应清空样本计数。
        let before = rgba;
        renderer.set_tone_mapping(ToneMap::Reinhard, 0.0, 2.2);
        assert_eq!(renderer.sample_count(), 2);
        let after = renderer.read_display_rgba8();
        assert_ne!(before, after, "切换色调映射后显示应变化");
        assert_eq!(
            renderer.read_accumulation(),
            accumulation,
            "显示设置不应改动累积缓冲"
        );
    }

    /// 调一次 `set_tone_mapping`，把 GPU RGBA8 与 CPU `encode_rgb8` 逐通道对比。
    ///
    /// `requested` 是传给 `set_tone_mapping` 的原始 `(ev, gamma)`，`expected` 是
    /// 按文档限幅/回落后 CPU 参考应使用的值；两者不同时用来验证非法参数处理。
    /// 返回 `(平均差, 最大差, GPU 读回字节)`，单位均为 0–255 的色阶。
    fn assert_display_matches_cpu(
        renderer: &mut GpuRenderer,
        linear: &[Vec3],
        tone_map: ToneMap,
        requested: (f32, f32),
        expected: (f32, f32),
        context: &str,
    ) -> (f64, u32, Vec<u8>) {
        let (ev, gamma) = requested;
        let (expected_ev, expected_gamma) = expected;
        renderer.set_tone_mapping(tone_map, ev, gamma);
        let rgba = renderer.read_display_rgba8();
        assert_eq!(
            rgba.len(),
            linear.len() * 4,
            "{context}: RGBA 读回长度应为 像素数×4"
        );
        let mut difference_sum = 0.0_f64;
        let mut maximum_difference = 0_u32;
        let mut worst = (0_usize, 0_usize, 0_u8, 0_u8);
        for (index, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(pixel[3], 255, "{context}: 像素 {index} 的 alpha 应为 255");
            let expected_rgb = encode_rgb8(linear[index], tone_map, expected_ev, expected_gamma);
            for channel in 0..3 {
                let actual = pixel[channel];
                let expected = expected_rgb[channel];
                let difference = u32::from(actual.abs_diff(expected));
                difference_sum += f64::from(difference);
                if difference > maximum_difference {
                    maximum_difference = difference;
                    worst = (index, channel, actual, expected);
                }
            }
        }
        let mean_difference = difference_sum / (linear.len() * 3) as f64;
        assert!(
            maximum_difference <= 4,
            "{context}: 最大差过大，像素 {} 通道 {}: GPU={} CPU={} (Δ={maximum_difference}/255)，\
             请求 ev={ev}, gamma={gamma}，期望按 ev={expected_ev}, gamma={expected_gamma} 编码",
            worst.0,
            worst.1,
            worst.2,
            worst.3
        );
        assert!(
            mean_difference < 0.5,
            "{context}: 平均差过大 {mean_difference:.4}/255（max={maximum_difference}/255），\
             请求 ev={ev}, gamma={gamma}，期望按 ev={expected_ev}, gamma={expected_gamma} 编码"
        );
        (mean_difference, maximum_difference, rgba)
    }

    /// 故意不夹紧 gamma 的 CPU 编码，只用于证明限幅用例不是空跑。
    ///
    /// [`encode_rgb8`] 自己也会执行 `gamma.max(0.05)`，若直接拿它算「未限幅」结果，
    /// 有限且小于 0.05 的 gamma 会与限幅后的参考逐字节相同，掩盖空跑。
    fn encode_rgb8_with_raw_gamma(linear: Vec3, tone_map: ToneMap, ev: f32, gamma: f32) -> [u8; 3] {
        let encode = |channel: f32| -> u8 {
            let mapped = crate::render::tonemap::map_tone(channel, tone_map, ev);
            (mapped.powf(1.0 / gamma) * 255.0 + 0.5) as u8
        };
        [encode(linear.x), encode(linear.y), encode(linear.z)]
    }

    #[test]
    fn gpu_display_matches_cpu_for_all_tonemaps_ev_and_gamma() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 显示参数矩阵测试：没有可用的 wgpu 适配器");
            return;
        };
        eprintln!(
            "[gpu display matrix] 适配器：{} / {:?} / {:?}",
            test_gpu.info.name, test_gpu.info.backend, test_gpu.info.device_type
        );

        // smallpaint 的线性均值里有 >1 的高光和中间调，能同时检验色调映射曲线、
        // EV 曝光与伽马编码；先渲染一次，后续只重跑 present，不改动累积缓冲。
        let scene = crate::scene::library::find_builtin("smallpaint")
            .expect("smallpaint 应存在")
            .load();
        let (width, height, samples, seed) = (32_u32, 24_u32, 4_u32, 2026_u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(samples);
        assert_eq!(renderer.sample_count(), samples);

        let linear = renderer.read_display_linear();
        assert_eq!(linear.len(), (width * height) as usize);
        assert!(
            linear.iter().all(|color| color.is_finite()),
            "读回的线性颜色应全部有限"
        );
        let above_one = linear
            .iter()
            .filter(|color| color.max_component() > 1.0)
            .count();
        assert!(
            above_one > 0,
            "smallpaint 的线性均值里必须有 >1 的值，才能区分 Clamp/Reinhard/ACES"
        );
        let mid_tones = linear
            .iter()
            .filter(|color| {
                [color.x, color.y, color.z]
                    .into_iter()
                    .any(|channel| (0.05..0.95).contains(&channel))
            })
            .count();
        assert!(
            mid_tones > 0,
            "smallpaint 的线性均值里必须有中间调，才能区分不同 EV 与 Gamma"
        );
        let accumulation = renderer.read_accumulation();

        let ev_values = [-1.5_f32, 0.0, 1.5];
        let gamma_values = [1.0_f32, 2.2, 3.0];
        let mut outputs =
            Vec::with_capacity(ToneMap::ALL.len() * ev_values.len() * gamma_values.len());
        for tone_map in ToneMap::ALL {
            for ev in ev_values {
                for gamma in gamma_values {
                    let context = format!("矩阵 tone_map={tone_map:?} ev={ev} gamma={gamma}");
                    let (mean, max, rgba) = assert_display_matches_cpu(
                        &mut renderer,
                        &linear,
                        tone_map,
                        (ev, gamma),
                        (ev, gamma),
                        &context,
                    );
                    eprintln!(
                        "[gpu display matrix] {tone_map:?} ev={ev:+.1} gamma={gamma:.1}: \
                         mean={mean:.4}/255 max={max}/255"
                    );
                    assert_eq!(
                        renderer.sample_count(),
                        samples,
                        "{context}: 改显示参数不应改变样本计数"
                    );
                    assert_eq!(
                        renderer.read_accumulation(),
                        accumulation,
                        "{context}: 改显示参数不应改动累积缓冲"
                    );
                    outputs.push(rgba);
                }
            }
        }

        // 防止测试空跑：27 个组合必须都产生实际且互不相同的画面。
        let mut unique: Vec<&[u8]> = Vec::with_capacity(outputs.len());
        for rgba in &outputs {
            if !unique.contains(&rgba.as_slice()) {
                unique.push(rgba.as_slice());
            }
        }
        assert_eq!(
            unique.len(),
            outputs.len(),
            "27 个色调映射组合应产生互不相同的画面，实际只有 {} 种；above_one={above_one}, mid_tones={mid_tones}",
            unique.len()
        );

        // 非法/越界参数：应与按文档限幅或回落后的 CPU 编码一致，且不扰动采样状态。
        let default_gamma = crate::render::tonemap::DEFAULT_GAMMA;
        struct ClampCase {
            label: &'static str,
            tone_map: ToneMap,
            requested: (f32, f32),
            expected: (f32, f32),
        }
        let clamp_cases = [
            ClampCase {
                label: "EV=100 夹紧到 16",
                tone_map: ToneMap::Aces,
                requested: (100.0, 2.2),
                expected: (16.0, 2.2),
            },
            ClampCase {
                label: "EV=-100 夹紧到 -16",
                tone_map: ToneMap::Aces,
                requested: (-100.0, 2.2),
                expected: (-16.0, 2.2),
            },
            ClampCase {
                label: "gamma=0.01 夹紧到 0.05",
                tone_map: ToneMap::Clamp,
                requested: (0.0, 0.01),
                expected: (0.0, 0.05),
            },
            ClampCase {
                label: "gamma=-1 夹紧到 0.05",
                tone_map: ToneMap::Clamp,
                requested: (0.0, -1.0),
                expected: (0.0, 0.05),
            },
            ClampCase {
                label: "EV=+inf 回落 0",
                tone_map: ToneMap::Aces,
                requested: (f32::INFINITY, 2.2),
                expected: (0.0, 2.2),
            },
            ClampCase {
                label: "EV=-inf 回落 0",
                tone_map: ToneMap::Aces,
                requested: (f32::NEG_INFINITY, 2.2),
                expected: (0.0, 2.2),
            },
            ClampCase {
                label: "EV=NaN 回落 0",
                tone_map: ToneMap::Aces,
                requested: (f32::NAN, 2.2),
                expected: (0.0, 2.2),
            },
            ClampCase {
                label: "gamma=+inf 回落默认伽马",
                tone_map: ToneMap::Aces,
                requested: (0.0, f32::INFINITY),
                expected: (0.0, default_gamma),
            },
            ClampCase {
                label: "gamma=-inf 回落默认伽马",
                tone_map: ToneMap::Aces,
                requested: (0.0, f32::NEG_INFINITY),
                expected: (0.0, default_gamma),
            },
            ClampCase {
                label: "gamma=NaN 回落默认伽马",
                tone_map: ToneMap::Aces,
                requested: (0.0, f32::NAN),
                expected: (0.0, default_gamma),
            },
        ];
        for case in &clamp_cases {
            // 先确认这个场景确实能区分「原始非法参数」与「限幅/回落后的参数」，
            // 否则像高曝光饱和那样，即使实现没限幅也可能碰巧通过。
            let expected_differs_from_raw = linear.iter().any(|color| {
                let expected = encode_rgb8(*color, case.tone_map, case.expected.0, case.expected.1);
                let raw = if case.requested.1.is_finite() && case.requested.1 < 0.05 {
                    encode_rgb8_with_raw_gamma(
                        *color,
                        case.tone_map,
                        case.requested.0,
                        case.requested.1,
                    )
                } else {
                    encode_rgb8(*color, case.tone_map, case.requested.0, case.requested.1)
                };
                expected != raw
            });
            assert!(
                expected_differs_from_raw,
                "{}: 场景线性值无法区分原始参数与限幅后参数，断言会空跑",
                case.label
            );
            let (mean, max, _) = assert_display_matches_cpu(
                &mut renderer,
                &linear,
                case.tone_map,
                case.requested,
                case.expected,
                case.label,
            );
            eprintln!(
                "[gpu display clamp] {}: mean={mean:.4}/255 max={max}/255",
                case.label
            );
            assert_eq!(
                renderer.sample_count(),
                samples,
                "{}: 改显示参数不应改变样本计数",
                case.label
            );
            assert_eq!(
                renderer.read_accumulation(),
                accumulation,
                "{}: 改显示参数不应改动累积缓冲",
                case.label
            );
        }
    }

    #[test]
    fn gpu_handles_an_empty_scene_and_zero_sample_requests() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 空场景测试：没有可用的 wgpu 适配器");
            return;
        };
        let empty = Scene::new(default_scene().load().camera, Vec::new());
        let mut renderer = GpuRenderer::new(test_gpu.device.clone(), test_gpu.queue.clone(), 8, 8);
        renderer.set_scene(&empty, 8, 8);
        renderer.render_samples(0);
        assert_eq!(renderer.sample_count(), 0);
        renderer.render_samples(1);
        assert_eq!(renderer.sample_count(), 1);
        let accumulation = renderer.read_accumulation();
        // 空场景仍然会累积「样本次数」，但每个样本的辐射亮度是零。
        assert!(
            accumulation.iter().all(|pixel| pixel[0] == 0.0
                && pixel[1] == 0.0
                && pixel[2] == 0.0
                && pixel[3] == 1.0),
            "空场景的辐射亮度应为零、样本计数应为 1"
        );
    }

    #[test]
    fn cpu_reference_helper_can_render_a_small_image_without_gpu() {
        // 这个测试不依赖适配器：保证无 GPU 时仍有一条可验证的参考路径。
        let scene = default_scene().load();
        let pixels = render_reference(&scene, 8, 6, 1, 1);
        assert_eq!(pixels.len(), 48);
        assert!(pixels.iter().any(|c| c.max_component() > 0.0));
    }

    #[test]
    fn linear_display_readback_matches_the_display_texture() {
        // 「导出 16 位 PNG / HDR」使用 read_display_linear 的显示口径线性值；16 位版本必须
        // 和 8 位显示纹理是同一条显示曲线，HDR 则应原样保留这份线性亮度。显式场景此处
        // 正好等于原始平均；经典模式的子像素 clamp 口径另有专门对拍测试。
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 导出测试：没有可用的 wgpu 适配器");
            return;
        };
        let scene = default_scene().load();
        let (width, height) = (32u32, 24u32);
        let mut renderer = GpuRenderer::new(
            test_gpu.device.clone(),
            test_gpu.queue.clone(),
            width,
            height,
        );
        renderer.set_seed(3);
        renderer.set_scene(&scene, width, height);
        renderer.render_samples(2);

        let display = renderer.read_display_rgba8();
        let linear = renderer.read_display_linear();
        let rgb16 = crate::export::linear_to_rgb16(&linear, ToneMap::Clamp, 0.0, 2.2);
        assert_eq!(rgb16.len(), (width * height * 3) as usize);
        for (index, (sixteen, eight)) in rgb16
            .as_chunks::<3>()
            .0
            .iter()
            .zip(display.as_chunks::<4>().0)
            .enumerate()
        {
            for channel in 0..3 {
                let scaled = i32::from(sixteen[channel]);
                let difference = (scaled - 257 * i32::from(eight[channel])).abs();
                assert!(
                    difference <= 257,
                    "像素 {index} 通道 {channel}: 16 位 {scaled} 与 8 位 {} 不在同一条显示曲线上",
                    eight[channel]
                );
            }
        }

        let hdr = crate::export::encode_hdr(width, height, &crate::export::flatten_linear(&linear))
            .expect("HDR 编码应成功");
        let decoder = image::codecs::hdr::HdrDecoder::new(std::io::Cursor::new(&hdr[..]))
            .expect("HDR 解码器应接受");
        let decoded = image::DynamicImage::from_decoder(decoder)
            .expect("HDR 应能解码")
            .to_rgb32f();
        // RGBE 每像素共享一个指数、8 位尾数：量化误差不超过该像素最大通道的 1/128。
        for (got, want) in decoded
            .as_raw()
            .as_chunks::<3>()
            .0
            .iter()
            .zip(linear.iter())
        {
            let scale = want.max_component();
            let want = [want.x, want.y, want.z];
            for channel in 0..3 {
                assert!(
                    (got[channel] - want[channel]).abs() <= scale / 128.0 + 1.0e-9,
                    "HDR 往返偏差过大：{} vs {want:?}",
                    got[channel]
                );
            }
        }
    }

    #[test]
    fn gpu_renders_all_builtin_scenes_without_errors() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 全场景测试：没有可用的 wgpu 适配器");
            return;
        };
        for entry in &crate::scene::BUILTIN_SCENES {
            let scene = entry.load();
            // 复杂场景有 783 个球，用更小的分辨率做一次冒烟渲染即可。
            let (width, height) = if entry.id == "complex" {
                (24, 18)
            } else {
                (32, 24)
            };
            let mut renderer = GpuRenderer::new(
                test_gpu.device.clone(),
                test_gpu.queue.clone(),
                width,
                height,
            );
            renderer.set_seed(11);
            renderer.set_scene(&scene, width, height);
            let started = Instant::now();
            renderer.render_samples(1);
            let elapsed = started.elapsed();

            let accumulation = renderer.read_accumulation();
            assert_eq!(accumulation.len(), (width * height) as usize);
            assert!(
                accumulation.iter().all(|pixel| {
                    pixel[0].is_finite()
                        && pixel[1].is_finite()
                        && pixel[2].is_finite()
                        && pixel[0] >= 0.0
                        && pixel[1] >= 0.0
                        && pixel[2] >= 0.0
                        && pixel[3] == 1.0
                }),
                "场景 {} 产生了非法累积值",
                entry.id
            );
            assert!(
                accumulation
                    .iter()
                    .any(|pixel| pixel[0] + pixel[1] + pixel[2] > 0.0),
                "场景 {} 渲染结果全黑",
                entry.id
            );
            eprintln!(
                "[gpu smoke] {} {width}×{height} 1 spp：{elapsed:.2?}",
                entry.id
            );
        }
    }

    #[test]
    #[ignore = "手动性能探针：cargo test --release gpu_benchmark_probe -- --ignored --nocapture"]
    fn gpu_benchmark_probe() {
        let Some(test_gpu) = create_test_gpu() else {
            eprintln!("跳过 GPU 性能探针：没有可用的 wgpu 适配器");
            return;
        };
        eprintln!(
            "[bench] 适配器：{} / {:?}",
            test_gpu.info.name, test_gpu.info.backend
        );
        let cases = [
            ("cornell", 960_u32, 720_u32, 16_u32),
            ("cornell", 1024, 768, 16),
            ("simple", 960, 720, 32),
            ("complex", 640, 480, 1),
            ("complex", 960, 720, 1),
        ];
        for (id, width, height, samples) in cases {
            let entry = crate::scene::library::find_builtin(id).expect("内置场景 id 应存在");
            let scene = entry.load();
            let mut renderer = GpuRenderer::new(
                test_gpu.device.clone(),
                test_gpu.queue.clone(),
                width,
                height,
            );
            renderer.set_seed(2026);
            renderer.set_scene(&scene, width, height);
            renderer.render_samples(1); // 预热驱动与管线
            renderer.set_scene(&scene, width, height); // 清空，重新计时
            let started = Instant::now();
            renderer.render_samples(samples);
            let elapsed = started.elapsed();
            let throughput = f64::from(width * height * samples) / elapsed.as_secs_f64() / 1.0e6;
            eprintln!(
                "[bench] {id} {width}×{height} × {samples} spp：{elapsed:.2?} → {throughput:.1} M 样本/秒"
            );
        }
    }
}
