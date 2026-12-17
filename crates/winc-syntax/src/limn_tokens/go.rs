//! Go 语言在通用 limn 转换之外的着色补充。

use std::ops::Range;

use limn::TokenKind as L;

use super::{NO_BRACKETS, color, is_word};
use crate::TokenKind;

/// Go `package` 声明后等待包名的扫描状态。
#[derive(Debug, Default)]
pub(super) struct State {
    after_package: bool,
}

/// 处理 `package` 之后的下一个标识符，返回 `None` 表示按普通范围继续转换。
///
/// limn 把 Go 标识符报成 `L::Plain` 或 `L::Variable`，只能按范围逐个识别；范围内只有空白时
/// 继续等待下一个范围。
pub(super) fn package(
    source: &str,
    span: Range<usize>,
    raw: L,
    state: &mut State,
    emit: &mut impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
) -> Option<bool> {
    if state.after_package && raw != L::Comment && matches!(raw, L::Plain | L::Variable) {
        return Some(emit_package(source, span, state, emit));
    }
    if raw == L::Keyword && &source[span] == "package" {
        state.after_package = true;
    } else if state.after_package && raw != L::Comment {
        state.after_package = false;
    }
    None
}

/// 把 `package` 后第一个标识符标成包名。
fn emit_package(
    source: &str,
    span: Range<usize>,
    state: &mut State,
    emit: &mut impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
) -> bool {
    let bytes = source.as_bytes();
    let mut start = span.start;
    while start < span.end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    if start == span.end {
        return emit(span, None, 0);
    }
    state.after_package = false;
    if !is_word(bytes[start]) {
        return emit(span, None, 0);
    }
    let mut end = start + 1;
    while end < span.end && is_word(bytes[end]) {
        end += 1;
    }
    if start > span.start && !emit(span.start..start, None, 0) {
        return false;
    }
    if !emit(start..end, Some(TokenKind::Namespace), NO_BRACKETS) {
        return false;
    }
    end == span.end || emit(end..span.end, None, 0)
}

/// Go 常量中预声明的标识符按关键字着色，预声明基础类型与枚举共用槽位。
pub(super) fn language_color(token: &str, kind: L) -> Option<TokenKind> {
    match (kind, token) {
        (L::Constant, "nil" | "true" | "false" | "iota") => Some(TokenKind::Keyword),
        (L::Type, _) => Some(TokenKind::Enum),
        _ => color(kind),
    }
}
