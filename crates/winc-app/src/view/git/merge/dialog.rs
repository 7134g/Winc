//! 冲突解决对话框的绘制：冲突文件列表（当前/对方两列）和三路合并视图（左侧、结果、右侧三栏）。
//!
//! 对话框居中盖在窗口上，各部分的位置在绘制时记回对话框，悬停和点击按记下的范围判断。

use std::path::PathBuf;

use ropey::Rope;
use winc_editor::git::Operation;
use winc_editor::git::merge::{Conflict, Pick, SideAlign};
use winc_i18n::t;

use crate::app::git::merge::dialog::{
    CONFLICT_ROW_H, ConflictDialog, ConflictList, DialogHit, DialogMode, Revisions,
};
use crate::app::git::merge::{Part, part_of};
use crate::view::*;

/// 对话框内边距（逻辑像素）。
const DLG_PAD: f32 = 16.0;
/// 标题行高度（逻辑像素）。
const DLG_HEADER: f32 = 44.0;
/// 底栏高度（逻辑像素）：容纳一排按钮和上下留白。
const DLG_FOOTER: f32 = 56.0;
/// 冲突列表对话框的默认尺寸（逻辑像素）。
const LIST_W: f32 = 680.0;
const LIST_H: f32 = 440.0;
/// 列表表头的高度（逻辑像素）。
const TABLE_HEAD: f32 = 28.0;
/// 列表里小按钮的高度（逻辑像素）。
const SMALL_H: f32 = 24.0;
/// 三路合并工具栏高度（逻辑像素）。
const TOOLBAR_H: f32 = 38.0;
/// 三路合并各栏标题行高度（逻辑像素）。
const PANE_TITLE_H: f32 = 28.0;
/// 三路合并代码区左右留白（逻辑像素）。
const CODE_PAD: f32 = 8.0;

/// 绘制打开着的冲突解决对话框。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    let Some(mut dialog) = app.overlays.merge_dialog.take() else {
        return;
    };
    let p = std::sync::Arc::clone(&app.palette);
    let window = app.layout.window;
    frame.rect(window, p.scrim);
    let mode = std::mem::replace(&mut dialog.mode, DialogMode::List(ConflictList::default()));
    dialog.mode = match mode {
        DialogMode::List(list) => {
            DialogMode::List(draw_conflict_list(app, frame, &p, &mut dialog, list))
        }
        DialogMode::Revisions(mut rev) => {
            draw_revisions(app, frame, &p, &mut dialog, &mut rev);
            DialogMode::Revisions(rev)
        }
    };
    app.overlays.merge_dialog = Some(dialog);
}

