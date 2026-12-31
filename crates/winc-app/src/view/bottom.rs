//! 底部统一工具窗（Git / Terminal）的页签行绘制。

use super::*;
use crate::layout::BottomTab;

/// 页签文字两侧的留白（逻辑像素）。
const TAB_PAD: f32 = 12.0;
/// 相邻页签之间的间距（逻辑像素）。
const TAB_GAP: f32 = 4.0;

/// 绘制底部统一工具窗的卡片底色、页签行和页签；内容由 Git 面板或终端自己绘制。
pub(in crate::view) fn draw_bottom_tool(app: &mut App, frame: &mut Frame<'_>) {
    let l = app.layout;
    if l.bottom_tool.w <= 0.0 || l.bottom_tool.h <= 0.0 || l.bottom_header.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let header = l.bottom_header;
    frame.surface(l.bottom_tool, p.editor_bg);
    frame.rect(
        Rect::new(header.x, header.bottom() - 1.0, header.w, 1.0),
        p.separator,
    );
    let mut x = header.x + 8.0;
    let mut hits = Vec::new();
    let size = app.fonts.ui_small;
    for tab in [BottomTab::Git, BottomTab::Terminal] {
        let label = tab.label();
        let text_w = frame.measure(Font::ui(size), &label);
        let w = text_w + 2.0 * TAB_PAD;
        let rect = Rect::new(x, header.y + 4.0, w, (header.h - 8.0).max(0.0));
        let active = app.git.panel.tab == tab;
        let hovered = app.pointer.hover == Hover::BottomTab(tab);
        if active {
            frame.rect_clipped(rect, RADIUS_ROW, p.selected_inactive, header);
        } else if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, header);
        }
        let color = if active { p.text } else { p.text_muted };
        ui_text_small(frame, app, rect.x + TAB_PAD, rect, &label, color, header);
        if active {
            let line = Rect::new(rect.x + TAB_PAD, header.bottom() - 2.0, text_w, 2.0);
            frame.rect_clipped(line, 1.0, p.accent, header);
        }
        hits.push((rect.intersect(header), tab));
        x = rect.right() + TAB_GAP;
    }
    app.hits.bottom_tabs = hits;
}
