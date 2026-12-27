//! 场景编辑的撤销 / 重做历史。
//!
//! 这里采用最直白、也最适合教学演示的「快照式」历史：
//! 每次场景（相机、球体等）发生变化时，把**修改前**的整份 [`Scene`] 克隆一份压栈。
//!
//! - 场景最多几千个球，单份快照只有几十 KB，压 64 份也才几 MB，完全不必上复杂的增量 diff；
//! - 撤销 / 重做只是交换两份快照，逻辑简单且不容易出 bug；
//! - 拖动滑条时会连续产生很多小改动：相邻两次修改的间隔小于 450ms 会被**合并成一步**
//!   （总时长不限），这样一次连续拖动只需按一次 Ctrl+Z 就能退回原状。
//! - 鼠标拖拽相机、连续滚轮、按住键移动另有显式分组：整段手势只产生一步撤销；
//!   中途右键取消时整组丢弃，不碰撤销/重做栈。
//! - 切换分组、回到普通 `track`、撤销/重做都会先结束当前显式分组；结束时有改动才会
//!   压入一步撤销并清空重做栈。

use std::time::{Duration, Instant};

use crate::scene::Scene;

/// 最多保存多少步可撤销历史。
const MAX_UNDO_STEPS: usize = 64;
/// 两次改动间隔小于此值且中间没有撤销/重做时，视为同一次连续编辑。
const COALESCE_WINDOW: Duration = Duration::from_millis(450);

/// 快照式撤销栈。`snapshot` 始终保存「最近一次确认过的场景」。
pub struct EditHistory {
    undo: Vec<Scene>,
    redo: Vec<Scene>,
    snapshot: Scene,
    last_change: Option<Instant>,
    /// 显式编辑分组（如一次相机拖动）；期间只确认当前状态，结束才压入一步撤销。
    group: Option<ActiveGroup>,
}

struct ActiveGroup {
    id: u64,
    before: Scene,
}