/// 绘制冲突文件列表，返回更新后的选择状态。
fn draw_conflict_list(
    app: &App,
    frame: &mut Frame<'_>,
    p: &Palette,
    dialog: &mut ConflictDialog,
    mut list: ConflictList,
) -> ConflictList {
    let window = app.layout.window;
    let w = LIST_W.min((window.w - 32.0).max(320.0)).round();
    let h = LIST_H.min((window.h - 32.0).max(240.0)).round();
    let card = Rect::new(
        (window.x + (window.w - w) / 2.0).round(),
        (window.y + (window.h - h) / 2.0).round(),
        w,
        h,
    );
    dialog.card = card;
    let mut hits = Vec::new();
    draw_card(frame, p, card, RADIUS_CARD, p.editor_bg);

    // 标题行：图标、标题和关闭按钮。
    let header = Rect::new(card.x, card.y, card.w, DLG_HEADER);
    let icon = (card.x + DLG_PAD + 8.0, header.y + header.h / 2.0);
    icons::git(frame, icon, 1.0, p.accent, card);
    ui_text(
        frame,
        app,
        card.x + DLG_PAD + 24.0,
        header,
        t!("git-conflicts-dialog-title"),
        p.text,
        card,
    );
    let close = Rect::new(
        card.right() - 8.0 - 28.0,
        card.y + (DLG_HEADER - 28.0) / 2.0,
        28.0,
        28.0,
    );
    let hover_close = dialog.hover == Some(DialogHit::Close);
    draw_button(frame, p, close, card, hover_close, false);
    icons::close(
        frame,
        center(close),
        7.0,
        if hover_close { p.text } else { p.text_muted },
        card,
    );
    hits.push((close, DialogHit::Close));
    frame.rect(Rect::new(card.x, header.bottom(), card.w, 1.0), p.separator);

    // 说明：合并或变基等操作、两侧的名字。
    let description = match dialog.operation {
        Some(Operation::Merge) => {
            let theirs = if dialog.sides[1].is_empty() {
                t!("git-merge-side-incoming").to_owned()
            } else {
                dialog.sides[1].clone()
            };
            t!(
                "git-conflicts-dialog-merging",
                theirs = theirs.as_str(),
                ours = dialog.sides[0].as_str()
            )
        }
        Some(operation) => {
            t!(
                "git-conflicts-dialog-operation",
                operation = operation.label()
            )
        }
        None => String::new(),
    };
    let desc = Rect::new(
        card.x + DLG_PAD,
        header.bottom() + 12.0,
        (card.w - 2.0 * DLG_PAD).max(0.0),
        20.0,
    );
    let shown = ellipsize(frame, &description, app.fonts.ui, desc.w);
    ui_text(frame, app, desc.x, desc, &shown, p.text, card);

    // 「解决全部简单冲突」。
    let simple_label = t!("git-conflicts-resolve-simple");
    let simple_w = (frame.measure(Font::ui(app.fonts.ui_small), simple_label) + 24.0).max(120.0);
    let simple = Rect::new(desc.x, desc.bottom() + 10.0, simple_w, 26.0);
    let simple_hover = dialog.hover == Some(DialogHit::ResolveAllSimple);
    draw_small_button(
        app,
        frame,
        p,
        simple,
        simple_label,
        simple_hover,
        true,
        card,
    );
    hits.push((simple, DialogHit::ResolveAllSimple));

    // 冲突文件：按目录顺序列出，每行右端是两侧的接受按钮。
    let paths: Vec<PathBuf> = app
        .git
        .status
        .iter()
        .flat_map(|status| status.entries.iter())
        .filter(|entry| entry.conflicted())
        .map(|entry| entry.path.clone())
        .collect();
    if !list
        .selected
        .as_ref()
        .is_some_and(|path| paths.contains(path))
    {
        list.selected = paths.first().cloned();
    }
    let table = Rect::new(
        card.x + DLG_PAD,
        simple.bottom() + 12.0,
        (card.w - 2.0 * DLG_PAD).max(0.0),
        (card.bottom() - DLG_FOOTER - 12.0 - (simple.bottom() + 12.0)).max(0.0),
    );
    frame.rounded(table, RADIUS_ROW, p.sidebar_bg);
    let table_head = Rect::new(table.x, table.y, table.w, TABLE_HEAD);
    frame.rect_clipped(table_head, RADIUS_ROW, p.group_bg, card);
    let file_w = (table.w * 0.40).max(120.0);
    let side_w = ((table.w - file_w) / 2.0).max(60.0);
    let head_row = Rect::new(table.x, table.y, table.w, TABLE_HEAD);
    let left_head = t!("git-conflicts-unresolved", count = paths.len());
    let left_head = ellipsize(
        frame,
        &left_head,
        app.fonts.ui_small,
        (file_w - 16.0).max(0.0),
    );
    ui_text_small(
        frame,
        app,
        table.x + 10.0,
        head_row,
        &left_head,
        p.text_muted,
        card,
    );
    let ours_branch = if dialog.sides[0].is_empty() {
        "HEAD".to_owned()
    } else {
        dialog.sides[0].clone()
    };
    let theirs_branch = if dialog.sides[1].is_empty() {
        t!("git-merge-side-incoming").to_owned()
    } else {
        dialog.sides[1].clone()
    };
    for (side, text) in [
        (0, t!("git-conflicts-yours", branch = ours_branch.as_str())),
        (
            1,
            t!("git-conflicts-theirs", branch = theirs_branch.as_str()),
        ),
    ] {
        let col_x = table.x + file_w + side as f32 * side_w;
        let shown = ellipsize(frame, &text, app.fonts.ui_small, (side_w - 16.0).max(0.0));
        ui_text_small(
            frame,
            app,
            col_x + 10.0,
            head_row,
            &shown,
            p.text_muted,
            card,
        );
    }
    frame.rect(
        Rect::new(table.x, table_head.bottom() - 1.0, table.w, 1.0),
        p.separator,
    );

    let body = Rect::new(
        table.x,
        table_head.bottom(),
        table.w,
        (table.h - TABLE_HEAD).max(0.0),
    );
    dialog.scroll_area = body;
    let content_h = paths.len() as f32 * CONFLICT_ROW_H;
    dialog.max_scroll = (content_h - body.h).max(0.0);
    dialog.scroll = dialog.scroll.clamp(0.0, dialog.max_scroll);

    if paths.is_empty() {
        let message = t!("git-conflicts-none");
        let w = frame.measure(Font::ui(app.fonts.ui), message);
        let row = Rect::new(body.x, body.y + (body.h - 20.0) / 2.0, body.w, 20.0);
        let x = body.x + ((body.w - w) / 2.0).max(8.0);
        ui_text(frame, app, x, row, message, p.text_dim, body);
    } else {
        let accept_label = t!("git-conflicts-accept");
        let accept_w = (frame.measure(Font::ui(app.fonts.ui_small), accept_label) + 20.0).max(48.0);
        let status_label = t!("git-conflicts-modified");
        let first = (dialog.scroll / CONFLICT_ROW_H).floor().max(0.0) as usize;
        let visible = (body.h / CONFLICT_ROW_H).ceil() as usize + 1;
        for (i, path) in paths.iter().enumerate().skip(first).take(visible) {
            let y = body.y + i as f32 * CONFLICT_ROW_H - dialog.scroll;
            let band = Rect::new(body.x, y, body.w, CONFLICT_ROW_H);
            if band.bottom() <= body.y || band.y >= body.bottom() {
                continue;
            }
            let clip_row = band.intersect(body);
            let selected = list.selected.as_deref() == Some(path.as_path());
            if selected {
                frame.rect_clipped(band, 0.0, p.selected_unfocused, body);
            } else if dialog.hover == Some(DialogHit::FileRow(path.clone())) {
                frame.rect_clipped(band, 0.0, p.hover, body);
            }
            let cy = band.y + band.h / 2.0;
            let shown_path = relative_path(app, path);
            let name = shown_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let file_clip = Rect::new(band.x, band.y, file_w, band.h).intersect(body);
            draw_file_icon(frame, p, (band.x + 10.0, cy), &name, file_clip);
            let name_x = band.x + 10.0 + icons::FILE_WIDTH + 6.0;
            let name_end = ui_text_small(frame, app, name_x, band, &name, p.text, file_clip);
            let dir = shown_path
                .parent()
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !dir.is_empty() && name_end + 8.0 < file_clip.right() {
                let room = (file_clip.right() - name_end - 8.0).max(0.0);
                let dir = ellipsize(frame, &dir, app.fonts.ui_small, room);
                ui_text_small(
                    frame,
                    app,
                    name_end + 8.0,
                    band,
                    &dir,
                    p.text_dim,
                    file_clip,
                );
            }
            hits.push((clip_row, DialogHit::FileRow(path.clone())));

            for (side, pick) in [(0, Pick::Ours), (1, Pick::Theirs)] {
                let col_x = table.x + file_w + side as f32 * side_w;
                let btn = Rect::new(
                    col_x + side_w - 8.0 - accept_w,
                    band.y + (CONFLICT_ROW_H - SMALL_H) / 2.0,
                    accept_w,
                    SMALL_H,
                );
                let status_rect = Rect::new(
                    col_x + 10.0,
                    band.y,
                    (btn.x - 6.0 - (col_x + 10.0)).max(0.0),
                    band.h,
                );
                if status_rect.w > 8.0 {
                    let shown = ellipsize(frame, status_label, app.fonts.ui_small, status_rect.w);
                    ui_text_small(frame, app, status_rect.x, band, &shown, p.text_muted, body);
                }
                let hover_btn = dialog.hover == Some(DialogHit::AcceptSide(path.clone(), pick));
                draw_small_button(app, frame, p, btn, accept_label, hover_btn, true, clip_row);
                let clip_btn = btn.intersect(body);
                if clip_btn.w > 0.0 && clip_btn.h > 0.0 {
                    hits.push((clip_btn, DialogHit::AcceptSide(path.clone(), pick)));
                }
            }
        }
        // 列表太长时在右边画一条细滑块。
        if dialog.max_scroll > 0.0 && content_h > 0.0 {
            let thumb_h = (body.h * body.h / content_h).clamp(16.0, body.h);
            let thumb_y =
                body.y + (dialog.scroll / dialog.max_scroll) * (body.h - thumb_h).max(0.0);
            frame.rounded(
                Rect::new(body.right() - 7.0, thumb_y, 6.0, thumb_h),
                3.0,
                p.scrollbar,
            );
        }
    }

    // 底栏：关闭、接受并完成、手动解决。
    let footer = Rect::new(card.x, card.bottom() - DLG_FOOTER, card.w, DLG_FOOTER);
    frame.rect(Rect::new(footer.x, footer.y, footer.w, 1.0), p.separator);
    let can_finish = app.git.status.as_ref().is_some_and(|status| {
        status.operation.is_some() && status.entries.iter().all(|entry| !entry.conflicted())
    });
    let y = footer.y + (DLG_FOOTER - SETTINGS_CONTROL_H) / 2.0;
    let mut right = card.right() - DLG_PAD;
    let mut left_edge = right;
    let buttons = [
        (
            DialogHit::ResolveManually,
            t!("git-conflicts-resolve-manually").to_owned(),
            ButtonRole::Primary,
            list.selected.is_some(),
        ),
        (
            DialogHit::AcceptAndFinish,
            t!("git-conflicts-accept-and-finish").to_owned(),
            ButtonRole::Normal,
            can_finish,
        ),
        (
            DialogHit::Close,
            t!("common-close").to_owned(),
            ButtonRole::Normal,
            true,
        ),
    ];
    for (hit, text, role, enabled) in buttons {
        let w = fitted_button_w(frame, app.fonts.ui, &text);
        let rect = Rect::new(right - w, y, w, SETTINGS_CONTROL_H);
        right = rect.x - 8.0;
        left_edge = rect.x;
        let hovered = enabled && dialog.hover == Some(hit.clone());
        draw_action_button(app, frame, rect, &text, role, enabled, hovered);
        if enabled {
            hits.push((rect, hit));
        }
    }
    if let Some(error) = &dialog.error {
        let room = (left_edge - 16.0 - (footer.x + DLG_PAD)).max(0.0);
        if room > 24.0 {
            let row = Rect::new(footer.x + DLG_PAD, footer.y, room, footer.h);
            let shown = ellipsize(frame, error, app.fonts.ui_small, room);
            ui_text_small(frame, app, row.x, row, &shown, p.error, card);
        }
    }
    dialog.hits = hits;
    list
}

