//! 全局顶栏（项目与分支）和左侧竖向工具窗栏的绘制。

use winc_editor::git::Head;

use super::sidebar::{ContextBar, draw_context_bar};
use super::*;
use crate::app::GitAnchor;
use crate::icons::Direction;
use crate::layout::{BottomTab, RailTool, SidebarView};

/// 绘制横跨窗口的全局顶栏：项目、分支；窗口按钮由最后的 `draw_window_controls` 绘制。
pub(in crate::view) fn draw_title_bar(app: &mut App, frame: &mut Frame<'_>) {
    let l = app.layout;
    let p = &*app.palette;
    let row = l.title_bar;
    if row.w <= 0.0 || row.h <= 0.0 {
        return;
    }
    frame.surface(row, p.editor_bg);
    let right = if l.controls.w > 0.0 {
        l.controls.x - TAB_GAP
    } else {
        row.right() - 8.0
    };
    let left = l.sidebar_button.right() + 4.0;
    if right <= left {
        return;
    }
    let bar = ContextBar::new(app, frame, left);
    let available = right - left;
    let project_right = (left + bar.project_full() + 4.0)
        .min(left + available * 0.55)
        .max(left + 40.0);
    let clip = row.intersect(Rect::new(left, row.y, (right - left).max(0.0), row.h));
    draw_context_bar(app, frame, &bar, row, clip, project_right);
    let project_right = app.hits.project.right().max(left);
    draw_branch_widget(app, frame, row, project_right + 6.0, right);
}

/// 绘制全局顶栏中的分支按钮：分支图标、分支名和下拉箭头；点击展开分支选择器。
fn draw_branch_widget(app: &mut App, frame: &mut Frame<'_>, row: Rect, left: f32, right: f32) {
    app.hits.branch = Rect::default();
    if app.git.root.is_none() {
        return;
    }
    let Some(head) = app.git.status.as_ref().and_then(|s| s.head.as_ref()) else {
        return;
    };
    let name = match head {
        Head::Branch(name) => name.clone(),
        Head::Detached(oid) => format!("({oid})"),
    };
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let room = (right - left).max(0.0);
    if room < 56.0 {
        return;
    }
    let lead = 24.0;
    let tail = 18.0;
    let text_room = (room - lead - tail).max(0.0);
    let shown = truncate_end(frame, &name, size, text_room);
    let text_w = frame.measure(Font::ui(size), &shown);
    let width = (lead + text_w + tail).min(room);
    let rect = Rect::new(
        left,
        row.y + (row.h - BUTTON_SMALL) / 2.0,
        width,
        BUTTON_SMALL,
    );
    let clip = row.intersect(Rect::new(left, row.y, room, row.h));
    let open = app.branch_picker_from(GitAnchor::Title);
    let hovered = app.pointer.hover == Hover::BranchName;
    draw_button(frame, p, rect, clip, hovered, open);
    let color = if hovered || open {
        p.text
    } else {
        p.text_muted
    };
    let cy = icon_center_y(app, row, size);
    icons::branch_small(frame, (rect.x + 12.0, cy), color, clip);
    let x = rect.x + lead;
    ui_text_small(frame, app, x, row, &shown, color, clip);
    icons::chevron(
        frame,
        (x + text_w + 9.0, cy),
        5.5,
        Direction::Down,
        p.text_dim,
        clip,
    );
    app.hits.branch = rect.intersect(clip);
}

/// 绘制左侧竖向工具窗栏：上方是侧栏视图，下方是终端和 Git 面板入口。
pub(in crate::view) fn draw_rail(app: &App, frame: &mut Frame<'_>) {
    let rail = app.layout.rail;
    if rail.w <= 0.0 || rail.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    for (rect, tool) in app.rail_tools() {
        let active = match tool {
            RailTool::View(view) => app.sidebar_open() && app.panels.sidebar.view == view,
            RailTool::Terminal => {
                if app.terminal_right() {
                    app.terminal.primary.open
                } else {
                    app.git.panel.tab == BottomTab::Terminal
                        && app.terminal.dock(app.bottom_terminal_dock()).open
                }
            }
            RailTool::Git => {
                app.git.panel.tab == BottomTab::Git && app.git.panel.docked && app.git.panel.open
            }
        };
        let hovered = match tool {
            RailTool::View(view) => app.pointer.hover == Hover::ViewTab(view),
            _ => app.pointer.hover == Hover::RailTool(tool),
        };
        draw_button(frame, p, rect, rail, hovered, active);
        let color = if active || hovered {
            p.text
        } else {
            p.text_muted
        };
        let c = center(rect);
        match tool {
            RailTool::View(SidebarView::Files) => {
                icons::files(frame, c, 0.93, color, rail);
            }
            RailTool::View(SidebarView::Search) => {
                icons::search(frame, c, 0.93, color, rail);
            }
            RailTool::View(SidebarView::Commit) => {
                icons::git(frame, c, 0.93, color, rail);
                if app.commit_count_text().is_some() {
                    let (x, y) = (c.0 + 10.0, c.1 - 7.0);
                    let dot = Rect::new(x - 2.5, y - 2.5, 5.0, 5.0);
                    let base = if active { p.selected } else { p.sidebar_bg };
                    frame.rect_clipped(dot.inset(-1.5, -1.5), 4.0, base, rail);
                    frame.rect_clipped(dot, 2.5, p.accent, rail);
                }
            }
            RailTool::Terminal => icons::terminal(frame, c, color, rail),
            RailTool::Git => icons::history(frame, c, color, rail),
        }
    }
}
