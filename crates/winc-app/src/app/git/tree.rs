//! 文件树 `Git` 子菜单中的操作：按文件定位仓库、暂存、打开追溯和差异、读取当前版本等。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use winc_editor::format::Cancel;
use winc_i18n::t;

use super::*;
use crate::app::git::branch::BranchOp;
use crate::app::git::form::FormKind;
use crate::app::git::log::revision_text;
use crate::app::input::context_menu::{MenuCommand, TreeGitAction};
use crate::app::{Focus, NoticeKind, TextField, UserEvent};
use crate::layout::DialogPart;

/// 后台读取文件当前版本的结果。
#[derive(Debug)]
pub(crate) struct TreeRevision {
    pub(crate) title: String,
    pub(crate) result: Arc<Mutex<Option<Result<String, String>>>>,
}

impl App {
    /// 切到 `path` 所在的仓库（已在当前仓库时不变），返回仓库根目录。
    pub(in crate::app) fn tree_git_follow(&mut self, path: &Path) -> Option<PathBuf> {
        let (root, _) = self.repo_of(path)?;
        if self.git.root.as_deref() != Some(root.as_path())
            && let Some(index) = self.git.repositories.iter().position(|r| *r == root)
        {
            self.git_switch_repository(index);
        }
        Some(root)
    }

    /// 执行文件树、更改列表右键 `Git` 子菜单中的一条命令；不是这些命令时返回 `false`。
    pub(in crate::app) fn run_tree_git_command(
        &mut self,
        command: MenuCommand,
        path: Option<PathBuf>,
    ) -> bool {
        match command {
            MenuCommand::TreeGit(action) => self.run_tree_git(action, path),
            MenuCommand::GitStashOp(op, i) => {
                let target = path.or_else(|| self.repository_root_of_workspace());
                if let Some(target) = target.as_deref() {
                    self.tree_git_follow(target);
                }
                if let Some(stash) = self.git.stashes.get(i).cloned() {
                    self.run_stash_op(op, stash);
                }
            }
            MenuCommand::GitAddRemote => {
                let target = path.or_else(|| self.repository_root_of_workspace());
                if let Some(target) = target.as_deref() {
                    self.tree_git_follow(target);
                }
                self.run_branch_command(MenuCommand::GitAddRemote);
            }
            MenuCommand::GitRemote(op, i) => {
                let target = path.or_else(|| self.repository_root_of_workspace());
                if let Some(target) = target.as_deref() {
                    self.tree_git_follow(target);
                }
                self.run_branch_command(MenuCommand::GitRemote(op, i));
            }
            _ => return false,
        }
        true
    }

    /// 空白处菜单对应的仓库根目录：打开的目录所在的仓库。
    fn repository_root_of_workspace(&self) -> Option<PathBuf> {
        let root = self.editor.root()?;
        self.repo_of(root).map(|(root, _)| root)
    }

