//! 场景编辑的撤销 / 重做历史。
//!
//! 这里采用最直白、也最适合教学演示的「快照式」历史：
//! 每次场景（相机、球体等）发生变化时，把**修改前**的整份 [`Scene`] 克隆一份压栈。
//!
//! - 场景最多几千个球，单份快照只有几十 KB，压 64 份也才几 MB，完全不必上复杂的增量 diff；
//! - 撤销 / 重做只是交换两份快照，逻辑简单且不容易出 bug；
//! - 拖动滑条时会连续产生很多小改动：450ms 内的连续改动会被**合并成一步**，
//!   这样一次拖动只需按一次 Ctrl+Z 就能退回原状。

use std::time::{Duration, Instant};

use crate::scene::Scene;

/// 最多保存多少步可撤销历史。
const MAX_UNDO_STEPS: usize = 64;
/// 两次改动间隔小于此值且中间没有撤销/重做时，视为同一次连续编辑。
const COALESCE_WINDOW: Duration = Duration::from_millis(450);

/// 快照式撤销栈。`snapshot` 始终保存「上一帧确认过的场景」。
pub struct EditHistory {
    undo: Vec<Scene>,
    redo: Vec<Scene>,
    snapshot: Scene,
    last_change: Option<Instant>,
}

impl EditHistory {
    /// 以当前场景为起点建立历史；此时撤销与重做都为空。
    pub fn new(current: Scene) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            snapshot: current,
            last_change: None,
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

    /// 撤销一步：把 `current` 换成上一个快照，并把被替换的状态压入重做栈。
    pub fn undo(&mut self, current: &mut Scene) -> bool {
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
    }

    /// 是否还有可重做的步骤。
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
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
}
