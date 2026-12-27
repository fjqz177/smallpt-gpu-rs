//! 视口导航控制器：把鼠标/键盘手势转换成对相机姿态的修改。
//!
//! # 职责边界
//!
//! - 本模块不依赖 egui，也不碰 GPU；输入是「开始/拖动/结束/滚轮/按住键」这些意图。
//! - 相机的持久状态只有 [`Camera`] 里的位置、朝向和镜头；拖拽深度、推拉锚点、
//!   环绕支点与导航参考尺度都只存在于这里的会话状态，不进入 `Scene` 和撤销快照。
//! - 一次鼠标拖动在按下时锁定手势类型（环顾/平移/推拉/环绕），中途按其它修饰键
//!   不会切换动作；整次拖动共用一个固定的深度/锚点/支点。
//!
//! # 手势速查
//!
//! - 中键拖动：原地环顾（位置不动，只改朝向）。
//! - `Shift`+中键：屏幕平面平移，整次拖动用按下时取好的中心命中深度换算。
//! - `Ctrl`+中键 / 滚轮：沿视线朝固定世界锚点推拉，不改变 FOV。
//! - `Alt`+中键按在可见表面：绕那个支点刚性旋转；没有命中就不开始。
//! - `WASD`/`QE`：沿视线飞行、侧移、世界竖直；速度取当前场景的导航尺度。

use crate::camera::Camera;
use crate::math::{Ray, Vec3};
use crate::render::cpu::intersect_scene;
use crate::scene::Scene;
use std::time::{Duration, Instant};

/// 环顾一个逻辑点对应的弧度（和 Blender 默认轨道视口同量级）。
pub const LOOK_RADIANS_PER_POINT: f32 = 0.0075;
/// `Ctrl`+中键推拉：每个逻辑点的指数倍率。
pub const DRAG_DOLLY_PER_POINT: f32 = 0.008;
/// 滚轮推拉：每个逻辑点滚动量的指数倍率（约 40 点一格 → 18%）。
pub const WHEEL_DOLLY_PER_POINT: f32 = 0.005;
/// 按住 `Shift` 时的移动速度倍率。
pub const FAST_MOVE_MULTIPLIER: f32 = 3.0;
/// 默认鼠标灵敏度倍率。
pub const DEFAULT_MOUSE_SENSITIVITY: f32 = 1.0;
/// 默认移动速度倍率。
pub const DEFAULT_MOVE_SPEED: f32 = 1.0;
/// 移动速度与导航尺度 `S` 的比例：默认约 `0.12 S` 单位/秒。
pub const BASE_SPEED_FACTOR: f32 = 0.12;
/// 键盘环顾的偏航角速度（弧度/秒）。
const KEY_YAW_RADIANS_PER_SECOND: f32 = 1.35;
/// 键盘环顾的俯仰角速度（弧度/秒）。
const KEY_PITCH_RADIANS_PER_SECOND: f32 = 1.05;
/// 逐帧移动拆成不超过这个时长的子步，保证不同帧率下位移一致。
const KEY_SUBSTEP_SECONDS: f32 = 1.0 / 120.0;
/// 单帧最多接受的真实时间，避免窗口失焦恢复后一次跳很远。
const MAX_KEY_FRAME_SECONDS: f32 = 0.10;
/// 滚轮连续手势的空闲合并窗口（按最近一次滚轮输入的墙钟时间计算）。
const WHEEL_GROUP_IDLE: Duration = Duration::from_millis(350);

/// 鼠标拖动开始时锁定的手势类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureKind {
    /// 原地环顾：固定位置，只改偏航/俯仰。
    Look,
    /// 屏幕平面平移：固定朝向和镜头。
    Pan,
    /// 沿视线朝固定锚点推拉：固定朝向和镜头。
    Dolly,
    /// 绕可见表面上的明确支点旋转整台相机。
    Orbit,
}

impl GestureKind {
    /// 按修饰键决定拖动类型；`Alt` 优先于 `Shift` 优先于 `Ctrl`。
    pub fn from_modifiers(alt: bool, shift: bool, ctrl: bool) -> Self {
        if alt {
            Self::Orbit
        } else if shift {
            Self::Pan
        } else if ctrl {
            Self::Dolly
        } else {
            Self::Look
        }
    }

    /// HUD 使用的短标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::Look => "环顾中",
            Self::Pan => "平移中",
            Self::Dolly => "推拉中",
            Self::Orbit => "环绕支点中",
        }
    }
}

/// `Alt`+中键没有按在可见表面上时返回；此时相机完全不改动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureStartError {
    /// 没有可用的表面命中，无法确定显式环绕支点。
    OrbitNeedsSurface,
}

/// 每帧读取到的按住键意图。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeldNavigation {
    /// 前后：+1 向前、-1 向后。
    pub forward: f32,
    /// 左右：+1 向右、-1 向左。
    pub strafe: f32,
    /// 世界 Y：+1 向上、-1 向下。
    pub lift: f32,
    /// 键盘环顾：+1 向左转、-1 向右转。
    pub turn: f32,
    /// 键盘环顾：+1 抬头、-1 低头。
    pub look_up: f32,
    /// 是否按住 `Shift` 加速。
    pub fast: bool,
}