/// 绘制一个文件的三路合并视图。
fn draw_revisions(
    app: &App,
    frame: &mut Frame<'_>,
    p: &Palette,
    dialog: &mut ConflictDialog,
    rev: &mut Revisions,
) {
    let window = app.layout.window;
    let w = (window.w - 64.0).clamp(280.0, 1280.0).round();
    let h = (window.h - 64.0).clamp(240.0, 860.0).round();
    let card = Rect::new(
        (window.x + (window.w - w) / 2.0).round(),
        (window.y + (window.h - h) / 2.0).round(),
        w,
        h,
    );
    dialog.card = card;
    let mut hits = Vec::new();
    draw_card(frame, p, card, RADIUS_CARD, p.editor_bg);

    // 标题行：标题（含文件路径）和关闭按钮。
    let header = Rect::new(card.x, card.y, card.w, DLG_HEADER);
    let icon = (card.x + DLG_PAD + 8.0, header.y + header.h / 2.0);
    icons::git(frame, icon, 1.0, p.accent, card);
    let path_text = rev.path.to_string_lossy();
    let title = t!("git-merge-dialog-title", path = path_text.as_ref());
    let title_w = (card.w - 2.0 * DLG_PAD - 56.0).max(0.0);
    let title = ellipsize(frame, &title, app.fonts.ui, title_w);
    ui_text(
        frame,
        app,
        card.x + DLG_PAD + 24.0,
        header,
        &title,
        p.text,
        card,
    );
    let close = Rect::new(
        card.right() - 8.0 - 28.0,
        card.y + (DLG_HEADER - 28.0) / 2.0,
        28.0,
        28.0,
    );
    let hover_close = dialog.hover == Some(DialogHit::Close);
    draw_button(frame, p, close, card, hover_close, false);
    icons::close(
        frame,
        center(close),
        7.0,
        if hover_close { p.text } else { p.text_muted },
        card,
    );
    hits.push((close, DialogHit::Close));
    frame.rect(Rect::new(card.x, header.bottom(), card.w, 1.0), p.separator);

    let ready = !rev.loading && rev.error.is_none();

    // 工具栏：应用非冲突更改和右侧的状态。
    let toolbar = Rect::new(card.x, header.bottom() + 1.0, card.w, TOOLBAR_H);
    let apply_label = t!("git-merge-apply-non-conflicting");
    let apply_w = (frame.measure(Font::ui(app.fonts.ui_small), apply_label) + 24.0).max(120.0);
    let apply_btn = Rect::new(
        toolbar.x + DLG_PAD,
        toolbar.y + (TOOLBAR_H - 26.0) / 2.0,
        apply_w,
        26.0,
    );
    let apply_hover = dialog.hover == Some(DialogHit::ApplyNonConflicting);
    draw_small_button(
        app,
        frame,
        p,
        apply_btn,
        apply_label,
        apply_hover,
        ready,
        card,
    );
    if ready {
        hits.push((apply_btn, DialogHit::ApplyNonConflicting));
    }
    let (status, status_color): (String, Color) = if rev.loading {
        (t!("git-merge-dialog-loading").to_owned(), p.text_muted)
    } else if let Some(error) = &rev.error {
        (error.clone(), p.error)
    } else if rev.conflicts.is_empty() {
        (t!("git-merge-dialog-no-conflicts").to_owned(), p.git_added)
    } else {
        (
            t!("git-merge-card-conflicts", count = rev.conflicts.len()),
            p.error,
        )
    };
    let status = ellipsize(frame, &status, app.fonts.ui_small, 280.0);
    let status_w = frame.measure(Font::ui(app.fonts.ui_small), &status);
    let status_rect = Rect::new(
        toolbar.right() - DLG_PAD - status_w - 4.0,
        toolbar.y,
        status_w + 8.0,
        toolbar.h,
    );
    ui_text_small(
        frame,
        app,
        status_rect.x,
        toolbar,
        &status,
        status_color,
        card,
    );
    frame.rect(
        Rect::new(card.x, toolbar.bottom(), card.w, 1.0),
        p.separator,
    );

    // 三栏：左侧当前版本、中间结果、右侧对方版本。
    let panes_top = toolbar.bottom() + 1.0;
    let panes_bottom = card.bottom() - DLG_FOOTER;
    let panes_h = (panes_bottom - panes_top).max(0.0);
    let side_w = ((card.w - 2.0) * 0.30).round();
    let mid_w = (card.w - 2.0 - 2.0 * side_w).max(0.0);
    let left = Rect::new(card.x, panes_top, side_w, panes_h);
    let sep1 = Rect::new(left.right(), panes_top, 1.0, panes_h);
    let mid = Rect::new(left.right() + 1.0, panes_top, mid_w, panes_h);
    let sep2 = Rect::new(mid.right(), panes_top, 1.0, panes_h);
    let right = Rect::new(
        mid.right() + 1.0,
        panes_top,
        (card.right() - (mid.right() + 1.0)).max(0.0),
        panes_h,
    );
    for sep in [sep1, sep2] {
        frame.rect(sep, p.separator);
    }
    let ours_name = if dialog.sides[0].is_empty() {
        t!("git-merge-side-current").to_owned()
    } else {
        dialog.sides[0].clone()
    };
    let theirs_name = if dialog.sides[1].is_empty() {
        t!("git-merge-side-incoming").to_owned()
    } else {
        dialog.sides[1].clone()
    };
    let left_title = t!("git-merge-changes-from", name = ours_name.as_str());
    let right_title = t!("git-merge-changes-from", name = theirs_name.as_str());
    let shown_path = relative_path(app, &rev.path).to_string_lossy();
    let mid_title = t!("git-merge-dialog-result", name = shown_path.as_ref());
    for (pane, title) in [
        (left, left_title.as_str()),
        (mid, mid_title.as_str()),
        (right, right_title.as_str()),
    ] {
        let head = Rect::new(pane.x, pane.y, pane.w, PANE_TITLE_H);
        let shown = ellipsize(frame, title, app.fonts.ui_small, (pane.w - 16.0).max(0.0));
        ui_text_small(frame, app, pane.x + 8.0, head, &shown, p.text_muted, pane);
        frame.rect(Rect::new(pane.x, head.bottom(), pane.w, 1.0), p.separator);
    }
    let left_body = Rect::new(
        left.x,
        left.y + PANE_TITLE_H + 1.0,
        left.w,
        (left.h - PANE_TITLE_H - 1.0).max(0.0),
    );
    let mid_body = Rect::new(
        mid.x,
        mid.y + PANE_TITLE_H + 1.0,
        mid.w,
        (mid.h - PANE_TITLE_H - 1.0).max(0.0),
    );
    let right_body = Rect::new(
        right.x,
        right.y + PANE_TITLE_H + 1.0,
        right.w,
        (right.h - PANE_TITLE_H - 1.0).max(0.0),
    );
    dialog.scroll_area = mid_body;

    let lh = app.fonts.line_height;
    if rev.loading {
        dialog.max_scroll = 0.0;
        dialog.scroll = 0.0;
        let row = Rect::new(
            mid_body.x + 12.0,
            mid_body.y + 12.0,
            (mid_body.w - 24.0).max(0.0),
            20.0,
        );
        let text = t!("git-merge-dialog-loading");
        ui_text_small(frame, app, row.x, row, text, p.text_muted, mid_body);
    } else if let Some(error) = &rev.error {
        dialog.max_scroll = 0.0;
        dialog.scroll = 0.0;
        let row = Rect::new(
            mid_body.x + 12.0,
            mid_body.y + 12.0,
            (mid_body.w - 24.0).max(0.0),
            20.0,
        );
        let shown = ellipsize(frame, error, app.fonts.ui_small, row.w);
        ui_text_small(frame, app, row.x, row, &shown, p.error, mid_body);
    } else {
        let total = rev.result.len_lines();
        let max_scroll = (total as f32 * lh - mid_body.h).max(0.0);
        dialog.max_scroll = max_scroll;
        dialog.scroll = dialog.scroll.clamp(0.0, max_scroll);
        let scroll = dialog.scroll;
        let scroll_line = scroll / lh;
        let first_row = scroll_line.floor().max(0.0) as usize;
        let frac = scroll_line - first_row as f32;
        let visible = (mid_body.h / lh).ceil() as usize + 2;
        let digits = total.to_string().len().max(2) as f32;
        let gutter_w = (digits * app.metrics.cell + CODE_PAD * 2.0).round();
        let text_x = mid_body.x + gutter_w + CODE_PAD;
        let text_body = Rect::new(
            text_x,
            mid_body.y,
            (mid_body.right() - CODE_PAD - text_x).max(0.0),
            mid_body.h,
        );
        let gutter_rect = Rect::new(mid_body.x, mid_body.y, gutter_w, mid_body.h);
        let max_chars = (text_body.w / app.metrics.cell).floor().max(0.0) as usize + 4;

        // 结果一栏：按行绘制底色、行号和文字。
        let first = (scroll / lh).floor().max(0.0) as usize;
        for line in first..(first + visible).min(total) {
            let y = mid_body.y + line as f32 * lh - scroll;
            let band = Rect::new(mid_body.x, y, mid_body.w, lh);
            if band.bottom() <= mid_body.y || band.y >= mid_body.bottom() {
                continue;
            }
            if let Some((_, Some(part))) = conflict_at(&rev.conflicts, line) {
                let color = match part {
                    Part::Marker => p.error.alpha(0.18),
                    Part::Ours => p.diff_modified.line,
                    Part::Base => p.diff_deleted.line,
                    Part::Theirs => p.diff_added.line,
                };
                frame.rect_clipped(band, 0.0, color, mid_body);
            }
            let baseline = baseline_in(band, app.metrics.mono.ascent, app.metrics.mono.descent);
            let number = (line + 1).to_string();
            let number_x = gutter_w - CODE_PAD - number.chars().count() as f32 * app.metrics.cell;
            frame.text(
                Font::mono(app.fonts.code),
                (mid_body.x + number_x, baseline),
                &number,
                p.gutter_text,
                gutter_rect,
            );
            let shown = line_text(&rev.result, line, max_chars);
            frame.text(
                Font::mono(app.fonts.code),
                (text_x, baseline),
                &shown,
                p.text,
                text_body,
            );
        }
        // 冲突段：可点击选中，并画出描边和选中标记。
        for (i, conflict) in rev.conflicts.iter().enumerate() {
            let y0 = mid_body.y + conflict.start as f32 * lh - scroll;
            let y1 = mid_body.y + (conflict.end + 1) as f32 * lh - scroll;
            let top = y0.max(mid_body.y);
            let bottom = y1.min(mid_body.bottom());
            if bottom > top {
                hits.push((
                    Rect::new(mid_body.x, top, mid_body.w, bottom - top),
                    DialogHit::Conflict(i),
                ));
                if rev.selected == Some(i) {
                    frame.rect_clipped(
                        Rect::new(mid_body.x, top, 3.0, bottom - top),
                        0.0,
                        p.accent,
                        mid_body,
                    );
                }
            }
        }
        // 两侧：按结果顶行对齐滚动，并标出各段冲突在那一侧的行。
        for (side, body) in [(0, left_body), (1, right_body)] {
            let (top, align) = match &rev.aligned {
                Some(aligned) => {
                    let start = aligned[side].side_line(first_row);
                    let end = aligned[side].side_line(first_row + 1);
                    (
                        start as f64 + frac as f64 * (end as f64 - start as f64),
                        Some(&aligned[side]),
                    )
                }
                None => (first_row as f64 + frac as f64, None),
            };
            draw_side_pane(app, frame, p, body, side, rev, top, align);
        }
    }

    // 底栏：接受左侧、接受右侧，右侧应用更改。
    let footer = Rect::new(card.x, card.bottom() - DLG_FOOTER, card.w, DLG_FOOTER);
    frame.rect(Rect::new(footer.x, footer.y, footer.w, 1.0), p.separator);
    let y = footer.y + (DLG_FOOTER - SETTINGS_CONTROL_H) / 2.0;
    let can_accept = ready && !rev.conflicts.is_empty() && rev.selected.is_some();
    let mut x = card.x + DLG_PAD;
    for (hit, text) in [
        (
            DialogHit::AcceptConflict(Pick::Ours),
            t!("git-merge-accept-left"),
        ),
        (
            DialogHit::AcceptConflict(Pick::Theirs),
            t!("git-merge-accept-right"),
        ),
    ] {
        let w = fitted_button_w(frame, app.fonts.ui, text);
        let rect = Rect::new(x, y, w, SETTINGS_CONTROL_H);
        x = rect.x + w + 8.0;
        let hovered = can_accept && dialog.hover == Some(hit.clone());
        draw_action_button(
            app,
            frame,
            rect,
            text,
            ButtonRole::Normal,
            can_accept,
            hovered,
        );
        if can_accept {
            hits.push((rect, hit));
        }
    }
    let apply_text = t!("git-merge-apply-changes");
    let apply_w = fitted_button_w(frame, app.fonts.ui, apply_text);
    let apply_rect = Rect::new(
        card.right() - DLG_PAD - apply_w,
        y,
        apply_w,
        SETTINGS_CONTROL_H,
    );
    if let Some(error) = &dialog.error {
        let room = (apply_rect.x - 8.0 - x).max(0.0);
        if room > 24.0 {
            let row = Rect::new(x, footer.y, room, footer.h);
            let shown = ellipsize(frame, error, app.fonts.ui_small, room);
            ui_text_small(frame, app, row.x, row, &shown, p.error, card);
        }
    }
    let hovered = ready && dialog.hover == Some(DialogHit::ApplyChanges);
    draw_action_button(
        app,
        frame,
        apply_rect,
        apply_text,
        ButtonRole::Primary,
        ready,
        hovered,
    );
    if ready {
        hits.push((apply_rect, DialogHit::ApplyChanges));
    }
    dialog.hits = hits;
}

