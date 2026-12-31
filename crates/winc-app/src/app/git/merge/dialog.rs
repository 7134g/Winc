//! 合并冲突对话框：合并说明条打开的冲突文件列表，以及双击文件后的三路合并视图。
//!
//! 列表显示当前分支与合并进来的分支、每个冲突文件的「当前」「对方」两列，可直接接受一侧、
//! 自动解决简单冲突、手动打开三路合并，或解决完成后接受并完成合并。三路合并视图的三栏分别是
//! 当前版本、合并结果和对方版本，可逐段采用左侧或右侧、应用非冲突更改，并把结果写回文件；
//! 解决后没有冲突标记时同时暂存文件，将冲突标记为已解决。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use cpui_render::Rect;
use ropey::Rope;
use winc_editor::format::Cancel;
use winc_editor::git::merge::{
    Conflict, Pick, SideAlign, find_conflicts, resolve_conflict_text, resolve_simple_conflicts,
};
use winc_editor::git::{Head, Operation};
use winc_i18n::t;
use winit::event::KeyEvent;
use winit::event::MouseScrollDelta;
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::app::{Focus, Hover};

/// 冲突列表里一行的高度（逻辑像素）；绘制时行按它排列。
pub(crate) const CONFLICT_ROW_H: f32 = 32.0;

/// 对话框里可点击的部分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogHit {
    /// 关闭对话框，或从三路合并返回冲突列表。
    Close,
    /// 自动解决所有文件中的简单冲突。
    ResolveAllSimple,
    /// 冲突都已解决时完成合并（提交）。
    AcceptAndFinish,
    /// 用手动三路合并解决选中的文件。
    ResolveManually,
    /// 冲突列表中的一个文件行。
    FileRow(PathBuf),
    /// 接受文件在某一侧的内容。
    AcceptSide(PathBuf, Pick),
    /// 三路合并中应用不冲突的更改。
    ApplyNonConflicting,
    /// 三路合并中把结果写回文件。
    ApplyChanges,
    /// 接受当前选中的冲突的一侧。
    AcceptConflict(Pick),
    /// 三路合并结果中的一段冲突。
    Conflict(usize),
}

/// 对话框当前显示的内容。
pub(crate) enum DialogMode {
    /// 冲突文件列表。
    List(ConflictList),
    /// 一个文件的三路合并。
    Revisions(Box<Revisions>),
}

/// 冲突文件列表的状态。
#[derive(Debug, Default)]
pub(crate) struct ConflictList {
    /// 选中的文件路径。
    pub(crate) selected: Option<PathBuf>,
}

/// 一个文件的三路合并状态。
pub(crate) struct Revisions {
    /// 要解决的文件（绝对路径）。
    pub(crate) path: PathBuf,
    /// 是否还在后台读取内容。
    pub(crate) loading: bool,
    /// 读取失败的原因。
    pub(crate) error: Option<String>,
    /// 当前一侧的完整版本。
    pub(crate) ours: Rope,
    /// 对方一侧的完整版本。
    pub(crate) theirs: Rope,
    /// 合并结果：初始为工作区文件（含冲突标记），接受一侧后替换对应冲突。
    pub(crate) result: Rope,
    /// 结果中当前的各段冲突。
    pub(crate) conflicts: Vec<Conflict>,
    /// 两侧与结果的行对应关系，用来滚动时对齐两侧并标出冲突所在的行。
    pub(crate) aligned: Option<[SideAlign; 2]>,
    /// 当前选中的冲突下标。
    pub(crate) selected: Option<usize>,
    /// 对齐计算的序号：结果变化后递增，只采用最新一次后台计算的结果。
    align_seq: u64,
}

/// 后台读取完的一个文件的三份文本与预先算好的对齐。
pub(super) struct DialogTexts {
    /// 当前一侧（暂存阶段 `:2`）的文本。
    ours: String,
    /// 对方一侧（暂存阶段 `:3`）的文本。
    theirs: String,
    /// 工作区文件中的文本（含冲突标记），或编辑器里未保存的内容。
    result: String,
    /// 结果中的冲突。
    conflicts: Vec<Conflict>,
    /// 两侧与结果的行对应关系。
    aligned: [SideAlign; 2],
}

/// 后台读取三路合并内容的结果。
pub(super) struct DialogLoaded {
    /// 哪个文件。
    path: PathBuf,
    /// 读到的文本；失败时为原因。
    texts: Result<DialogTexts, String>,
}