    /// 执行文件树右键 `Git` 子菜单中的一项。
    pub(in crate::app) fn run_tree_git(&mut self, action: TreeGitAction, path: Option<PathBuf>) {
        let Some(target) = path.or_else(|| self.repository_root_of_workspace()) else {
            return;
        };
        match action {
            TreeGitAction::CommitFile => self.tree_git_commit_file(target),
            TreeGitAction::Add => {
                if self.tree_git_follow(&target).is_none() {
                    return;
                }
                let paths = self.tree_status_paths(&target);
                if self.status_has_paths(&paths) {
                    self.stage_paths(&paths, true);
                } else {
                    self.stage_extra(paths);
                }
            }
            TreeGitAction::Blame => self.tree_git_blame(&target),
            TreeGitAction::ShowDiff => {
                if self.tree_git_follow(&target).is_none() {
                    return;
                }
                self.git_preview_changes(&target);
                self.set_focus(Focus::Editor);
            }
            TreeGitAction::CompareRevision => {
                if self.tree_git_follow(&target).is_none() {
                    return;
                }
                self.show_form_dialog(
                    FormKind::CompareFileRevision { path: target },
                    TextField::default(),
                    DialogPart::Branch,
                );
            }
            TreeGitAction::CompareBranch => self.open_compare_branch_picker(target),
            TreeGitAction::History => self.git_file_history(&target),
            TreeGitAction::ShowCurrentRevision => self.tree_git_show_revision(target),
            TreeGitAction::Rollback => {
                let paths = self.tree_status_paths(&target);
                if self.status_has_paths(&paths) {
                    self.confirm_commit_rollback(paths);
                } else {
                    self.ask_delete(&target);
                }
            }
            TreeGitAction::Push => {
                if self.tree_git_follow(&target).is_some() {
                    self.run_branch_command(MenuCommand::GitPush);
                }
            }
            TreeGitAction::Pull => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_pull_dialog();
                }
            }
            TreeGitAction::Fetch => {
                if self.tree_git_follow(&target).is_some() {
                    self.run_branch_command(MenuCommand::GitFetch);
                }
            }
            TreeGitAction::Merge => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_branch_picker_for(BranchOp::Merge);
                }
            }
            TreeGitAction::Rebase => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_branch_picker_for(BranchOp::Rebase);
                }
            }
            TreeGitAction::Branches => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_branch_picker(crate::app::GitAnchor::Title);
                }
            }
            TreeGitAction::NewBranch => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_branch_dialog(None, None);
                }
            }
            TreeGitAction::NewTag => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_tag_prompt("HEAD".to_owned());
                }
            }
            TreeGitAction::ResetHead => {
                if self.tree_git_follow(&target).is_some() {
                    self.show_form_dialog(
                        FormKind::ResetHead,
                        TextField::default(),
                        DialogPart::Branch,
                    );
                }
            }
            TreeGitAction::Stash => {
                if self.tree_git_follow(&target).is_some() {
                    self.open_stash_prompt();
                }
            }
            TreeGitAction::Unstash => {}
            TreeGitAction::Clone => self.open_clone_dialog(),
        }
    }

    /// `paths` 中是否有路径本身就是当前状态里的条目（未跟踪目录里的文件只有所在目录的条目）。
    fn status_has_paths(&self, paths: &[PathBuf]) -> bool {
        self.git.status.as_ref().is_some_and(|status| {
            paths
                .iter()
                .any(|path| status.entries.iter().any(|entry| entry.path == *path))
        })
    }

    /// 状态中与 `target` 相同的文件或 `target` 目录下的文件；没有匹配时返回 `target` 本身。
    fn tree_status_paths(&self, target: &Path) -> Vec<PathBuf> {
        let Some(status) = self.git.status.as_ref() else {
            return vec![target.to_path_buf()];
        };
        let paths: Vec<PathBuf> = status
            .entries
            .iter()
            .filter(|e| e.path == target || e.path.starts_with(target))
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            vec![target.to_path_buf()]
        } else {
            paths
        }
    }

    fn tree_git_commit_file(&mut self, target: PathBuf) {
        self.tree_git_follow(&target);
        self.show_commit();
        if self.git.root.is_none() {
            return;
        }
        let paths = self.tree_status_paths(&target);
        if self.status_has_paths(&paths) {
            self.set_commit_checked(&paths, true);
            if self
                .git
                .status
                .as_ref()
                .is_some_and(|s| s.entries.iter().any(|e| e.path == target))
            {
                self.select_commit_file(target);
            }
        } else {
            self.stage_extra(paths);
        }
        self.set_focus(Focus::CommitMessage);
        self.request_redraw();
    }

    fn tree_git_blame(&mut self, target: &Path) {
        if self.tree_git_follow(target).is_none() {
            return;
        }
        self.open_path(target);
        let canonical = self.editor.document_path(target);
        let Some(doc) = self
            .editor
            .active()
            .filter(|d| d.path.as_deref() == Some(canonical.as_path()))
        else {
            return;
        };
        let id = doc.id;
        if !self.git.blame.is_on(id) {
            self.toggle_blame();
        }
    }

    fn tree_git_show_revision(&mut self, target: PathBuf) {
        let Some(root) = self.tree_git_follow(&target) else {
            return;
        };
        let name = winc_backend::relative_lossy(&target, &root)
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| winc_editor::display_name(&target).into_owned());
        let title = t!("git-current-revision-title", name = name.as_str());
        let slot = Arc::new(Mutex::new(None));
        let writer = Arc::clone(&slot);
        let path = target.clone();
        let name_for_work = name.clone();
        self.spawn_git(
            UserEvent::TreeRevision(Box::new(TreeRevision {
                title: title.clone(),
                result: slot,
            })),
            move |tool| {
                let value = tool.map_err(|e| unusable(&e)).and_then(|git| {
                    let cancel = Cancel::default();
                    revision_text(&git, (&root, "HEAD", &path), &name_for_work, &cancel)?
                        .ok_or_else(|| {
                            t!(
                                "git-current-revision-missing",
                                name = name_for_work.as_str()
                            )
                        })
                });
                *writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
            },
        );
    }

    /// 接收后台读取文件当前版本的结果，显示在只读标签中。
    pub(in crate::app) fn show_tree_revision(&mut self, revision: TreeRevision) {
        let Some(result) = (revision.result.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        match result {
            Ok(text) => {
                self.editor.show_output(&revision.title, &text);
                self.set_focus(Focus::Editor);
                self.relayout();
                self.ensure_caret_visible();
                self.request_redraw();
            }
            Err(error) => self.notify(NoticeKind::Error, error),
        }
    }

    /// 把当前分支重置到 `revision`，保留改动不暂存（`reset --mixed`）。
    pub(in crate::app) fn reset_head_to(&mut self, revision: String) {
        self.git_operate(
            t!("git-op-reset-head", rev = revision.as_str()),
            move |git, root| {
                git.operate(root, &["reset", "--mixed", "--end-of-options", &revision])
            },
        );
    }
}