/// 一条小按钮：浅灰底、文字居中，悬停时加深。
#[allow(clippy::too_many_arguments)]
fn draw_small_button(
    app: &App,
    frame: &mut Frame<'_>,
    p: &Palette,
    rect: Rect,
    text: &str,
    hovered: bool,
    enabled: bool,
    clip: Rect,
) {
    let (fill, ink) = if !enabled {
        (p.hover.alpha(0.4), p.text_dim)
    } else if hovered {
        (p.selected_inactive, p.text)
    } else {
        (p.hover, p.text)
    };
    frame.rounded(rect, RADIUS_ROW, fill);
    let size = app.fonts.ui_small;
    let w = frame.measure(Font::ui(size), text);
    let x = (rect.x + (rect.w - w) / 2.0).round();
    ui_text_small(frame, app, x, rect, text, ink, clip);
}

/// 返回 `path` 相对仓库根目录的路径；不在仓库中或取不到相对路径时原样返回。
fn relative_path<'a>(app: &App, path: &'a std::path::Path) -> &'a std::path::Path {
    (app.git.root.as_deref())
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
}

/// 返回 `line` 所在冲突的下标和部分；不在冲突中时返回 `None`。
fn conflict_at(conflicts: &[Conflict], line: usize) -> Option<(usize, Option<Part>)> {
    for (i, conflict) in conflicts.iter().enumerate() {
        if line < conflict.start {
            break;
        }
        if line <= conflict.end {
            return Some((i, part_of(conflict, line)));
        }
    }
    None
}

