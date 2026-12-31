//! Git 更改列表的跨平台显示模式测试，不依赖外部 Git 进程。

use super::*;
use crate::app::git::branch::BranchOp;
use crate::app::git::branch::picker::BranchRow;
use crate::app::input::context_menu::{MenuEntry, TreeGitAction};
use crate::layout::BottomTab;
use winc_editor::git::{Branch, Change, Entry, Head, Status};

/// 暂存区视图按暂存区和工作区分组；切换视图只改变分组，不改变仓库状态。
#[test]
fn staging_groups_partition_index_and_worktree_changes() {
    use crate::app::CommitGroup::{Changes, Conflicts, Staged, Untracked};

    let folder = sample_folder("git-staging-groups");
    let mut app = app_with(&folder, false);
    let root = app.editor.root().unwrap().to_path_buf();
    let status = Status {
        entries: [
            ("src/added.rs", Some(Change::Added), None),
            ("src/modified.rs", None, Some(Change::Modified)),
            (
                "src/partial.rs",
                Some(Change::Modified),
                Some(Change::Modified),
            ),
            ("src/untracked.rs", None, Some(Change::Untracked)),
            ("src/conflict.rs", None, Some(Change::Conflicted)),
        ]
        .into_iter()
        .map(|(path, staged, unstaged)| Entry {
            path: root.join(path),
            from: None,
            staged,
            unstaged,
            is_dir: false,
        })
        .collect(),
        ..Status::default()
    };
    app.git.root = Some(root);
    app.git.status = Some(status.clone());
    app.settings_toggle(Setting::GitStagingArea);

    let rows = app.commit_rows();
    assert_eq!(rows.group(Staged), [0, 2]);
    assert_eq!(rows.group(Changes), [1, 2, 3]);
    assert_eq!(rows.group(Conflicts), [4]);
    assert!(rows.group(Untracked).is_empty());

    // 显式切回勾选式会重新分组，但不能改动暂存区或工作区的状态。
    app.settings_toggle(Setting::GitStagingArea);
    let rows = app.commit_rows();
    assert!(rows.group(Staged).is_empty());
    assert_eq!(rows.group(Changes), [0, 1, 2]);
    assert_eq!(rows.group(Untracked), [3]);
    assert_eq!(app.git.status.as_ref(), Some(&status));

    std::fs::remove_dir_all(&folder).unwrap();
}

fn tree_git_items(app: &App) -> Vec<(TreeGitAction, bool)> {
    let entries = &app.overlays.context_menu.as_ref().unwrap().entries;
    let git = entries
        .iter()
        .find_map(|entry| match entry {
            MenuEntry::Submenu(_, items)
                if items.iter().any(|item| {
                    matches!(
                        item,
                        MenuEntry::Item(MenuCommand::TreeGit(TreeGitAction::CommitFile), _)
                    )
                }) =>
            {
                Some(items)
            }
            _ => None,
        })
        .expect("文件树菜单中有 Git 子菜单");
    git.iter()
        .filter_map(|entry| match entry {
            MenuEntry::Item(MenuCommand::TreeGit(action), enabled) => Some((*action, *enabled)),
            _ => None,
        })
        .collect()
}