/// 后台计算完成的三路对齐。
pub(super) struct DialogAligned {
    /// 哪个文件。
    path: PathBuf,
    /// 对应 [`Revisions::align_seq`] 的序号。
    seq: u64,
    /// 两侧与结果的行对应关系。
    aligned: [SideAlign; 2],
}

/// 打开着的冲突解决对话框。
pub(crate) struct ConflictDialog {
    /// 当前显示冲突列表还是三路合并。
    pub(crate) mode: DialogMode,
    /// 两侧的名字：当前分支、合并进来的分支或提交。
    pub(crate) sides: [String; 2],
    /// 进行中的 Git 操作。
    pub(crate) operation: Option<Operation>,
    /// 鼠标悬停的可点击部分。
    pub(crate) hover: Option<DialogHit>,
    /// 本帧各可点击部分及其范围，由绘制填入。
    pub(crate) hits: Vec<(Rect, DialogHit)>,
    /// 卡片范围，由绘制填入。
    pub(crate) card: Rect,
    /// 列表或三路合并正文的滚动位置（逻辑像素）。
    pub(crate) scroll: f32,
    /// 当前内容能滚动的最大距离，由绘制填入。
    pub(crate) max_scroll: f32,
    /// 滚动区域的范围，由绘制填入。
    pub(crate) scroll_area: Rect,
    /// 最近一次操作失败的原因，显示在底栏左侧。
    pub(crate) error: Option<String>,
    /// 打开对话框前的焦点，关闭后归还。
    back: Focus,
}

impl ConflictDialog {
    /// 返回窗口坐标 `(x, y)` 处的可点击部分；后绘制的部分优先。
    pub(crate) fn hit_at(&self, x: f32, y: f32) -> Option<DialogHit> {
        (self.hits.iter().rev())
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, hit)| hit.clone())
    }
}

/// 计算两侧与结果的行对应关系；比较整个文件，在后台线程调用。
fn aligned_for(result: &Rope, conflicts: &[Conflict], ours: &str, theirs: &str) -> [SideAlign; 2] {
    [
        SideAlign::new(result, conflicts, ours, Pick::Ours, false),
        SideAlign::new(result, conflicts, theirs, Pick::Theirs, false),
    ]
}

impl Revisions {
    /// 创建正在读取内容的合并状态。
    fn new(path: PathBuf) -> Self {
        Revisions {
            path,
            loading: true,
            error: None,
            ours: Rope::new(),
            theirs: Rope::new(),
            result: Rope::new(),
            conflicts: Vec::new(),
            aligned: None,
            selected: None,
            align_seq: 0,
        }
    }

    /// 填入后台读到的三份文本和预先算好的冲突与对齐。
    fn set_texts(&mut self, texts: DialogTexts) {
        self.loading = false;
        self.error = None;
        self.ours = Rope::from_str(&texts.ours);
        self.theirs = Rope::from_str(&texts.theirs);
        self.result = Rope::from_str(&texts.result);
        self.conflicts = texts.conflicts;
        self.aligned = Some(texts.aligned);
        self.selected = (!self.conflicts.is_empty()).then_some(0);
        self.align_seq = 0;
    }

    /// 把第 `index` 段冲突换成 `pick` 一侧的内容，并更新剩下的冲突；返回结果是否改变。
    fn accept(&mut self, index: usize, pick: Pick) -> bool {
        let Some(text) = resolve_conflict_text(&self.result.to_string(), index, pick) else {
            return false;
        };
        self.result = Rope::from_str(&text);
        self.conflicts = find_conflicts(&self.result);
        self.selected =
            (!self.conflicts.is_empty()).then(|| index.min(self.conflicts.len().saturating_sub(1)));
        self.aligned = None;
        self.align_seq += 1;
        true
    }

    /// 自动解决结果中的简单冲突，返回解决的段数。
    fn apply_simple(&mut self) -> usize {
        let (text, count) = resolve_simple_conflicts(&self.result.to_string());
        if count > 0 {
            self.result = Rope::from_str(&text);
            self.conflicts = find_conflicts(&self.result);
            self.selected = self
                .selected
                .map(|i| i.min(self.conflicts.len().saturating_sub(1)))
                .filter(|_| !self.conflicts.is_empty())
                .or_else(|| (!self.conflicts.is_empty()).then_some(0));
            self.aligned = None;
            self.align_seq += 1;
        }
        count
    }

