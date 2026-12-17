//! 把服务器返回的语义标记解码为行内字符范围。

use std::sync::Arc;

use ropey::Rope;
use winc_lsp::{Position, PositionEncoding, SemanticOptions, SemanticTokens};
use winc_syntax::{Token, TokenKind};

use super::languages::{self, Modifiers, Source};
use super::{Cache, LineToken};

/// 校验增量的界限后在原数组上合并。多个编辑的位置均以原数组为准。
fn delta_data(previous: &[u32], mut edits: Vec<winc_lsp::SemanticEdit>) -> Option<Vec<u32>> {
    edits.sort_by_key(|edit| edit.start);
    let mut check = 0_usize;
    let mut deleted = 0_usize;
    let mut inserted = 0_usize;
    for edit in &edits {
        if edit.start < check {
            return None;
        }
        check = edit.start.checked_add(edit.delete)?;
        if check > previous.len() {
            return None;
        }
        deleted += edit.delete;
        inserted = inserted.checked_add(edit.data.len())?;
    }
    let len = (previous.len() - deleted).checked_add(inserted)?;
    let mut data = Vec::with_capacity(len);
    let mut from = 0;
    for edit in edits {
        data.extend_from_slice(&previous[from..edit.start]);
        from = edit.start + edit.delete;
        data.extend(edit.data);
    }
    data.extend_from_slice(&previous[from..]);
    Some(data)
}

/// 解码语义标记所需的文本和服务器上下文。
pub(super) struct DecodeInput<'a> {
    pub(super) options: &'a SemanticOptions,
    pub(super) rope: &'a Rope,
    pub(super) language: &'static str,
    pub(super) encoding: PositionEncoding,
    pub(super) revision: u64,
    pub(super) keep_raw: bool,
    pub(super) source: &'a mut Option<Arc<Source>>,
}

/// 将压缩的相对位置解码成行内字符范围，忽略无法映射样式的类别。
pub(super) fn decode(
    tokens: SemanticTokens,
    previous: Option<&[u32]>,
    input: DecodeInput<'_>,
) -> Option<Cache> {
    let DecodeInput {
        options,
        rope,
        language,
        encoding,
        revision,
        keep_raw,
        source,
    } = input;
    let (result_id, mut raw) = match tokens {
        SemanticTokens::Full { id, data } => (id, data),
        SemanticTokens::Delta { id, edits } => (id, delta_data(previous?, edits)?),
    };
    if !raw.len().is_multiple_of(5) {
        return None;
    }
    let bit = |name| {
        options
            .modifiers
            .iter()
            .position(|item| item == name)
            .and_then(|n| 1_u32.checked_shl(n as u32))
            .unwrap_or(0)
    };
    let builtin = bit("defaultLibrary");
    let readonly = bit("readonly");
    let static_ = bit("static");
    let number = bit("number");
    if !source
        .as_ref()
        .is_some_and(|cached| cached.matches(language, revision))
    {
        *source = Source::build(language, rope, revision).map(Arc::new);
    }
    let source = source.as_ref();
    let mut line = 0_usize;
    let mut col = 0_usize;
    let mut out: Vec<LineToken> = Vec::with_capacity(raw.len() / 5);
    for [down, offset, len, kind, bits] in raw.as_chunks::<5>().0 {
        line = line.checked_add(*down as usize)?;
        // 标记按行排列：行号超出当前文本（结果已经过时）时其后的也都超出。`offset` 此时取文末，
        // 不能据此判断。
        if line >= rope.len_lines() {
            break;
        }
        col = if *down == 0 {
            col.checked_add(*offset as usize)?
        } else {
            *offset as usize
        };
        let Some(name) = options.types.get(*kind as usize).map(String::as_str) else {
            continue;
        };
        let mods = Modifiers {
            default_library: bits & builtin != 0,
            readonly: bits & readonly != 0,
            static_: bits & static_ != 0,
            number: bits & number != 0,
        };
        let Some(base) = base_token_kind(name, mods) else {
            continue;
        };
        let kind = languages::adjust_kind(language, name, mods, base);
        let Some(start) = encoding.offset(
            rope,
            Position {
                line,
                character: col,
            },
        ) else {
            continue;
        };
        let Some(end) = encoding.offset(
            rope,
            Position {
                line,
                character: col.checked_add(*len as usize)?,
            },
        ) else {
            continue;
        };
        let line_start = rope.line_to_char(line);
        let (abs_start, abs_end) = (start, end);
        let kind = match source {
            Some(source) => source.classify(abs_start, abs_end, kind),
            None => kind,
        };
        let (start, end) = (abs_start - line_start, abs_end - line_start);
        if start < end
            && !out
                .last()
                .is_some_and(|last| last.line == line && last.token.end > start)
        {
            out.push(LineToken {
                line,
                token: Token { start, end, kind },
            });
        }
    }
    out.shrink_to_fit();
    let (result_id, raw) = if keep_raw && result_id.is_some() {
        raw.shrink_to_fit();
        (result_id, Some(Arc::new(raw)))
    } else {
        (None, None)
    };
    Some(Cache {
        revision,
        lines: rope.len_lines(),
        result_id,
        raw,
        tokens: out,
    })
}

/// 将服务器的标记类别和修饰符映射到语言中立的基础槽位。
///
/// `defaultLibrary` 的记号按内建着色，常量按 `constant`，包级变量按 `global`。其余扩展类别
/// 没有对应的槽位，保留词法着色：`label` 等没有固定的含义。语言特有的偏差由
/// [`languages::adjust_kind`] 叠加。
pub(super) fn base_token_kind(name: &str, mods: Modifiers) -> Option<TokenKind> {
    use TokenKind as K;
    Some(match name {
        "namespace" => K::Namespace,
        "parameter" => K::Parameter,
        "operator" => K::Operator,
        "variable" if mods.default_library => K::Builtin,
        "variable" if mods.readonly => K::Constant,
        "variable" if mods.static_ => K::Global,
        "variable" => K::Variable,
        "type" | "class" | "interface" | "struct" | "typeParameter" | "typeAlias" | "typedef"
        | "union" | "concept" | "builtinType"
            if mods.default_library =>
        {
            K::Builtin
        }
        "type" | "class" | "interface" | "struct" | "typeParameter" | "typeAlias" | "typedef"
        | "union" | "concept" | "builtinType" => K::Type,
        "enum" => K::Enum,
        "property" | "event" => K::Property,
        "enumMember" => K::Builtin,
        "function" | "method" | "macro" if mods.default_library => K::Builtin,
        "function" | "method" | "macro" => K::Function,
        "keyword" | "modifier" => K::Keyword,
        "comment" => K::Comment,
        "string" | "regexp" => K::String,
        "number" => K::Number,
        "decorator" => K::Decorator,
        _ => return None,
    })
}

/// 测试用：不带源码分析缓存地解码。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn decode_fresh(
    tokens: SemanticTokens,
    previous: Option<&[u32]>,
    options: &SemanticOptions,
    rope: &Rope,
    language: &'static str,
    encoding: PositionEncoding,
    revision: u64,
    keep_raw: bool,
) -> Option<Cache> {
    decode(
        tokens,
        previous,
        DecodeInput {
            options,
            rope,
            language,
            encoding,
            revision,
            keep_raw,
            source: &mut None,
        },
    )
}