/// 把第 `line` 行展开为可绘制的文字：去掉换行符，制表符按 4 列展开，最多取 `max_chars` 个字符。
fn line_text(rope: &Rope, line: usize, max_chars: usize) -> String {
    if line >= rope.len_lines() {
        return String::new();
    }
    let mut out = String::new();
    let mut col = 0usize;
    for c in rope.line(line).chars() {
        if c == '\n' || c == '\r' {
            break;
        }
        if c == '\t' {
            let next = (col / 4 + 1) * 4;
            for _ in col..next {
                out.push(' ');
            }
            col = next;
        } else {
            out.push(c);
            col += 1;
        }
        if col >= max_chars {
            break;
        }
    }
    out
}

/// 绘制三路合并的一侧：行号、冲突底色和文字。
#[allow(clippy::too_many_arguments)]
fn draw_side_pane(
    app: &App,
    frame: &mut Frame<'_>,
    p: &Palette,
    body: Rect,
    side: usize,
    rev: &Revisions,
    top: f64,
    align: Option<&SideAlign>,
) {
    let text: &Rope = if side == 0 { &rev.ours } else { &rev.theirs };
    let total = text.len_lines();
    let lh = app.fonts.line_height;
    let visible = (body.h / lh).ceil() as usize + 2;
    let first = top.floor().max(0.0) as usize;
    let digits = total.to_string().len().max(2) as f32;
    let gutter_w = (digits * app.metrics.cell + CODE_PAD * 2.0).round();
    let text_x = body.x + gutter_w + CODE_PAD;
    let text_body = Rect::new(
        text_x,
        body.y,
        (body.right() - CODE_PAD - text_x).max(0.0),
        body.h,
    );
    let gutter_rect = Rect::new(body.x, body.y, gutter_w, body.h);
    let max_chars = (text_body.w / app.metrics.cell).floor().max(0.0) as usize + 4;
    for line in first..(first + visible).min(total) {
        let y = body.y + (line as f64 - top) as f32 * lh;
        let band = Rect::new(body.x, y, body.w, lh);
        if band.bottom() <= body.y || band.y >= body.bottom() {
            continue;
        }
        let highlighted = align.and_then(|align| {
            align
                .blocks
                .iter()
                .enumerate()
                .find(|(_, range)| range.contains(&line))
                .map(|(i, _)| i)
        });
        if let Some(i) = highlighted {
            let shade = if side == 0 {
                p.diff_modified
            } else {
                p.diff_added
            };
            let color = if rev.selected == Some(i) {
                shade.head
            } else {
                shade.line
            };
            frame.rect_clipped(band, 0.0, color, body);
        }
        let baseline = baseline_in(band, app.metrics.mono.ascent, app.metrics.mono.descent);
        let number = (line + 1).to_string();
        let number_x = gutter_w - CODE_PAD - number.chars().count() as f32 * app.metrics.cell;
        frame.text(
            Font::mono(app.fonts.code),
            (body.x + number_x, baseline),
            &number,
            p.gutter_text,
            gutter_rect,
        );
        let shown = line_text(text, line, max_chars);
        frame.text(
            Font::mono(app.fonts.code),
            (text_x, baseline),
            &shown,
            p.text,
            text_body,
        );
    }
}