    /// 选中上一段或下一段冲突，到头时循环。
    fn select_relative(&mut self, forward: bool) {
        if self.conflicts.is_empty() {
            self.selected = None;
            return;
        }
        let count = self.conflicts.len();
        let current = self.selected.unwrap_or(0).min(count - 1);
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        self.selected = Some(next);
    }
}

impl App {
    /// 打开冲突解决对话框（从合并说明条打开），列出当前仓库的冲突文件。
    pub(in crate::app) fn open_conflict_dialog(&mut self) {
        let Some((operation, selected)) = self.git.status.as_ref().and_then(|status| {
            let operation = status.operation?;
            let selected = status
                .entries
                .iter()
                .find(|entry| entry.conflicted())
                .map(|entry| entry.path.clone());
            Some((operation, selected))
        }) else {
            return;
        };
        if self.overlays.picker.open {
            self.close_picker();
        }
        if self.bars.goto_input.is_some() {
            self.close_prompt();
        }
        self.finish_name_input();
        self.close_settings();
        self.overlays.context_menu = None;
        self.overlays.menu_button = None;
        let sides = self.merge_dialog_sides();
        let back = match self.focus {
            focus @ (Focus::Editor | Focus::Tree | Focus::CommitList | Focus::Terminal) => focus,
            _ => Focus::Editor,
        };
        self.overlays.merge_dialog = Some(ConflictDialog {
            mode: DialogMode::List(ConflictList { selected }),
            sides,
            operation: Some(operation),
            hover: None,
            hits: Vec::new(),
            card: Rect::default(),
            scroll: 0.0,
            max_scroll: 0.0,
            scroll_area: Rect::default(),
            error: None,
            back,
        });
        self.set_focus(Focus::Dialog);
        self.set_hover(Hover::None);
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 关闭冲突解决对话框并恢复焦点。
    pub(crate) fn close_merge_dialog(&mut self) {
        let Some(dialog) = self.overlays.merge_dialog.take() else {
            return;
        };
        if self.focus == Focus::Dialog {
            self.set_focus(dialog.back);
        }
        self.refresh_pointer_hover();
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 从三路合并视图返回冲突文件列表。
    pub(crate) fn close_merge_revisions(&mut self) {
        let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
            return;
        };
        let DialogMode::Revisions(rev) = &dialog.mode else {
            return;
        };
        let path = rev.path.clone();
        dialog.mode = DialogMode::List(ConflictList {
            selected: Some(path),
        });
        dialog.scroll = 0.0;
        dialog.max_scroll = 0.0;
        dialog.hover = None;
        dialog.hits.clear();
        dialog.error = None;
        self.request_redraw();
    }

    /// 当前是否正在显示三路合并视图。
    pub(crate) fn merge_revisions_open(&self) -> bool {
        matches!(
            self.overlays.merge_dialog.as_ref().map(|d| &d.mode),
            Some(DialogMode::Revisions(_))
        )
    }

    /// 当前仓库中状态为冲突的文件。
    fn merge_dialog_paths(&self) -> Vec<PathBuf> {
        self.git
            .status
            .iter()
            .flat_map(|status| status.entries.iter())
            .filter(|entry| entry.conflicted())
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// 冲突列表当前选中的文件；选中项已不在冲突列表中时改为第一个冲突文件。
    fn merge_dialog_selected(&mut self) -> Option<PathBuf> {
        let paths = self.merge_dialog_paths();
        let dialog = self.overlays.merge_dialog.as_mut()?;
        let DialogMode::List(list) = &mut dialog.mode else {
            return None;
        };
        if !list
            .selected
            .as_ref()
            .is_some_and(|path| paths.contains(path))
        {
            list.selected = paths.first().cloned();
        }
        list.selected.clone()
    }

    /// 两侧的名字：当前分支和合并进来的分支（或提交）。
    fn merge_dialog_sides(&self) -> [String; 2] {
        let ours = match self.git.status.as_ref().and_then(|s| s.head.as_ref()) {
            Some(Head::Branch(name)) => name.clone(),
            _ => self
                .git
                .branches
                .iter()
                .find(|branch| branch.current && !branch.remote)
                .map(|branch| branch.name.clone())
                .unwrap_or_else(|| "HEAD".to_owned()),
        };
        let theirs = self
            .git
            .root
            .as_deref()
            .and_then(|root| self.git.tool.get()?.merge_message(root))
            .and_then(|message| parse_merge_source(&message))
            .unwrap_or_default();
        [ours, theirs]
    }

    /// 处理冲突对话框中的点击。
    pub(crate) fn click_merge_dialog(&mut self, x: f32, y: f32) {
        let Some(hit) = self
            .overlays
            .merge_dialog
            .as_ref()
            .and_then(|dialog| dialog.hit_at(x, y))
        else {
            return;
        };
        if let DialogHit::FileRow(path) = hit {
            let double = self.click_count(x, y) >= 2;
            if let Some(dialog) = self.overlays.merge_dialog.as_mut()
                && let DialogMode::List(list) = &mut dialog.mode
            {
                list.selected = Some(path.clone());
            }
            if double {
                self.open_merge_revisions(path);
            } else {
                self.request_redraw();
            }
        } else {
            self.press_merge_dialog_hit(hit);
        }
        self.update_cursor_icon();
    }

    /// 在对话框底栏显示操作失败的原因；对话框未打开时不做任何事。
    pub(in crate::app) fn set_merge_dialog_error(&mut self, message: String) {
        if let Some(dialog) = self.overlays.merge_dialog.as_mut() {
            dialog.error = Some(message);
            self.request_redraw();
        }
    }

    /// 执行单击冲突对话框中的 `hit`。
    pub(in crate::app) fn press_merge_dialog_hit(&mut self, hit: DialogHit) {
        if let Some(dialog) = self.overlays.merge_dialog.as_mut() {
            dialog.error = None;
        }
        match hit {
            DialogHit::Close => {
                if self.merge_revisions_open() {
                    self.close_merge_revisions();
                } else {
                    self.close_merge_dialog();
                }
            }
            DialogHit::ResolveAllSimple => self.resolve_all_simple_conflicts(),
            DialogHit::AcceptAndFinish => {
                if self.merge_dialog_can_finish() {
                    self.close_merge_dialog();
                    self.git_commit();
                }
            }
            DialogHit::ResolveManually => {
                if let Some(path) = self.merge_dialog_selected() {
                    self.open_merge_revisions(path);
                }
            }
            DialogHit::FileRow(path) => {
                if let Some(dialog) = self.overlays.merge_dialog.as_mut()
                    && let DialogMode::List(list) = &mut dialog.mode
                {
                    list.selected = Some(path);
                }
                self.request_redraw();
            }
            DialogHit::AcceptSide(path, pick) => self.accept_merge_side(path, pick),
            DialogHit::ApplyNonConflicting => self.apply_non_conflicting_changes(),
            DialogHit::ApplyChanges => self.apply_revisions_from_dialog(),
            DialogHit::AcceptConflict(pick) => self.accept_selected_conflict(pick),
            DialogHit::Conflict(index) => self.select_conflict(index),
        }
        self.update_cursor_icon();
    }

    /// 冲突都已解决并且还在合并、变基等操作中时，允许「接受并完成」。
    fn merge_dialog_can_finish(&self) -> bool {
        self.git.status.as_ref().is_some_and(|status| {
            status.operation.is_some() && status.entries.iter().all(|entry| !entry.conflicted())
        })
    }

    /// 接受第 `index` 段冲突的一侧并选中下一段。
    fn accept_selected_conflict(&mut self, pick: Pick) {
        let index = self
            .overlays
            .merge_dialog
            .as_ref()
            .and_then(|dialog| match &dialog.mode {
                DialogMode::Revisions(rev) => rev.selected,
                DialogMode::List(_) => None,
            });
        let Some(index) = index else {
            return;
        };
        let (next, changed) = {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            let DialogMode::Revisions(rev) = &mut dialog.mode else {
                return;
            };
            let changed = rev.accept(index, pick);
            (rev.selected, changed)
        };
        if changed {
            self.request_dialog_align();
        }
        if let Some(next) = next {
            self.ensure_conflict_visible(next);
        }
        self.request_redraw();
    }

    /// 选中三路合并结果中的第 `index` 段冲突。
    fn select_conflict(&mut self, index: usize) {
        let selected = {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            let DialogMode::Revisions(rev) = &mut dialog.mode else {
                return;
            };
            if index < rev.conflicts.len() {
                rev.selected = Some(index);
                true
            } else {
                false
            }
        };
        if selected {
            self.ensure_conflict_visible(index);
            self.request_redraw();
        }
    }

    /// 滚动三路合并的结果，使选中的冲突可见。
    fn ensure_conflict_visible(&mut self, index: usize) {
        let lh = self.fonts.line_height;
        let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
            return;
        };
        let area = dialog.scroll_area;
        let DialogMode::Revisions(rev) = &mut dialog.mode else {
            return;
        };
        let Some(conflict) = rev.conflicts.get(index) else {
            return;
        };
        if area.h <= 0.0 {
            return;
        }
        let top = conflict.start as f32 * lh;
        let bottom = (conflict.end + 1) as f32 * lh;
        if top < dialog.scroll {
            dialog.scroll = top;
        } else if bottom > dialog.scroll + area.h {
            dialog.scroll = if bottom - top > area.h {
                top
            } else {
                bottom - area.h
            };
        }
        dialog.scroll = dialog.scroll.clamp(0.0, dialog.max_scroll.max(0.0));
        self.request_redraw();
    }

    /// 滚动冲突列表，使第 `index` 行可见。
    fn ensure_list_row_visible(&mut self, index: usize) {
        let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
            return;
        };
        let area = dialog.scroll_area;
        if area.h <= 0.0 {
            return;
        }
        let top = index as f32 * CONFLICT_ROW_H;
        let bottom = top + CONFLICT_ROW_H;
        if top < dialog.scroll {
            dialog.scroll = top;
        } else if bottom > dialog.scroll + area.h {
            dialog.scroll = bottom - area.h;
        }
        dialog.scroll = dialog.scroll.clamp(0.0, dialog.max_scroll.max(0.0));
    }