impl HeldNavigation {
    fn has_action(self) -> bool {
        self.forward != 0.0
            || self.strafe != 0.0
            || self.lift != 0.0
            || self.turn != 0.0
            || self.look_up != 0.0
    }

    fn has_movement(self) -> bool {
        self.forward != 0.0 || self.strafe != 0.0 || self.lift != 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupOwner {
    Gesture,
    Keys,
    Wheel,
}

#[derive(Clone)]
struct ActiveGesture {
    kind: GestureKind,
    start_camera: Camera,
    /// 平移用：按下时固定下来的世界单位/逻辑点。
    world_per_point: f32,
    /// 推拉用：按下时或之前滚动序列固定下来的世界锚点。
    dolly_anchor: Vec3,
    /// 环绕用：按下时命中的可见表面点。
    orbit_pivot: Option<Vec3>,
    /// 本次手势的灵敏度快照，避免拖到一半改滑条。
    mouse_sensitivity: f32,
}

#[derive(Clone)]
struct DollyAnchor {
    camera: Camera,
    anchor: Vec3,
}

/// 一次视口导航的会话状态；不进入 `Scene`、撤销快照或 `.scn`。
pub struct NavigationController {
    /// 当前场景的导航参考尺度（单位）。
    navigation_scale: f32,
    /// 当前按住的鼠标手势；只允许一个。
    gesture: Option<ActiveGesture>,
    /// 连续滚轮/Ctrl+中键推拉共用的世界锚点。
    dolly_anchor: Option<DollyAnchor>,
    /// `Shift`+滚轮短手势内共用的中心命中深度。
    wheel_pan_depth: Option<f32>,
    /// 移动速度倍率（界面可调，默认 1×）。
    pub(crate) move_speed: f32,
    /// 鼠标灵敏度倍率（界面可调，默认 1×）。
    pub(crate) mouse_sensitivity: f32,
    /// 当前是否有一串按住键正在生效（用于撤销分组）。
    key_group_active: bool,
    history_group: Option<u64>,
    group_owner: Option<GroupOwner>,
    group_close_pending: bool,
    group_cancel_pending: bool,
    wheel_last_input: Option<Instant>,
    next_group_id: u64,
}

impl NavigationController {
    /// 为刚载入的场景建立导航状态，并从中心命中求出参考尺度。
    pub fn new(scene: &Scene, width: u32, height: u32) -> Self {
        let mut controller = Self {
            navigation_scale: 1.0,
            gesture: None,
            dolly_anchor: None,
            wheel_pan_depth: None,
            move_speed: DEFAULT_MOVE_SPEED,
            mouse_sensitivity: DEFAULT_MOUSE_SENSITIVITY,
            key_group_active: false,
            history_group: None,
            group_owner: None,
            group_close_pending: false,
            group_cancel_pending: false,
            wheel_last_input: None,
            next_group_id: 0,
        };
        controller.reset_scene(scene, width, height);
        controller
    }

    /// 切换/还原场景时重新求导航尺度，并丢弃所有临时手势状态。
    ///
    /// 用户偏好（速度与灵敏度倍率）保留。
    pub fn reset_scene(&mut self, scene: &Scene, width: u32, height: u32) {
        self.navigation_scale = compute_navigation_scale(scene, width, height);
        self.interrupt();
    }

    /// 当前场景的导航参考尺度（单位）；只用于速度与打空时的平移/锚点兜底。
    pub fn navigation_scale(&self) -> f32 {
        self.navigation_scale
    }

    /// 中止任何进行中的导航/组合状态（撤销、重做、换场景时用）。
    ///
    /// 不修改相机，也不修改历史；调用方负责让两边重新对齐。
    pub fn interrupt(&mut self) {
        self.gesture = None;
        self.dolly_anchor = None;
        self.wheel_pan_depth = None;
        self.key_group_active = false;
        self.history_group = None;
        self.group_owner = None;
        self.group_close_pending = false;
        self.group_cancel_pending = false;
        self.wheel_last_input = None;
    }

    /// 用调用方提供的墙钟时间检查连续滚轮是否已经空闲超过合并窗口。
    ///
    /// 空闲判定不依赖帧率或帧 `dt`。暂停重绘期间无需后台计时器；下一次帧或新的
    /// 滚轮输入会凭借墙钟间隔识别旧组已经过期，并在同步/分组切换时收尾。
    pub fn tick(&mut self, now: Instant) {
        if self.wheel_group_idle_elapsed(now) {
            self.request_group_close(GroupOwner::Wheel);
        }
    }

    fn wheel_group_idle_elapsed(&self, now: Instant) -> bool {
        self.group_owner == Some(GroupOwner::Wheel)
            && self.history_group.is_some()
            && self
                .wheel_last_input
                .is_some_and(|last| now.saturating_duration_since(last) > WHEEL_GROUP_IDLE)
    }

    /// 新滚轮输入到来前，如果上一串滚轮已过期，就丢弃本地组标记；历史会在收到
    /// 新组 ID 时自动结束旧组，因此不需要这一帧先调用 `take_group_close`。
    fn prepare_wheel_input(&mut self, now: Instant) {
        if self.wheel_group_idle_elapsed(now) {
            self.group_owner = None;
            self.history_group = None;
            self.group_close_pending = false;
            self.wheel_pan_depth = None;
            self.wheel_last_input = None;
        }
    }

    fn start_wheel_group(&mut self, now: Instant) {
        self.start_group(GroupOwner::Wheel);
        self.wheel_last_input = Some(now);
    }

    /// 监听外部直接修改相机（右侧面板/撤销）；释放已经不对应当前相机的推拉锚点。
    pub fn observe_camera(&mut self, camera: &Camera) {
        if let Some(saved) = &self.dolly_anchor
            && saved.camera != *camera
        {
            self.dolly_anchor = None;
        }
    }

    /// 把当前按住的键手势结束掉。调用方在弹窗打开、输入框聚焦或按住 Ctrl/Alt
    /// 等需要让路的分支里调用；当前没有窗口失焦事件直接调用本方法，失焦由输入
    /// 状态清空（不再有动作）兜底。
    pub fn release_held_keys(&mut self) {
        if self.key_group_active {
            self.key_group_active = false;
            self.request_group_close(GroupOwner::Keys);
        }
    }

    /// 当前进行中的鼠标手势类型。
    pub fn gesture_kind(&self) -> Option<GestureKind> {
        self.gesture.as_ref().map(|gesture| gesture.kind)
    }

    /// 当前显式环绕支点；只在 `Alt`+中键有效拖动期间存在。
    pub fn orbit_pivot(&self) -> Option<Vec3> {
        self.gesture.as_ref().and_then(|gesture| {
            if gesture.kind == GestureKind::Orbit {
                gesture.orbit_pivot
            } else {
                None
            }
        })
    }

    /// 开始一次中键拖动。`pointer_pixel` 是按下位置在渲染图里的像素坐标。
    ///
    /// 平移/推拉的深度与锚点在按下时固定，整次手势不重新计算；环绕则要求
    /// `pointer_pixel` 命中某个可见表面，否则返回 [`GestureStartError::OrbitNeedsSurface`]
    /// 且不改变任何状态。
    pub fn begin_gesture(
        &mut self,
        scene: &Scene,
        kind: GestureKind,
        width: u32,
        height: u32,
        view_height: f32,
        pointer_pixel: Option<(u32, u32)>,
    ) -> Result<(), GestureStartError> {
        let camera = &scene.camera;
        let mut orbit_pivot = None;
        let mut dolly_anchor = None;
        let mut world_per_point = 0.0;

        match kind {
            GestureKind::Look => {}
            GestureKind::Pan => {
                let depth = center_hit_depth(scene, width, height).unwrap_or(self.navigation_scale);
                world_per_point = camera.plane_scale() * depth / view_height.max(1.0);
            }
            GestureKind::Dolly => {
                dolly_anchor = Some(self.anchor_for(scene, width, height));
            }
            GestureKind::Orbit => {
                let (px, py) = pointer_pixel.ok_or(GestureStartError::OrbitNeedsSurface)?;
                let basis = camera.basis(width, height);
                let ray = basis.ray(px, py, 0.0, 0.0);
                let hit = intersect_scene(scene, &ray)
                    .filter(|hit| hit.t.is_finite() && hit.t > 0.05)
                    .ok_or(GestureStartError::OrbitNeedsSurface)?;
                orbit_pivot = Some(ray.at(hit.t));
            }
        }

        // 新拖动一定是一个新的撤销组；上一个滚轮/键盘组留给历史在下一帧收尾。
        self.gesture = None;
        self.dolly_anchor = None;
        self.wheel_pan_depth = None;
        self.key_group_active = false;
        if kind == GestureKind::Dolly {
            let anchor = dolly_anchor.expect("推拉开始时已求锚点");
            self.dolly_anchor = Some(DollyAnchor {
                camera: camera.clone(),
                anchor,
            });
        }
        self.start_group(GroupOwner::Gesture);
        self.gesture = Some(ActiveGesture {
            kind,
            start_camera: camera.clone(),
            world_per_point,
            dolly_anchor: dolly_anchor.unwrap_or(Vec3::ZERO),
            orbit_pivot,
            mouse_sensitivity: self.mouse_sensitivity,
        });
        Ok(())
    }

    /// 拖动中按帧位移；返回相机是否发生变化。
    ///
    /// 手势类型在 [`Self::begin_gesture`] 时已经锁定，本函数不再读取修饰键。
    pub fn apply_drag(&mut self, scene: &mut Scene, delta_x: f32, delta_y: f32) -> bool {
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return false;
        }
        let Some(gesture) = self.gesture.clone() else {
            return false;
        };
        let before = scene.camera.clone();
        let look_scale = gesture.mouse_sensitivity * LOOK_RADIANS_PER_POINT;
        match gesture.kind {
            GestureKind::Look => {
                scene
                    .camera
                    .look(-delta_x * look_scale, -delta_y * look_scale);
            }
            GestureKind::Pan => {
                scene.camera.pan(
                    -delta_x * gesture.world_per_point,
                    delta_y * gesture.world_per_point,
                );
            }
            GestureKind::Dolly => {
                let factor = (delta_y * DRAG_DOLLY_PER_POINT).exp();
                if scene.camera.dolly_toward(gesture.dolly_anchor, factor) {
                    self.dolly_anchor = Some(DollyAnchor {
                        camera: scene.camera.clone(),
                        anchor: gesture.dolly_anchor,
                    });
                }
            }
            GestureKind::Orbit => {
                if let Some(pivot) = gesture.orbit_pivot {
                    scene.camera.orbit_about_pivot(
                        pivot,
                        -delta_x * look_scale,
                        -delta_y * look_scale,
                    );
                }
            }
        }
        scene.camera != before
    }

    /// 结束一次正常拖动；整组相机变化在本次同步后收尾为一步撤销。
    pub fn end_gesture(&mut self) {
        if self.gesture.take().is_some() {
            self.request_group_close(GroupOwner::Gesture);
        }
    }

    /// 右键取消当前拖动：恢复按下前的整台相机，并丢弃撤销组。
    pub fn cancel_gesture(&mut self, scene: &mut Scene) -> bool {
        let Some(gesture) = self.gesture.take() else {
            return false;
        };
        scene.camera = gesture.start_camera;
        self.dolly_anchor = None;
        if self.group_owner == Some(GroupOwner::Gesture) && self.history_group.is_some() {
            self.group_cancel_pending = true;
            self.group_close_pending = true;
        }
        true
    }

    /// 滚轮/捏合/触控板推拉一步。`factor < 1` 靠近，`factor > 1` 后退。
    pub fn dolly_wheel(&mut self, scene: &mut Scene, factor: f32, width: u32, height: u32) -> bool {
        self.dolly_wheel_at(scene, factor, width, height, Instant::now())
    }

    fn dolly_wheel_at(
        &mut self,
        scene: &mut Scene,
        factor: f32,
        width: u32,
        height: u32,
        now: Instant,
    ) -> bool {
        if !factor.is_finite() || factor <= 0.0 || self.gesture.is_some() {
            return false;
        }
        self.prepare_wheel_input(now);
        let before = scene.camera.clone();
        let anchor = self.anchor_for(scene, width, height);
        if !scene.camera.dolly_toward(anchor, factor) {
            return false;
        }
        self.dolly_anchor = Some(DollyAnchor {
            camera: scene.camera.clone(),
            anchor,
        });
        self.start_wheel_group(now);
        scene.camera != before
    }

    /// `Shift`+滚轮：屏幕平面内的竖直/水平平移；短滚动序列共用按下时的深度。
    #[allow(clippy::too_many_arguments)]
    pub fn pan_wheel(
        &mut self,
        scene: &mut Scene,
        right_points: f32,
        up_points: f32,
        width: u32,
        height: u32,
        view_height: f32,
    ) -> bool {
        self.pan_wheel_at(
            scene,
            right_points,
            up_points,
            width,
            height,
            view_height,
            Instant::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pan_wheel_at(
        &mut self,
        scene: &mut Scene,
        right_points: f32,
        up_points: f32,
        width: u32,
        height: u32,
        view_height: f32,
        now: Instant,
    ) -> bool {
        if !right_points.is_finite()
            || !up_points.is_finite()
            || (right_points == 0.0 && up_points == 0.0)
            || self.gesture.is_some()
        {
            return false;
        }
        self.prepare_wheel_input(now);
        let depth = match self.wheel_pan_depth {
            Some(depth) => depth,
            None => {
                let depth = center_hit_depth(scene, width, height).unwrap_or(self.navigation_scale);
                self.wheel_pan_depth = Some(depth);
                depth
            }
        };
        let units_per_point = scene.camera.plane_scale() * depth / view_height.max(1.0);
        let before = scene.camera.clone();
        scene
            .camera
            .pan(right_points * units_per_point, up_points * units_per_point);
        if scene.camera == before {
            return false;
        }
        self.dolly_anchor = None;
        self.start_wheel_group(now);
        true
    }

    /// 处理每帧按住的方向键/WASD；返回相机是否改变。
    pub fn handle_held(&mut self, camera: &mut Camera, input: HeldNavigation, dt: f32) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        if !input.has_action() {
            if self.key_group_active {
                self.key_group_active = false;
                self.request_group_close(GroupOwner::Keys);
            }
            return false;
        }

        let dt = dt.min(MAX_KEY_FRAME_SECONDS);
        let before = camera.clone();
        if input.turn != 0.0 || input.look_up != 0.0 {
            camera.look(
                input.turn * KEY_YAW_RADIANS_PER_SECOND * dt,
                input.look_up * KEY_PITCH_RADIANS_PER_SECOND * dt,
            );
        }

        if input.has_movement() {
            let speed = self.navigation_scale
                * BASE_SPEED_FACTOR
                * self.move_speed.clamp(0.05, 16.0)
                * if input.fast {
                    FAST_MOVE_MULTIPLIER
                } else {
                    1.0
                };
            // 拆成等长时间的子步：总量仍严格等于 speed * dt，不同帧率的位移一致。
            let substeps = (dt / KEY_SUBSTEP_SECONDS).ceil().max(1.0) as u32;
            let step_dt = dt / substeps as f32;
            let step = speed * step_dt;
            for _ in 0..substeps {
                camera.fly(input.forward * step, input.strafe * step, input.lift * step);
            }
        }

        if *camera != before {
            self.dolly_anchor = None;
            self.wheel_pan_depth = None;
        }
        if !self.key_group_active || self.group_owner != Some(GroupOwner::Keys) {
            self.key_group_active = true;
            self.start_group(GroupOwner::Keys);
        }
        *camera != before
    }

    /// 当前这一帧应交给历史使用的显式分组 ID。
    pub fn history_group(&self) -> Option<u64> {
        self.history_group
    }

    /// 同步完成后询问是否应结束当前组；调用方随后调用 `EditHistory::end_group`。
    pub fn take_group_close(&mut self) -> bool {
        if !self.group_close_pending {
            return false;
        }
        let owner = self.group_owner.take();
        self.history_group = None;
        self.group_close_pending = false;
        if owner == Some(GroupOwner::Wheel) {
            self.wheel_pan_depth = None;
            self.wheel_last_input = None;
        }
        true
    }

    /// 同步前取走「取消整个组」的请求；调用方随后调用 `EditHistory::cancel_group`。
    pub fn take_group_cancel(&mut self) -> bool {
        if !self.group_cancel_pending {
            return false;
        }
        self.group_cancel_pending = false;
        self.history_group = None;
        self.group_owner = None;
        self.group_close_pending = false;
        self.wheel_pan_depth = None;
        self.wheel_last_input = None;
        true
    }

    fn start_group(&mut self, owner: GroupOwner) {
        if self.group_owner == Some(owner) && self.history_group.is_some() {
            // 同一组内的新输入：撤销可能已经挂起的收尾标记，继续累积到当前组。
            self.group_close_pending = false;
            return;
        }
        self.next_group_id = self.next_group_id.wrapping_add(1).max(1);
        self.history_group = Some(self.next_group_id);
        self.group_owner = Some(owner);
        self.group_close_pending = false;
        self.group_cancel_pending = false;
        if owner != GroupOwner::Wheel {
            self.wheel_pan_depth = None;
            self.wheel_last_input = None;
        }
        if owner != GroupOwner::Keys {
            self.key_group_active = false;
        }
    }

    fn request_group_close(&mut self, owner: GroupOwner) {
        if self.group_owner == Some(owner) && self.history_group.is_some() {
            self.group_close_pending = true;
        }
    }

    /// 推拉锚点：若相机自上次之后没被别的动作改过，沿用固定锚点；否则重新取中心命中。
    fn anchor_for(&mut self, scene: &Scene, width: u32, height: u32) -> Vec3 {
        if let Some(saved) = &self.dolly_anchor
            && saved.camera == scene.camera
        {
            return saved.anchor;
        }
        let camera = &scene.camera;
        let anchor = center_hit_point(scene, width, height)
            .unwrap_or_else(|| camera.origin + camera.axes().forward * self.navigation_scale);
        self.dolly_anchor = Some(DollyAnchor {
            camera: camera.clone(),
            anchor,
        });
        anchor
    }
}

/// 画面中心射线到最近表面的距离；无效/太近的命中返回 `None`。
pub fn center_hit_depth(scene: &Scene, width: u32, height: u32) -> Option<f32> {
    center_hit(scene, width, height).map(|(_, depth)| depth)
}

/// 画面中心射线命中的世界点（命中距离 `t` 作为深度）。
pub fn center_hit_point(scene: &Scene, width: u32, height: u32) -> Option<Vec3> {
    center_hit(scene, width, height).map(|(point, _)| point)
}

fn center_hit(scene: &Scene, width: u32, height: u32) -> Option<(Vec3, f32)> {
    let width = width.max(1);
    let height = height.max(1);
    let basis = scene.camera.basis(width, height);
    let ray: Ray = basis.ray(width / 2, height / 2, 0.0, 0.0);
    let hit = intersect_scene(scene, &ray)?;
    if hit.t.is_finite() && hit.t > 0.05 {
        Some((ray.at(hit.t), hit.t))
    } else {
        None
    }
}

/// 场景导航尺度 `S`：优先用初始画面中心的真实命中深度；打空时用有限几何的范围
/// 对角线的 1/4 兜底，再不行退回 1。它与旧的 `|target - origin|` 无关。
fn compute_navigation_scale(scene: &Scene, width: u32, height: u32) -> f32 {
    if let Some(depth) = center_hit_depth(scene, width, height) {
        return depth.max(1.0);
    }

    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    for sphere in &scene.spheres {
        // 房间墙壁常用半径上万的反向巨球，不应把普通球场景的包围盒撑爆。
        if sphere.radius.is_finite() && sphere.radius <= 500.0 && sphere.center.is_finite() {
            let r = Vec3::splat(sphere.radius.abs());
            min = min.min(sphere.center - r);
            max = max.max(sphere.center + r);
            any = true;
        }
    }
    for quad in &scene.quads {
        for corner in [
            quad.origin,
            quad.origin + quad.edge_u,
            quad.origin + quad.edge_v,
            quad.origin + quad.edge_u + quad.edge_v,
        ] {
            if corner.is_finite() {
                min = min.min(corner);
                max = max.max(corner);
                any = true;
            }
        }
    }
    if any {
        let diagonal = (max - min).length();
        if diagonal.is_finite() {
            return (diagonal * 0.25).max(1.0);
        }
    }
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::MAX_PITCH_DEGREES;
    use crate::scene::{Material, Scene, Sphere};
    use std::time::{Duration, Instant};

    fn cornell() -> Scene {
        crate::scene::library::find_builtin("cornell")
            .expect("cornell 应存在")
            .load()
    }

    fn empty_scene() -> Scene {
        Scene::new(
            Camera::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)),
            Vec::new(),
        )
    }

