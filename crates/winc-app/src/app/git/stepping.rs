//! 在工作区文件的差异标签中依次查看提交视图列出的各个文件。

use super::commit::{CommitGroup, CommitRow};
use super::*;

/// 最近一次用按钮、快捷键切换到的文件。
///
/// 切换到的文件无法打开时标签保留原内容，下一次切换要从这个文件继续才能跳过它。标签换成了
/// 别的文件（切换成功，或者手动打开了别的文件）后记录即作废，不必逐处清除。
pub(super) struct Stepped {
    /// 差异标签。
    doc: DocumentId,
    /// 切换时标签显示的文件。
    from: PathBuf,
    /// 切换到的文件，以及它所在的组。
    file: PathBuf,
    group: Option<CommitGroup>,
}

/// 提交视图列出的文件及其所在的组。
type ChangedFiles = Vec<(PathBuf, Option<CommitGroup>)>;

/// 下一个要打开的文件：路径、所在的组（暂存区视图中只暂存了一部分的文件有两行）、在列表中
/// 的序号（从 0 起）和文件总数。
pub(in crate::app) struct Step {
    pub(in crate::app) path: PathBuf,
    group: Option<CommitGroup>,
    index: usize,
    total: usize,
}

/// 差异标签显示的比较对应列表中的哪一组；整个文件的比较不区分组。
fn shown_group(kind: DiffKind) -> Option<CommitGroup> {
    match kind {
        DiffKind::Staged => Some(CommitGroup::Staged),
        DiffKind::Unstaged => Some(CommitGroup::Changes),
        DiffKind::Whole => None,
    }
}

impl App {
    /// 标签 `id` 是否为工作区文件的 Git 差异。
    pub(in crate::app) fn steps_changed_files(&self, id: DocumentId) -> bool {
        self.git.diff_tabs.contains_key(&id)
    }

    /// 返回提交视图列出的下一个（`forward`）或上一个文件。
    ///
    /// 当前标签不是工作区文件的差异，或没有更多文件时返回 `None`。从标签显示的文件起算；
    /// 切换到的文件打不开时从它起算，才能跳过它（[`Stepped`]）。只暂存了一部分的文件有两行，
    /// 按行切换，从标签显示的那一组所在的行起算。
    /// 当前差异标签在提交视图文件列表中的位置和总数（从 1 起）；不是提交视图的差异标签时为
    /// `None`。
    pub(crate) fn changed_file_position(&self) -> Option<(usize, usize)> {
        let doc = self.editor.active()?;
        let tab = self.git.diff_tabs.get(&doc.id)?;
        let (current, group) = match &self.git.stepped {
            Some(stepped) if stepped.doc == doc.id && stepped.from == tab.path => {
                (&stepped.file, stepped.group)
            }
            _ => (&tab.path, shown_group(tab.kind)),
        };
        let status = self.git.status.as_ref()?;
        let rows = self.commit_rows();
        let mut total = 0usize;
        let mut first = None;
        let mut matching = None;
        for (row_index, row) in rows.iter().enumerate() {
            let CommitRow::File { index, .. } = row else {
                continue;
            };
            let Some(entry) = status.entries.get(*index) else {
                continue;
            };
            if entry.path == *current {
                if first.is_none() {
                    first = Some(total);
                }
                if matching.is_none() && (group.is_none() || rows.group_of(row_index) == group) {
                    matching = Some(total);
                }
            }
            total += 1;
        }
        let (at, total) = match matching.or(first) {
            Some(at) => (at, total),
            None => {
                let at = status.entries.iter().position(|e| e.path == *current)?;
                (at, status.entries.len())
            }
        };
        Some((at + 1, total))
    }

    /// 当前差异标签显示的文件及它所在的组，以及它在提交视图文件列表中的下标。
    fn changed_file_list(&self) -> Option<(ChangedFiles, usize)> {
        let doc = self.editor.active()?;
        let tab = self.git.diff_tabs.get(&doc.id)?;
        let (current, group) = match &self.git.stepped {
            Some(stepped) if stepped.doc == doc.id && stepped.from == tab.path => {
                (&stepped.file, stepped.group)
            }
            _ => (&tab.path, shown_group(tab.kind)),
        };
        let mut files = self.commit_file_rows();
        if !files.iter().any(|(path, _)| path == current) {
            let entries = &self.git.status.as_ref()?.entries;
            files = entries.iter().map(|e| (e.path.clone(), None)).collect();
        }
        let on_row = |(path, row): &(PathBuf, Option<CommitGroup>)| {
            path == current && (group.is_none() || *row == group)
        };
        let at = files
            .iter()
            .position(on_row)
            .or_else(|| files.iter().position(|(path, _)| path == current))?;
        Some((files, at))
    }

    pub(in crate::app) fn next_changed_file(&self, forward: bool) -> Option<Step> {
        let (files, at) = self.changed_file_list()?;
        let index = if forward { at + 1 } else { at.checked_sub(1)? };
        let (path, group) = files.get(index)?.clone();
        Some(Step {
            path,
            group,
            index,
            total: files.len(),
        })
    }

    /// 在工作区文件的差异标签中打开提交视图列出的下一个（`forward`）或上一个文件，返回是否已打开。
    ///
    /// 新文件在当前标签中打开，连续查看时只占用一个标签。
    pub(in crate::app) fn step_changed_file(&mut self, forward: bool) -> bool {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return false;
        };
        let Some(step) = self.next_changed_file(forward) else {
            return false;
        };
        let Some(from) = self.git.diff_tabs.get(&id).map(|tab| tab.path.clone()) else {
            return false;
        };
        let name = winc_editor::display_name(&step.path).into_owned();
        self.git.commit.preview = Some(id);
        self.select_commit_file_in(step.path.clone(), step.group);
        // 选中文件会清掉上一次的记录，要在这之后写入。
        self.git.stepped = Some(Stepped {
            doc: id,
            from,
            file: step.path,
            group: step.group,
        });
        let (index, total) = (step.index + 1, step.total);
        let name = name.as_str();
        self.flash(if forward {
            t!("git-next-file", name = name, index = index, total = total)
        } else {
            t!(
                "git-previous-file",
                name = name,
                index = index,
                total = total
            )
        });
        true
    }
}