    /// 鼠标移到冲突对话框上：只更新对话框内的悬停。
    pub(crate) fn hover_merge_dialog(&mut self, x: f32, y: f32) {
        let changed = {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            let hit = dialog.hit_at(x, y);
            if dialog.hover == hit {
                false
            } else {
                dialog.hover = hit;
                true
            }
        };
        if changed {
            self.request_redraw();
        }
        self.update_cursor_icon();
    }

    /// `(x, y)` 处是否是冲突对话框里可点击的部分。
    pub(crate) fn merge_dialog_clickable_at(&self, x: f32, y: f32) -> bool {
        self.overlays
            .merge_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.hit_at(x, y).is_some())
    }

    /// 冲突对话框打开时的按键：`Esc` 关闭或返回，方向键移动选择，回车打开文件或应用更改。
    pub(crate) fn merge_dialog_key(&mut self, event: &KeyEvent) -> bool {
        if self.overlays.merge_dialog.is_none() {
            return false;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.merge_revisions_open() {
                    self.close_merge_revisions();
                } else {
                    self.close_merge_dialog();
                }
            }
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowLeft) => {
                self.move_merge_dialog_selection(false);
            }
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowRight) => {
                self.move_merge_dialog_selection(true);
            }
            Key::Named(NamedKey::Enter) => self.activate_merge_dialog(),
            _ => {}
        }
        true
    }

    /// 在冲突列表或三路合并中移动选择。
    fn move_merge_dialog_selection(&mut self, forward: bool) {
        if self.merge_revisions_open() {
            let next = {
                let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                    return;
                };
                let DialogMode::Revisions(rev) = &mut dialog.mode else {
                    return;
                };
                rev.select_relative(forward);
                rev.selected
            };
            if let Some(index) = next {
                self.ensure_conflict_visible(index);
            }
            self.request_redraw();
            return;
        }
        let paths = self.merge_dialog_paths();
        if paths.is_empty() {
            return;
        }
        let current = self.merge_dialog_selected();
        let at = current
            .and_then(|path| paths.iter().position(|p| *p == path))
            .unwrap_or(0);
        let next = if forward {
            (at + 1) % paths.len()
        } else {
            (at + paths.len() - 1) % paths.len()
        };
        if let Some(dialog) = self.overlays.merge_dialog.as_mut()
            && let DialogMode::List(list) = &mut dialog.mode
        {
            list.selected = Some(paths[next].clone());
        }
        self.ensure_list_row_visible(next);
        self.request_redraw();
    }

    /// 回车：冲突列表打开选中文件的三路合并，三路合并应用当前结果。
    fn activate_merge_dialog(&mut self) {
        if self.merge_revisions_open() {
            self.apply_revisions_from_dialog();
        } else if let Some(path) = self.merge_dialog_selected() {
            self.open_merge_revisions(path);
        }
    }

    /// 滚轮滚动冲突列表或三路合并；方向与编辑区滚动相同。
    pub(crate) fn scroll_merge_dialog(&mut self, delta: MouseScrollDelta) {
        let scale = self
            .frame
            .renderer
            .as_ref()
            .map_or(1.0, |renderer| renderer.scale());
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                let (_, step_y) = self.wheel_step();
                y * step_y * self.wheel_speed()
            }
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / scale,
        };
        if let Some(dialog) = self.overlays.merge_dialog.as_mut() {
            dialog.scroll = (dialog.scroll - dy).clamp(0.0, dialog.max_scroll.max(0.0));
        }
        self.request_redraw();
    }

    /// 双击或「手动解决」：为 `path` 打开三路合并视图，并在后台读取两侧和结果文本。
    pub(in crate::app) fn open_merge_revisions(&mut self, path: PathBuf) {
        if !self.merge_dialog_paths().contains(&path) {
            return;
        }
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let canonical = self.editor.document_path(&path);
        let snapshot = (self.editor.documents.iter())
            .find(|doc| doc.path.as_deref() == Some(canonical.as_path()))
            .and_then(|doc| doc.text().rope().map(|rope| rope.to_string()));
        let name = winc_editor::display_name(&path).into_owned();
        {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            dialog.mode = DialogMode::Revisions(Box::new(Revisions::new(path.clone())));
            dialog.scroll = 0.0;
            dialog.max_scroll = 0.0;
            dialog.hover = None;
            dialog.hits.clear();
            dialog.error = None;
        }
        let sender = self
            .git
            .merge
            .dialog_loaded
            .get_or_insert_with(channel)
            .0
            .clone();
        let loaded_path = path.clone();
        self.spawn_git(UserEvent::GitMergeSides, move |tool| {
            let cancel = Cancel::default();
            let texts = tool
                .map_err(|error| crate::app::git::unusable(&error))
                .and_then(|git| {
                    let read = |stage: &str| -> Result<String, String> {
                        match git.content_at(&root, stage, &path, &cancel)? {
                            Some(bytes) => String::from_utf8(bytes)
                                .map_err(|_| t!("git-merge-panes-not-utf8", name = name.as_str())),
                            None => Ok(String::new()),
                        }
                    };
                    let ours = read(":2")?;
                    let theirs = read(":3")?;
                    let result = match snapshot {
                        Some(text) => text,
                        None => {
                            let bytes = winc_backend::fs::read(&path).map_err(|error| {
                                t!(
                                    "git-read-file-failed",
                                    name = name.as_str(),
                                    error = error.to_string()
                                )
                            })?;
                            String::from_utf8(bytes)
                                .map_err(|_| t!("git-merge-panes-not-utf8", name = name.as_str()))?
                        }
                    };
                    let result_rope = Rope::from_str(&result);
                    let conflicts = find_conflicts(&result_rope);
                    let aligned = aligned_for(&result_rope, &conflicts, &ours, &theirs);
                    Ok(DialogTexts {
                        ours,
                        theirs,
                        result,
                        conflicts,
                        aligned,
                    })
                });
            let _ = sender.send(DialogLoaded {
                path: loaded_path,
                texts,
            });
        });
        self.request_redraw();
    }

    /// 后台读完了三路合并的内容：填入当前打开的文件视图。
    pub(super) fn dialog_texts_loaded(&mut self, loaded: DialogLoaded) {
        {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            let DialogMode::Revisions(rev) = &mut dialog.mode else {
                return;
            };
            if rev.path != loaded.path {
                return;
            }
            match loaded.texts {
                Ok(texts) => rev.set_texts(texts),
                Err(reason) => {
                    rev.loading = false;
                    rev.error = Some(reason);
                }
            }
        }
        self.request_redraw();
    }

    /// 结果变化后，在后台重新计算两侧与结果的对齐。
    fn request_dialog_align(&mut self) {
        let Some((path, seq, result, conflicts, ours, theirs)) =
            self.overlays.merge_dialog.as_ref().and_then(|dialog| {
                let DialogMode::Revisions(rev) = &dialog.mode else {
                    return None;
                };
                if rev.loading || rev.error.is_some() {
                    return None;
                }
                Some((
                    rev.path.clone(),
                    rev.align_seq,
                    rev.result.clone(),
                    rev.conflicts.clone(),
                    rev.ours.clone(),
                    rev.theirs.clone(),
                ))
            })
        else {
            return;
        };
        let sender = self
            .git
            .merge
            .dialog_aligned
            .get_or_insert_with(channel)
            .0
            .clone();
        self.spawn_then(UserEvent::GitMergeSides, move || {
            let aligned = aligned_for(&result, &conflicts, &ours.to_string(), &theirs.to_string());
            let _ = sender.send(DialogAligned { path, seq, aligned });
        });
    }

    /// 后台算完了对齐：序号和文件仍与当前三路合并一致时换上。
    pub(super) fn dialog_alignment_loaded(&mut self, loaded: DialogAligned) {
        {
            let Some(dialog) = self.overlays.merge_dialog.as_mut() else {
                return;
            };
            let DialogMode::Revisions(rev) = &mut dialog.mode else {
                return;
            };
            if rev.path != loaded.path || rev.align_seq != loaded.seq {
                return;
            }
            rev.aligned = Some(loaded.aligned);
        }
        self.request_redraw();
    }

    /// 三路合并中应用简单的、不冲突的更改。
    fn apply_non_conflicting_changes(&mut self) {
        let count = match self.overlays.merge_dialog.as_mut().map(|d| &mut d.mode) {
            Some(DialogMode::Revisions(rev)) => rev.apply_simple(),
            _ => 0,
        };
        if count > 0 {
            let next = self
                .overlays
                .merge_dialog
                .as_ref()
                .and_then(|dialog| match &dialog.mode {
                    DialogMode::Revisions(rev) => rev.selected,
                    DialogMode::List(_) => None,
                });
            self.request_dialog_align();
            if let Some(index) = next {
                self.ensure_conflict_visible(index);
            }
        } else {
            self.flash(t!("git-merge-simple-none"));
        }
        self.request_redraw();
    }

    /// 把三路合并当前的结果写回文件；没有冲突标记时暂存文件，将冲突标记为已解决。
    fn apply_revisions_from_dialog(&mut self) {
        let Some((path, result)) =
            self.overlays
                .merge_dialog
                .as_ref()
                .and_then(|dialog| match &dialog.mode {
                    DialogMode::Revisions(rev) if !rev.loading && rev.error.is_none() => {
                        Some((rev.path.clone(), rev.result.to_string()))
                    }
                    _ => None,
                })
        else {
            return;
        };
        self.apply_merge_revisions(path, result);
    }

    /// 把合并结果写回 `path`，必要时暂存。
    fn apply_merge_revisions(&mut self, path: PathBuf, result: String) {
        let unresolved = !find_conflicts(&Rope::from_str(&result)).is_empty();
        let canonical = self.editor.document_path(&path);
        let open = (self.editor.documents.iter())
            .position(|doc| doc.path.as_deref() == Some(canonical.as_path()));
        let name = winc_editor::display_name(&path).into_owned();
        if let Some(index) = open {
            let id = self.editor.documents[index].id;
            let ending = self.editor.documents[index].line_ending.as_str().to_owned();
            let unified = result.replace("\r\n", "\n");
            let text = match ending.as_str() {
                "\n" => unified,
                ending => unified.replace('\n', ending),
            };
            let lines = self.editor.documents[index].text().line_count();
            if let Err(reason) = replace_lines(&mut self.editor.documents[index], 0..lines, text) {
                self.set_merge_dialog_error(reason.to_owned());
                return;
            }
            if !self.write_document(id, None, true) {
                return;
            }
            self.close_merge_revisions();
            if unresolved {
                self.flash(t!("git-merge-save-partial"));
                self.git_refresh_status();
            } else {
                self.git_operate(
                    t!("git-op-mark-resolved", name = name.as_str()),
                    move |git, root| git.stage(root, &[path]),
                );
            }
            self.request_redraw();
            return;
        }
        let what = if unresolved {
            t!("git-merge-save-result", name = name.as_str())
        } else {
            t!("git-op-mark-resolved", name = name.as_str())
        };
        self.close_merge_revisions();
        self.git_operate(what, move |git, root| {
            write_merge_file(&path, result.as_bytes())?;
            if unresolved {
                Ok(String::new())
            } else {
                git.stage(root, &[path])
            }
        });
        self.request_redraw();
    }

    /// 从冲突列表接受一个文件在某一侧的内容，并暂存它。
    fn accept_merge_side(&mut self, path: PathBuf, pick: Pick) {
        if !self.save_dirty_documents(std::slice::from_ref(&path)) {
            return;
        }
        let name = winc_editor::display_name(&path).into_owned();
        self.git_operate(
            t!("git-op-mark-resolved", name = name.as_str()),
            move |git, root| {
                let stage = match pick {
                    Pick::Theirs => ":3",
                    Pick::Ours | Pick::Both => ":2",
                };
                let cancel = Cancel::default();
                let content = git.content_at(root, stage, &path, &cancel)?;
                match content {
                    Some(bytes) => write_merge_file(&path, &bytes)?,
                    None => {
                        if winc_backend::fs::exists(&path) {
                            winc_backend::fs::remove_file(&path).map_err(|error| {
                                let file_name = winc_editor::display_name(&path);
                                t!(
                                    "git-write-file-failed",
                                    name = file_name.as_ref(),
                                    error = error.to_string()
                                )
                            })?;
                        }
                    }
                }
                git.stage(root, &[path])
            },
        );
    }

    /// 自动解决所有冲突文件里的简单冲突；没有冲突标记的文件直接暂存。
    fn resolve_all_simple_conflicts(&mut self) {
        let paths = self.merge_dialog_paths();
        if paths.is_empty() {
            self.flash(t!("git-conflicts-simple-none"));
            return;
        }
        if !self.save_dirty_documents(&paths) {
            return;
        }
        self.git_operate(t!("git-op-resolve-simple").to_owned(), move |git, root| {
            let cancel = Cancel::default();
            let mut staged = Vec::new();
            let mut resolved = 0usize;
            for path in &paths {
                let Ok(bytes) = winc_backend::fs::read(path) else {
                    continue;
                };
                let Ok(text) = String::from_utf8(bytes) else {
                    continue;
                };
                let rope = Rope::from_str(&text);
                if find_conflicts(&rope).is_empty() {
                    staged.push(path.clone());
                    continue;
                }
                // 整个文件只有一侧改动、或两侧一致：直接采用有改动的一侧。
                let base = git.content_at(root, ":1", path, &cancel).ok().flatten();
                let ours = git.content_at(root, ":2", path, &cancel).ok().flatten();
                let theirs = git.content_at(root, ":3", path, &cancel).ok().flatten();
                let picked = match (&base, &ours, &theirs) {
                    (Some(base), Some(ours), Some(theirs)) if ours == theirs || base == theirs => {
                        Some(ours.clone())
                    }
                    (Some(base), Some(ours), Some(theirs)) if base == ours => Some(theirs.clone()),
                    _ => None,
                };
                if let Some(picked) = picked
                    && let Ok(picked_text) = String::from_utf8(picked)
                    && find_conflicts(&Rope::from_str(&picked_text)).is_empty()
                {
                    write_merge_file(path, picked_text.as_bytes())?;
                    resolved += 1;
                    staged.push(path.clone());
                    continue;
                }
                let (new_text, count) = resolve_simple_conflicts(&text);
                if count == 0 {
                    continue;
                }
                let remaining = !find_conflicts(&Rope::from_str(&new_text)).is_empty();
                write_merge_file(path, new_text.as_bytes())?;
                resolved += count;
                if !remaining {
                    staged.push(path.clone());
                }
            }
            if !staged.is_empty() {
                git.stage(root, &staged)?;
            }
            Ok(if resolved > 0 {
                t!("git-merge-card-conflicts", count = resolved)
            } else {
                t!("git-conflicts-simple-none").to_owned()
            })
        });
    }
}

/// 把 `bytes` 写入工作区文件 `path`：内容先在内存中，经临时文件原子替换，写失败时原文件不变。
fn write_merge_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let options = winc_backend::fs::SaveOptions {
        in_memory: true,
        ..Default::default()
    };
    let write = |out: &mut dyn Write| out.write_all(bytes);
    winc_backend::fs::save(path, &options, write)
        .map(|_| ())
        .map_err(|error| {
            let name = winc_editor::display_name(path);
            t!(
                "git-write-file-failed",
                name = name.as_ref(),
                error = error.to_string()
            )
        })
}

/// 从合并提交说明（`MERGE_MSG`）第一行读出合并进来的分支、标签或提交名。
fn parse_merge_source(message: &str) -> Option<String> {
    let first = message.lines().next()?.trim();
    for key in ["branch '", "tag '", "commit '"] {
        if let Some(at) = first.find(key) {
            let rest = &first[at + key.len()..];
            if let Some(end) = rest.find('\'') {
                return Some(rest[..end].to_owned());
            }
        }
    }
    let rest = first.strip_prefix("Merge ")?;
    Some(rest.split(" into ").next().unwrap_or(rest).to_owned())
}