    fn controller_for(scene: &Scene) -> NavigationController {
        NavigationController::new(scene, 960, 720)
    }

    #[test]
    fn modifier_precedence_is_latched_by_kind_selection() {
        assert_eq!(
            GestureKind::from_modifiers(false, false, false),
            GestureKind::Look
        );
        assert_eq!(
            GestureKind::from_modifiers(false, true, false),
            GestureKind::Pan
        );
        assert_eq!(
            GestureKind::from_modifiers(false, false, true),
            GestureKind::Dolly
        );
        assert_eq!(
            GestureKind::from_modifiers(true, true, true),
            GestureKind::Orbit
        );
    }

    #[test]
    fn middle_look_changes_orientation_but_keeps_position_fixed() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        nav.begin_gesture(&scene, GestureKind::Look, 960, 720, 720.0, None)
            .unwrap();
        assert!(nav.apply_drag(&mut scene, 40.0, -20.0));
        assert_eq!(scene.camera.origin, start.origin, "环顾绝不能移动相机位置");
        assert!(scene.camera.axes().forward.x > start.axes().forward.x);
        assert!(scene.camera.axes().forward.y > start.axes().forward.y);
        assert_ne!(scene.camera, start);
    }

    #[test]
    fn quad_cornell_middle_drag_looks_around_instead_of_orbiting_the_room_center() {
        let mut scene = crate::scene::library::find_builtin("quad_cornell")
            .expect("quad_cornell 应存在")
            .load();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        nav.begin_gesture(&scene, GestureKind::Look, 960, 720, 720.0, None)
            .unwrap();
        assert!(nav.apply_drag(&mut scene, 24.0, 0.0));
        assert_eq!(scene.camera.origin, start.origin);
        assert!(scene.camera.axes().forward.x > start.axes().forward.x);
        assert!(nav.orbit_pivot().is_none());
    }

    #[test]
    fn gesture_kind_stays_locked_during_the_whole_drag() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        nav.begin_gesture(&scene, GestureKind::Look, 960, 720, 720.0, None)
            .unwrap();
        nav.apply_drag(&mut scene, 30.0, 0.0);
        // 即使拖动中途改成 Pan，控制器也不读取修饰键，直接继续使用开始时的手势。
        assert_eq!(nav.gesture_kind(), Some(GestureKind::Look));
        assert_eq!(scene.camera.origin, start.origin);
        nav.end_gesture();
    }

    #[test]
    fn pan_uses_one_fixed_scale_for_the_whole_gesture() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        nav.begin_gesture(&scene, GestureKind::Pan, 960, 720, 720.0, None)
            .unwrap();

        assert!(nav.apply_drag(&mut scene, 10.0, 0.0));
        let first_delta = (scene.camera.origin - start.origin).length();
        let first_forward = scene.camera.axes().forward;

        // 把场景几何换掉也不会改变“世界单位/点”的固定比例。
        let mut changed_scene = scene.clone();
        for sphere in &mut changed_scene.spheres {
            if sphere.radius > 500.0 {
                sphere.radius = 20.0;
            }
        }
        changed_scene.quads.clear();
        assert!(nav.apply_drag(&mut changed_scene, 10.0, 0.0));
        let total_delta = (changed_scene.camera.origin - start.origin).length();
        assert!(
            (total_delta - 2.0 * first_delta).abs() < 1.0e-3,
            "两次同样位移应使用同一世界比例：{total_delta} vs {}",
            first_delta * 2.0
        );
        assert!((changed_scene.camera.axes().forward - first_forward).length() < 1.0e-5);
        assert_eq!(
            changed_scene.camera.vertical_fov_degrees(),
            start.vertical_fov_degrees()
        );
    }

    #[test]
    fn explicit_orbit_requires_a_surface_and_cancels_back_to_start() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        // 空场景没有可见表面：不能开始环绕，也不能移动相机。
        let empty = empty_scene();
        let empty_start = empty.camera.clone();
        assert_eq!(
            nav.begin_gesture(
                &empty,
                GestureKind::Orbit,
                960,
                720,
                720.0,
                Some((480, 360))
            ),
            Err(GestureStartError::OrbitNeedsSurface)
        );
        assert_eq!(empty.camera, empty_start);
        assert_eq!(nav.gesture_kind(), None);

        // Cornell 的中心像素命中外壳，开始显式环绕后距离应保持不变。
        nav.begin_gesture(
            &scene,
            GestureKind::Orbit,
            960,
            720,
            720.0,
            Some((480, 360)),
        )
        .expect("中心像素应命中外壳");
        let pivot = nav.orbit_pivot().expect("应有显式支点");
        let distance = (scene.camera.origin - pivot).length();
        assert!(nav.apply_drag(&mut scene, 30.0, -15.0));
        assert!(((scene.camera.origin - pivot).length() - distance).abs() < 1.0e-2);
        assert!(nav.cancel_gesture(&mut scene));
        assert_eq!(scene.camera, start);
        assert_eq!(nav.orbit_pivot(), None);
    }

    #[test]
    fn wheel_dolly_keeps_fov_and_reanchors_after_another_camera_action() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.clone();
        let fov = start.vertical_fov_degrees();
        assert!(nav.dolly_wheel(&mut scene, 0.8, 960, 720));
        assert_ne!(scene.camera.origin, start.origin);
        assert_eq!(
            scene.camera.axes().forward,
            start.axes().forward,
            "推拉不能转动相机"
        );
        assert_eq!(scene.camera.vertical_fov_degrees(), fov);
        assert!(nav.dolly_wheel(&mut scene, 1.25, 960, 720));
        assert!((scene.camera.origin - start.origin).length() < 1.0e-3);
        // 换一个外部相机，下一次推拉必须重新取锚点，而不是沿旧锚点偷跑。
        scene.camera.look(0.2, 0.0);
        nav.observe_camera(&scene.camera);
        assert!(nav.dolly_wheel(&mut scene, 0.9, 960, 720));
    }

    #[test]
    fn scroll_history_group_closes_after_idle() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = Instant::now();
        assert!(nav.dolly_wheel_at(&mut scene, 0.9, 960, 720, start));
        let first_group = nav.history_group().expect("滚轮应有撤销组");
        assert_eq!(nav.history_group(), Some(first_group));
        assert!(nav.dolly_wheel_at(
            &mut scene,
            0.9,
            960,
            720,
            start + Duration::from_millis(200)
        ));
        assert_eq!(nav.history_group(), Some(first_group));
        nav.tick(start + Duration::from_millis(400));
        assert_eq!(nav.history_group(), Some(first_group));
        assert!(!nav.take_group_close());
        nav.tick(start + Duration::from_millis(600));
        assert!(nav.take_group_close(), "空闲超过窗口应结束滚轮撤销组");
        assert_eq!(nav.history_group(), None);
    }

    #[test]
    fn wheel_input_after_an_idle_gap_starts_a_new_group_without_intermediate_ticks() {
        let original = cornell();
        let mut scene = original.clone();
        let mut nav = controller_for(&scene);
        let mut history = crate::history::EditHistory::new(scene.clone());

        assert!(nav.dolly_wheel(&mut scene, 0.9, 960, 720));
        history.track_grouped(&scene, std::time::Instant::now(), nav.history_group());
        let after_first_scroll = scene.camera.clone();

        // 暂停渲染且没有新帧时，tick 不会被调用；墙钟仍应区分两段滚轮。
        std::thread::sleep(Duration::from_millis(400));
        assert!(nav.dolly_wheel(&mut scene, 0.9, 960, 720));
        history.track_grouped(&scene, std::time::Instant::now(), nav.history_group());
        history.end_group();

        let mut undone = scene.clone();
        assert!(history.undo(&mut undone));
        assert_eq!(
            undone.camera, after_first_scroll,
            "空闲超过 0.35 秒后的滚轮必须开启新撤销组，只撤销第二段"
        );
    }

    #[test]
    fn a_new_wheel_event_within_the_idle_window_keeps_the_group_open() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = Instant::now();
        assert!(nav.dolly_wheel_at(&mut scene, 0.9, 960, 720, start));
        let group = nav.history_group();
        assert!(nav.dolly_wheel_at(
            &mut scene,
            0.95,
            960,
            720,
            start + Duration::from_millis(300)
        ));
        assert_eq!(nav.history_group(), group);
        assert!(!nav.take_group_close());
    }

    #[test]
    fn a_new_wheel_event_after_idle_starts_a_new_group() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = Instant::now();
        assert!(nav.dolly_wheel_at(&mut scene, 0.9, 960, 720, start));
        let first_group = nav.history_group();
        assert!(nav.dolly_wheel_at(
            &mut scene,
            0.9,
            960,
            720,
            start + Duration::from_millis(400)
        ));
        let second_group = nav.history_group();
        assert!(first_group.is_some());
        assert!(second_group.is_some());
        assert_ne!(second_group, first_group);
        assert!(!nav.take_group_close());
    }

    #[test]
    fn pan_wheel_after_idle_starts_a_new_group() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = Instant::now();
        assert!(nav.pan_wheel_at(&mut scene, 1.0, 0.0, 960, 720, 720.0, start));
        let first_group = nav.history_group();
        assert!(nav.pan_wheel_at(
            &mut scene,
            0.0,
            1.0,
            960,
            720,
            720.0,
            start + Duration::from_millis(400)
        ));
        let second_group = nav.history_group();
        assert!(first_group.is_some());
        assert!(second_group.is_some());
        assert_ne!(second_group, first_group);
        assert!(!nav.take_group_close());
    }

    #[test]
    fn held_keys_move_the_same_distance_at_different_frame_rates() {
        let base_scene = cornell();
        let input = HeldNavigation {
            forward: 1.0,
            ..HeldNavigation::default()
        };
        let mut results = Vec::new();
        for fps in [30_u32, 60, 144] {
            let mut scene = base_scene.clone();
            let mut nav = controller_for(&scene);
            let start = scene.camera.origin;
            let frames = fps;
            for _ in 0..frames {
                assert!(nav.handle_held(&mut scene.camera, input, 1.0 / fps as f32));
            }
            results.push((scene.camera.origin - start).length());
            nav.end_gesture();
        }
        for pair in results.windows(2) {
            assert!(
                (pair[0] - pair[1]).abs() < 1.0e-3,
                "30/60/144 FPS 一秒位移应一致：{results:?}"
            );
        }
        let expected = {
            let scene = base_scene.clone();
            let nav = controller_for(&scene);
            nav.navigation_scale() * BASE_SPEED_FACTOR
        };
        assert!((results[0] - expected).abs() < 1.0e-3);
    }

    #[test]
    fn shift_and_speed_multiplier_scale_held_movement() {
        let base_scene = cornell();
        let input = HeldNavigation {
            forward: 1.0,
            fast: false,
            ..HeldNavigation::default()
        };
        let mut scene = base_scene.clone();
        let mut nav = controller_for(&scene);
        let start = scene.camera.origin;
        nav.handle_held(&mut scene.camera, input, 0.5);
        let normal = (scene.camera.origin - start).length();

        let mut fast_scene = base_scene.clone();
        let mut fast_nav = controller_for(&fast_scene);
        let fast_start = fast_scene.camera.origin;
        fast_nav.handle_held(
            &mut fast_scene.camera,
            HeldNavigation {
                fast: true,
                ..input
            },
            0.5,
        );
        let fast = (fast_scene.camera.origin - fast_start).length();
        assert!((fast - normal * FAST_MOVE_MULTIPLIER).abs() < 1.0e-3);

        let mut slow_scene = base_scene.clone();
        let mut slow_nav = controller_for(&slow_scene);
        slow_nav.move_speed = 2.0;
        let slow_start = slow_scene.camera.origin;
        slow_nav.handle_held(&mut slow_scene.camera, input, 0.5);
        let doubled = (slow_scene.camera.origin - slow_start).length();
        assert!((doubled - normal * 2.0).abs() < 1.0e-3);
    }

    #[test]
    fn arrows_look_in_place_and_respect_pitch_limit() {
        let mut scene = cornell();
        let mut nav = controller_for(&scene);
        let start = scene.camera.origin;
        for _ in 0..600 {
            nav.handle_held(
                &mut scene.camera,
                HeldNavigation {
                    look_up: 1.0,
                    ..HeldNavigation::default()
                },
                0.1,
            );
        }
        assert_eq!(scene.camera.origin, start);
        assert!((scene.camera.pitch_degrees() - MAX_PITCH_DEGREES).abs() < 1.0e-3);
        nav.handle_held(
            &mut scene.camera,
            HeldNavigation {
                turn: 1.0,
                ..HeldNavigation::default()
            },
            0.1,
        );
        assert_eq!(scene.camera.origin, start);
    }

    #[test]
    fn navigation_scale_comes_from_the_center_hit_not_the_old_target() {
        let scene = cornell();
        let nav = controller_for(&scene);
        let depth = center_hit_depth(&scene, 960, 720).expect("中心应命中");
        assert!(depth > 100.0, "旧 target 只有 1 单位，导航尺度应取真实命中");
        assert!((nav.navigation_scale() - depth).abs() < 1.0e-4);

        let empty = empty_scene();
        let empty_nav = controller_for(&empty);
        assert_eq!(empty_nav.navigation_scale(), 1.0);
    }

    #[test]
    fn orbit_pivot_is_a_real_surface_point_not_a_direction_anchor() {
        let mut scene = Scene::new(
            Camera::new(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO),
            vec![Sphere::new(
                Vec3::ZERO,
                1.0,
                Vec3::new(1.0, 1.0, 1.0),
                Material::Diffuse,
            )],
        );
        let mut nav = controller_for(&scene);
        nav.begin_gesture(
            &scene,
            GestureKind::Orbit,
            960,
            720,
            720.0,
            Some((480, 360)),
        )
        .unwrap();
        let pivot = nav.orbit_pivot().unwrap();
        // 从 z=5 沿 -Z 看原点半径 1 的球，中心命中应在 z=1 附近。
        assert!((pivot.z - 1.0).abs() < 0.02, "pivot={pivot:?}");
        assert!(nav.apply_drag(&mut scene, 20.0, 0.0));
        assert!(nav.orbit_pivot().is_some());
    }
}