impl EditHistory {
    /// 以当前场景为起点建立历史；此时撤销与重做都为空。
    pub fn new(current: Scene) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            snapshot: current,
            last_change: None,
            group: None,
        }
    }

    /// 加载了新场景（切换场景、打开文件）时清空全部历史。
    pub fn reset(&mut self, current: Scene) {
        *self = Self::new(current);
    }

    /// 每帧调用：如果 `current` 与上次确认的快照不同，就把旧快照记入撤销栈。
    ///
    /// 返回 `true` 表示场景确实发生了变化（调用方需要刷新 GPU 资源）。
    /// 若距离上次变化不足 `COALESCE_WINDOW`（450ms），则合并到同一段连续编辑里，
    /// 只更新快照而不再压入新的撤销步骤。
    pub fn track(&mut self, current: &Scene, now: Instant) -> bool {
        self.track_grouped(current, now, None)
    }

    /// 与 [`Self::track`] 相同，但可以携带一个显式手势分组 ID。
    ///
    /// 同一 `group` 内的变化不会每次立刻压栈，而是在该组结束时合成一步撤销。组会在
    /// [`Self::end_group`]、切换到另一个 `group`、回到普通 `track`、[`Self::undo`] /
    /// [`Self::redo`] 时收尾；收尾时若有变化会清空重做栈并把合并窗口归零。组进行中
    /// 仍返回 `true` 让调用方刷新 GPU；此时 `can_redo()` 暂时为 `false`。取消手势走
    /// [`Self::cancel_group`]。
    pub fn track_grouped(&mut self, current: &Scene, now: Instant, group: Option<u64>) -> bool {
        if let Some(id) = group {
            if self.group.as_ref().is_some_and(|active| active.id != id) {
                self.finish_group();
            }
            if self.group.is_none() {
                self.group = Some(ActiveGroup {
                    id,
                    before: self.snapshot.clone(),
                });
            }
            if *current == self.snapshot {
                return false;
            }
            self.snapshot = current.clone();
            return true;
        }

        // 手势结束后若调用方还晚了一帧才切回普通编辑，先把旧组收尾。
        self.finish_group();
        if *current == self.snapshot {
            return false;
        }

        let merge_into_previous = self
            .last_change
            .is_some_and(|last| now.saturating_duration_since(last) < COALESCE_WINDOW);

        if !merge_into_previous {
            self.undo.push(self.snapshot.clone());
            if self.undo.len() > MAX_UNDO_STEPS {
                // 丢最旧的一步。栈最多 64 项，remove(0) 的开销可以忽略。
                self.undo.remove(0);
            }
        }
        // 新的一次编辑会让「重做」失效——这是所有编辑器都遵守的直觉。
        self.redo.clear();
        self.snapshot = current.clone();
        self.last_change = Some(now);
        true
    }

    /// 结束当前显式分组：若组内确实发生修改，把组前快照压成一步撤销、清空重做栈，
    /// 并重置连续编辑的合并窗口。
    pub fn end_group(&mut self) {
        self.finish_group();
    }

    /// 取消当前显式分组：丢弃组内修改对应的撤销步骤，并把 `snapshot` 对齐到当前场景。
    ///
    /// 本方法**不恢复** `Scene`，也不清空撤销 / 重做栈；调用方必须先自行把相机/场景恢复到
    /// 组前状态，再把恢复后的 `current` 传进来（例如 `NavigationController::cancel_gesture`
    /// 负责恢复相机）。返回此前是否已经确认过组内修改，调用方据此决定是否重新上传 GPU。
    /// 返回后 `snapshot` 等于 `current`，并重置连续编辑窗口，下一次 `track` 不会把恢复
    /// 动作误记成新编辑。
    pub fn cancel_group(&mut self, current: &Scene) -> bool {
        let Some(group) = self.group.take() else {
            return false;
        };
        let had_tracked_changes = self.snapshot != group.before;
        self.snapshot = current.clone();
        self.last_change = None;
        had_tracked_changes
    }

    fn finish_group(&mut self) {
        let Some(group) = self.group.take() else {
            return;
        };
        if self.snapshot == group.before {
            return;
        }
        self.undo.push(group.before);
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        // 组与紧随其后的普通编辑不能因为间隔短而被合并。
        self.last_change = None;
    }

    /// 撤销一步：把 `current` 换成上一个快照，并把被替换的状态压入重做栈。
    pub fn undo(&mut self, current: &mut Scene) -> bool {
        self.finish_group();
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        let replaced = std::mem::replace(current, previous);
        self.redo.push(replaced);
        self.snapshot = current.clone();
        // 撤销之后立刻开始的新编辑不应并入撤销前的连续编辑窗口。
        self.last_change = None;
        true
    }

    /// 重做一步（撤销的逆操作）。
    pub fn redo(&mut self, current: &mut Scene) -> bool {
        self.finish_group();
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let replaced = std::mem::replace(current, next);
        self.undo.push(replaced);
        self.snapshot = current.clone();
        self.last_change = None;
        true
    }

    /// 是否还有可撤销的步骤。
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
            || self
                .group
                .as_ref()
                .is_some_and(|group| self.snapshot != group.before)
    }

    /// 是否还有可重做的步骤。
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
            && !self
                .group
                .as_ref()
                .is_some_and(|group| self.snapshot != group.before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::default_scene;

    fn fresh_scene() -> Scene {
        default_scene().load()
    }

    fn edit_radius(scene: &mut Scene, radius: f32) {
        scene.spheres[0].radius = radius;
    }

    #[test]
    fn undo_and_redo_restore_whole_scene_snapshots() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let now = Instant::now();

        edit_radius(&mut scene, 123.0);
        assert!(history.track(&scene, now));
        assert!(history.can_undo());
        assert!(!history.can_redo());

        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, original, "撤销应恢复修改前的整份场景");
        assert!(history.can_redo());
        assert!(!history.can_undo());

        assert!(history.redo(&mut working));
        assert_eq!(working, scene, "重做应回到修改后的场景");
    }

    #[test]
    fn unchanged_scene_does_not_create_history() {
        let scene = fresh_scene();
        let mut history = EditHistory::new(scene.clone());
        assert!(!history.track(&scene, Instant::now()));
        assert!(!history.can_undo());
    }

    #[test]
    fn rapid_changes_inside_the_window_coalesce_into_one_step() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let t0 = Instant::now();

        for (step, radius) in [11.0_f32, 12.0, 13.0, 14.0].into_iter().enumerate() {
            edit_radius(&mut scene, radius);
            assert!(history.track(&scene, t0 + Duration::from_millis(60 * step as u64)));
        }

        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, original, "一次连续拖动应被合并为一步，回到拖动前");
        assert!(!history.can_undo());
        assert!(history.can_redo());
    }

    #[test]
    fn changes_outside_the_window_create_separate_steps() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let t0 = Instant::now();

        edit_radius(&mut scene, 11.0);
        history.track(&scene, t0);
        let after_first = scene.clone();

        edit_radius(&mut scene, 22.0);
        history.track(&scene, t0 + Duration::from_millis(600));

        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, after_first);
        assert!(history.undo(&mut working));
        assert_eq!(working, original);
    }

    #[test]
    fn editing_after_undo_drops_the_redo_branch() {
        let mut scene = fresh_scene();
        let mut history = EditHistory::new(scene.clone());
        let now = Instant::now();

        edit_radius(&mut scene, 2.0);
        history.track(&scene, now);
        let mut working = scene.clone();
        history.undo(&mut working);
        assert!(history.can_redo());

        // 撤销后立刻编辑：这是一条新的分支，旧的重做记录应失效。
        edit_radius(&mut working, 3.0);
        history.track(&working, now + Duration::from_millis(10));
        assert!(!history.can_redo());
        assert!(history.can_undo());
    }

    #[test]
    fn reset_clears_both_stacks() {
        let mut scene = fresh_scene();
        let mut history = EditHistory::new(scene.clone());
        edit_radius(&mut scene, 2.0);
        history.track(&scene, Instant::now());
        history.reset(scene.clone());
        assert!(!history.can_undo());
        assert!(!history.can_redo());
        assert!(!history.track(&scene, Instant::now()));
    }

    #[test]
    fn undo_stack_is_bounded() {
        let mut scene = fresh_scene();
        let mut history = EditHistory::new(scene.clone());
        let t0 = Instant::now();
        for step in 0..100 {
            edit_radius(&mut scene, step as f32 + 1.0);
            history.track(&scene, t0 + Duration::from_secs(step + 1));
        }
        let mut working = scene;
        let mut steps = 0;
        while history.undo(&mut working) {
            steps += 1;
        }
        assert!(steps <= MAX_UNDO_STEPS);
        assert_eq!(steps, MAX_UNDO_STEPS);
    }

    #[test]
    fn explicit_group_coalesces_a_long_gesture_into_one_undo_step() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let t0 = Instant::now();

        for (step, radius) in [11.0_f32, 12.0, 13.0, 14.0].into_iter().enumerate() {
            edit_radius(&mut scene, radius);
            assert!(history.track_grouped(&scene, t0 + Duration::from_secs(step as u64), Some(7),));
            assert!(
                !history.can_redo(),
                "组内进行中暂时保留旧 redo，但 UI 不应显示可重做"
            );
        }
        history.end_group();
        assert!(history.can_undo());

        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, original, "整段手势应只撤销一次回到起点");
        assert!(!history.can_undo());
    }

    #[test]
    fn cancelling_a_group_restores_nothing_and_keeps_existing_history() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let t0 = Instant::now();

        edit_radius(&mut scene, 2.0);
        history.track(&scene, t0);
        let after_first = scene.clone();
        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, original);
        assert!(history.can_redo());
        let undo_len = history.undo.len();
        let redo_len = history.redo.len();

        // 开始一组新手势，然后恢复到手势前。
        edit_radius(&mut working, 9.0);
        assert!(history.track_grouped(&working, t0 + Duration::from_secs(10), Some(11),));
        // 手势前状态是撤销后的 original；取消应回到 original。
        let restored = original.clone();
        assert!(history.cancel_group(&restored));
        assert_eq!(history.undo.len(), undo_len);
        assert_eq!(history.redo.len(), redo_len);
        assert_eq!(history.snapshot, restored);
        assert!(!history.track(&restored, t0 + Duration::from_secs(11)));

        // 重做分支还在，可继续重做到第一次修改。
        let mut redo_working = restored;
        assert!(history.redo(&mut redo_working));
        assert_eq!(redo_working, after_first);
    }

    #[test]
    fn empty_group_creates_no_history_entry() {
        let scene = fresh_scene();
        let mut history = EditHistory::new(scene.clone());
        let now = Instant::now();
        assert!(!history.track_grouped(&scene, now, Some(1)));
        history.end_group();
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn undo_during_an_active_group_undoes_the_whole_gesture() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let now = Instant::now();
        edit_radius(&mut scene, 5.0);
        history.track_grouped(&scene, now, Some(3));
        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, original);
        assert!(history.can_redo());
    }

    #[test]
    fn edit_after_a_group_is_not_merged_into_it() {
        let original = fresh_scene();
        let mut scene = original.clone();
        let mut history = EditHistory::new(scene.clone());
        let now = Instant::now();

        edit_radius(&mut scene, 3.0);
        history.track_grouped(&scene, now, Some(4));
        history.end_group();
        let after_group = scene.clone();

        edit_radius(&mut scene, 4.0);
        assert!(history.track(&scene, now + Duration::from_millis(10)));

        let mut working = scene.clone();
        assert!(history.undo(&mut working));
        assert_eq!(working, after_group);
        assert!(history.undo(&mut working));
        assert_eq!(working, original);
    }
}