/// 文件树右键 Git 子菜单顺序固定；未跟踪目录里的文件按未跟踪处理，空白处按仓库根目录处理。
#[test]
fn git_menu_lists_actions_in_order_and_handles_untracked_folder_child_and_blank_area() {
    use TreeGitAction::*;

    let folder = sample_folder("git-tree-menu");
    let fresh = folder.join("fresh/a.rs");
    std::fs::create_dir_all(fresh.parent().unwrap()).unwrap();
    std::fs::write(&fresh, "fn fresh() {}\n").unwrap();
    let mut app = app_with(&folder, false);
    app.open_path(&fresh);
    paint(&mut app);
    let root = app.editor.root().unwrap().to_path_buf();
    app.config.git_enabled = Some(true);
    app.git.root = Some(root.clone());
    app.git.status = Some(Status {
        head: Some(Head::Branch("main".to_owned())),
        entries: vec![Entry {
            path: root.join("fresh"),
            from: None,
            staged: None,
            unstaged: Some(Change::Untracked),
            is_dir: true,
        }],
        ..Status::default()
    });

    app.open_context_menu(MenuTarget::Tree(Some(fresh)), (0.0, 0.0));
    let items = tree_git_items(&app);
    let actions: Vec<TreeGitAction> = items.iter().map(|(action, _)| *action).collect();
    assert_eq!(
        actions,
        vec![
            CommitFile,
            Add,
            Blame,
            ShowDiff,
            CompareRevision,
            CompareBranch,
            History,
            ShowCurrentRevision,
            Rollback,
            Push,
            Pull,
            Fetch,
            Merge,
            Rebase,
            Branches,
            NewBranch,
            NewTag,
            ResetHead,
            Stash,
            Unstash,
            Clone,
        ]
    );
    let enabled = |items: &[(TreeGitAction, bool)], action: TreeGitAction| {
        items.iter().find(|(item, _)| *item == action).unwrap().1
    };
    assert!(enabled(&items, CommitFile));
    assert!(enabled(&items, Add));
    assert!(enabled(&items, Rollback));
    assert!(!enabled(&items, Blame));
    assert!(!enabled(&items, ShowCurrentRevision));
    assert!(!enabled(&items, CompareRevision));

    // 空白处按仓库根目录显示 Git 子菜单。
    app.open_context_menu(MenuTarget::Tree(None), (0.0, 0.0));
    let items = tree_git_items(&app);
    assert!(enabled(&items, CompareBranch));
    assert!(enabled(&items, ResetHead));
    assert_eq!(items.len(), actions.len());

    // 更改列表里的文件右键也有 Git 子菜单，原有的「显示差异」等项仍在。
    let tracked = root.join("src/main.rs");
    app.git.status.as_mut().unwrap().entries.push(Entry {
        path: tracked.clone(),
        from: None,
        staged: None,
        unstaged: Some(Change::Modified),
        is_dir: false,
    });
    app.open_context_menu(MenuTarget::CommitFile(tracked.clone()), (0.0, 0.0));
    let items = tree_git_items(&app);
    assert!(enabled(&items, CommitFile));
    assert!(enabled(&items, Add));
    assert!(enabled(&items, ShowDiff));
    assert!(enabled(&items, Rollback));
    assert!(menu_commands(&app).contains(&(MenuCommand::GitShowDiff, true)));

    // 编辑区文件右键同样有 Git 子菜单。
    app.open_path(&tracked);
    let id = app.editor.active().unwrap().id;
    app.open_context_menu(MenuTarget::Editor(id), (0.0, 0.0));
    let items = tree_git_items(&app);
    assert!(enabled(&items, CommitFile));
    assert!(enabled(&items, Add));
    assert!(enabled(&items, ShowDiff));
    assert!(enabled(&items, Rollback));

    std::fs::remove_dir_all(&folder).unwrap();
}

/// 合并选择器默认选中其他分支；输入不存在的分支名不会创建或切换分支。
#[test]
fn merge_picker_skips_current_branch_and_does_not_create_branch() {
    let folder = sample_folder("git-merge-picker");
    let mut app = app_with(&folder, false);
    let root = app.editor.root().unwrap().to_path_buf();
    let branch = |name: &str, current: bool| Branch {
        name: name.to_owned(),
        remote: false,
        current,
        upstream: None,
        gone: false,
        oid: String::new(),
        time: 0,
        local: String::new(),
        ahead: 0,
        behind: 0,
    };
    app.git.root = Some(root);
    app.git.status = Some(Status {
        head: Some(Head::Branch("main".to_owned())),
        ..Status::default()
    });
    app.git.branches = vec![branch("main", true), branch("other", false)];

    app.open_branch_picker_for(BranchOp::Merge);
    let selected = |app: &App| {
        app.overlays.picker.branch_rows.as_ref().unwrap()[app.overlays.picker.selected].clone()
    };
    match selected(&app) {
        BranchRow::Branch { index, .. } => assert_eq!(app.git.branches[index].name, "other"),
        other => panic!("unexpected selected branch row: {other:?}"),
    }

    app.overlays.picker.input.set_text("no-such-branch");
    app.picker_refresh();
    assert!(matches!(selected(&app), BranchRow::Create(_)));
    app.branch_picker_accept();
    assert_eq!(app.git.branches.len(), 2);
    assert!(app.overlays.picker.open);

    std::fs::remove_dir_all(&folder).unwrap();
}

/// 拖动底部工具窗分隔条按卡片总高度调整；底部终端使用自己的最小高度。
#[test]
fn bottom_panel_divider_drag_and_terminal_min_height_keep_the_card_height() {
    let folder = sample_folder("bottom-panel-drag");
    let mut app = app_with(&folder, false);
    app.git.panel.tab = BottomTab::Terminal;
    app.terminal.primary.open = true;
    app.terminal.height = 300.0;
    paint(&mut app);
    let before = app.layout.bottom_tool.h;
    assert_eq!(before, 300.0);
    let divider = app.layout.git_divider;
    let (x, y) = (divider.x + divider.w / 2.0, divider.y + divider.h / 2.0);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(x, y - 40.0);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(app.layout.bottom_tool.h, before + 40.0);

    app.terminal.height = 90.0;
    app.relayout();
    assert_eq!(app.layout.bottom_tool.h, crate::app::terminal::MIN_HEIGHT);
    assert!(app.layout.rail.right() < app.layout.sidebar.x);
    assert!(app.layout.rail.bottom() < app.layout.bottom_tool.y);

    std::fs::remove_dir_all(&folder).unwrap();
}
