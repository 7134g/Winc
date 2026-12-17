//! Go 函数声明中的接收者和命名返回值。
//!
//! gopls 把这些符号都报成普通的 `variable`，这里按函数签名找出它们的名字和作用范围，
//! 再在语义标记解码时换成主题中的接收者或参数颜色。

use std::collections::HashSet;
use std::ops::Range;

use winc_syntax::TokenKind;

use super::Modifiers;

/// 一个 Go 函数声明或函数字面量，范围是字符下标。
#[derive(Debug, PartialEq, Eq)]
struct Function {
    /// 接收者变量名，没有名字或不是方法时为 `None`。
    receiver: Option<String>,
    /// 参数变量名。
    params: Vec<String>,
    /// 命名返回值变量名。
    results: Vec<String>,
    /// 从 `func` 到函数体结尾的范围。
    scope: Range<usize>,
}

/// 短变量声明（`:=`）引入的变量及其作用范围，范围是字符下标。
#[derive(Debug, PartialEq, Eq)]
struct Binding {
    name: String,
    scope: Range<usize>,
}

/// 一个 Go 文件的函数签名和短变量声明。
#[derive(Debug, Default)]
pub(super) struct Analysis {
    functions: Vec<Function>,
    temporaries: Vec<Binding>,
}

/// Go 关键字不能作为返回值的变量名。
const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ident,
    Punct(char),
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Token {
    start: usize,
    end: usize,
    kind: Kind,
}

/// 找出 `source` 中的 Go 函数签名和短变量声明。
pub(super) fn analyze(source: &[char]) -> Analysis {
    let tokens = lex(source);
    let mut functions = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Ident
            && is_word(source, token, "func")
            && let Some(function) = parse_function(source, &tokens, index)
        {
            functions.push(function);
        }
    }
    let temporaries = short_variables(source, &tokens, &functions);
    Analysis {
        functions,
        temporaries,
    }
}

/// 把 Go 特有的 LSP 标记映射叠在通用映射结果上。
pub(super) fn adjust_kind(name: &str, mods: Modifiers, kind: TokenKind) -> TokenKind {
    use TokenKind as K;
    match (name, kind) {
        ("variable", K::Builtin) if mods.default_library && mods.readonly => K::Keyword,
        // 预声明基础类型与数值命名类型共用 enum 槽位，使 Go 的基础类型保持同一种颜色。
        ("type", K::Builtin) if mods.default_library => K::Enum,
        ("type", K::Type) if mods.number => K::Enum,
        ("builtinType", K::Builtin | K::Type) => K::Enum,
        _ => kind,
    }
}

/// 把位于函数作用域内的接收者、命名返回值以及短变量声明换到对应类别。
pub(super) fn classify(
    analysis: &Analysis,
    source: &[char],
    start: usize,
    end: usize,
    kind: TokenKind,
) -> TokenKind {
    if !matches!(kind, TokenKind::Variable | TokenKind::Parameter) {
        return kind;
    }
    let Some(slice) = source.get(start..end) else {
        return kind;
    };
    let is_name = |name: &str| slice.iter().copied().eq(name.chars());
    let mut best: Option<(usize, TokenKind)> = None;
    let mut consider = |scope: &Range<usize>, kind: TokenKind| {
        if scope.start > start || end > scope.end {
            return;
        }
        let len = scope.end - scope.start;
        if best.is_none_or(|(best_len, _)| len <= best_len) {
            best = Some((len, kind));
        }
    };
    for function in &analysis.functions {
        if function.receiver.as_deref().is_some_and(is_name) {
            consider(&function.scope, TokenKind::Receiver);
        } else if function.results.iter().any(|name| is_name(name)) {
            consider(&function.scope, TokenKind::Parameter);
        }
    }
    for binding in &analysis.temporaries {
        if is_name(&binding.name) {
            consider(&binding.scope, TokenKind::Temporary);
        }
    }
    best.map_or(kind, |(_, kind)| kind)
}

fn lex(source: &[char]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let c = source[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && source.get(i + 1) == Some(&'/') {
            i += 2;
            while i < source.len() && source[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && source.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < source.len() && !(source[i] == '*' && source[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(source.len());
            continue;
        }
        if c == '"' || c == '\'' || c == '`' {
            i += 1;
            while i < source.len() {
                let ch = source[i];
                if c != '`' && ch == '\\' {
                    i += 2;
                    continue;
                }
                i += 1;
                if ch == c {
                    break;
                }
            }
            continue;
        }
        if is_ident_start(c) {
            let start = i;
            i += 1;
            while i < source.len() && is_ident_continue(source[i]) {
                i += 1;
            }
            tokens.push(Token {
                start,
                end: i,
                kind: Kind::Ident,
            });
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < source.len()
                && (source[i].is_ascii_alphanumeric() || matches!(source[i], '_' | '.'))
            {
                i += 1;
            }
            tokens.push(Token {
                start,
                end: i,
                kind: Kind::Other,
            });
            continue;
        }
        tokens.push(Token {
            start: i,
            end: i + 1,
            kind: Kind::Punct(c),
        });
        i += 1;
    }
    tokens
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn text(source: &[char], token: &Token) -> String {
    source[token.start..token.end].iter().collect()
}

fn is_word(source: &[char], token: &Token, word: &str) -> bool {
    source
        .get(token.start..token.end)
        .is_some_and(|slice| slice.iter().copied().eq(word.chars()))
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

fn is_punct(token: Option<&Token>, ch: char) -> bool {
    token.is_some_and(|token| token.kind == Kind::Punct(ch))
}

fn matching(tokens: &[Token], open: usize, left: char, right: char) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind == Kind::Punct(left) {
            depth += 1;
        } else if token.kind == Kind::Punct(right) {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn parse_function(source: &[char], tokens: &[Token], at: usize) -> Option<Function> {
    let mut next = at + 1;
    let receiver;
    let params_open;
    if is_punct(tokens.get(next), '(') {
        let close = matching(tokens, next, '(', ')')?;
        if tokens
            .get(close + 1)
            .is_some_and(|token| token.kind == Kind::Ident)
            && is_punct(tokens.get(close + 2), '(')
        {
            // 方法：第一组括号是接收者，后面是方法名和参数表。
            receiver = receiver_name(source, &tokens[next + 1..close]);
            params_open = close + 2;
        } else {
            // 函数字面量：括号内是参数表。
            receiver = None;
            params_open = next;
        }
    } else if tokens
        .get(next)
        .is_some_and(|token| token.kind == Kind::Ident)
    {
        // 具名函数：函数名后可带类型参数，再是参数表。
        next += 1;
        if is_punct(tokens.get(next), '[') {
            let close = matching(tokens, next, '[', ']')?;
            next = close + 1;
        }
        if !is_punct(tokens.get(next), '(') {
            return None;
        }
        receiver = None;
        params_open = next;
    } else {
        return None;
    }
    let params_close = matching(tokens, params_open, '(', ')')?;
    let params = result_names(source, &tokens[params_open + 1..params_close]);
    let mut after = params_close + 1;
    let mut results = Vec::new();
    let body = if is_punct(tokens.get(after), '(') {
        let close = matching(tokens, after, '(', ')')?;
        results = result_names(source, &tokens[after + 1..close]);
        after = close + 1;
        is_punct(tokens.get(after), '{').then_some(after)?
    } else if is_punct(tokens.get(after), '{') {
        after
    } else {
        find_body(source, tokens, after)?
    };
    let close = matching(tokens, body, '{', '}').unwrap_or(tokens.len().saturating_sub(1));
    let end = tokens.get(close).map_or(source.len(), |token| token.end);
    Some(Function {
        receiver,
        params,
        results,
        scope: tokens[at].start..end,
    })
}

fn receiver_name(source: &[char], tokens: &[Token]) -> Option<String> {
    let first = tokens.first()?;
    if first.kind != Kind::Ident {
        return None;
    }
    let name = text(source, first);
    if is_keyword(&name) || tokens.len() < 2 {
        return None;
    }
    Some(name)
}

fn result_names(source: &[char], tokens: &[Token]) -> Vec<String> {
    let mut entries: Vec<&[Token]> = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Punct('(' | '[' | '{') => depth += 1,
            Kind::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Kind::Punct(',') if depth == 0 => {
                entries.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    entries.push(&tokens[start..]);

    let mut pending = Vec::new();
    let mut names = Vec::new();
    for entry in entries {
        let Some(first) = entry.first() else {
            continue;
        };
        if first.kind != Kind::Ident {
            pending.clear();
            continue;
        }
        let first_text = text(source, first);
        if is_keyword(&first_text) {
            pending.clear();
            continue;
        }
        if entry.len() == 1 {
            pending.push(first_text);
            continue;
        }
        let second = &entry[1];
        let named = match second.kind {
            // 紧邻的 `.` 是限定类型名 `pkg.Type`，隔开的是变参 `x ...T`。
            Kind::Punct('.') => first.end != second.start,
            // 紧邻的 `[` 是泛型类型；隔了空白的 `[` 是数组或切片类型。
            Kind::Punct('[') => first.end != second.start,
            _ => true,
        };
        if named {
            names.append(&mut pending);
            names.push(first_text);
        } else {
            pending.clear();
        }
    }
    names
}

/// 找出由 `:=` 新声明的变量及其所在的块。
///
/// 已出现在函数参数、接收者、命名返回值或外层块中的名字是重新赋值，不算新变量。
fn short_variables(source: &[char], tokens: &[Token], functions: &[Function]) -> Vec<Binding> {
    let mut closes = vec![None; tokens.len()];
    let mut stack = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Punct('{') {
            stack.push(index);
        } else if token.kind == Kind::Punct('}')
            && let Some(open) = stack.pop()
        {
            closes[open] = Some(index);
        }
    }

    let mut bindings = Vec::new();
    let mut braces: Vec<usize> = Vec::new();
    let mut frames: Vec<HashSet<String>> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].kind == Kind::Punct('{') {
            braces.push(i);
            frames.push(HashSet::new());
            i += 1;
            continue;
        }
        if tokens[i].kind == Kind::Punct('}') {
            braces.pop();
            frames.pop();
            i += 1;
            continue;
        }
        if tokens[i].kind == Kind::Ident
            && is_word(source, &tokens[i], "var")
            && !is_punct(tokens.get(i + 1), '(')
        {
            let mut j = i + 1;
            while let Some(token) = tokens.get(j) {
                if token.kind != Kind::Ident {
                    break;
                }
                let name = text(source, token);
                if !is_keyword(&name)
                    && name != "_"
                    && let Some(frame) = frames.last_mut()
                {
                    frame.insert(name);
                }
                j += 1;
                if is_punct(tokens.get(j), ',') {
                    j += 1;
                } else {
                    break;
                }
            }
        }
        if tokens[i].kind == Kind::Punct(':')
            && tokens
                .get(i + 1)
                .is_some_and(|token| token.kind == Kind::Punct('=') && tokens[i].end == token.start)
        {
            let position = tokens[i].start;
            let mut names = Vec::new();
            let mut j = i;
            let mut expect_ident = true;
            while j > 0 {
                let previous = &tokens[j - 1];
                if expect_ident {
                    if previous.kind != Kind::Ident {
                        break;
                    }
                    let name = text(source, previous);
                    if is_keyword(&name) {
                        break;
                    }
                    if name != "_" {
                        names.push(name);
                    }
                    j -= 1;
                    expect_ident = false;
                } else if is_punct(Some(previous), ',') {
                    j -= 1;
                    expect_ident = true;
                } else {
                    break;
                }
            }
            let signature = functions
                .iter()
                .filter(|function| {
                    function.scope.start <= position && position <= function.scope.end
                })
                .min_by_key(|function| function.scope.end - function.scope.start);
            let in_signature = |name: &str| {
                signature.is_some_and(|function| {
                    function.receiver.as_deref() == Some(name)
                        || function.params.iter().any(|param| param == name)
                        || function.results.iter().any(|result| result == name)
                })
            };
            let Some(scope) = braces
                .last()
                .and_then(|&open| closes[open].map(|close| tokens[open].start..tokens[close].end))
            else {
                continue;
            };
            for name in names {
                if in_signature(&name) || frames.iter().any(|frame| frame.contains(&name)) {
                    continue;
                }
                if let Some(frame) = frames.last_mut() {
                    frame.insert(name.clone());
                }
                bindings.push(Binding {
                    name,
                    scope: scope.clone(),
                });
            }
        }
        i += 1;
    }
    bindings
}

fn find_body(source: &[char], tokens: &[Token], start: usize) -> Option<usize> {
    let mut i = start;
    while i < tokens.len() {
        match tokens[i].kind {
            Kind::Punct('{') => {
                let type_block = i
                    .checked_sub(1)
                    .and_then(|index| tokens.get(index))
                    .is_some_and(|token| {
                        token.kind == Kind::Ident
                            && (is_word(source, token, "interface")
                                || is_word(source, token, "struct"))
                    });
                let close = matching(tokens, i, '{', '}')?;
                if type_block {
                    i = close + 1;
                    continue;
                }
                return Some(i);
            }
            Kind::Punct('(') => i = matching(tokens, i, '(', ')')? + 1,
            Kind::Punct('[') => i = matching(tokens, i, '[', ']')? + 1,
            Kind::Punct(')' | ']' | ',' | '=' | '}' | ';') => return None,
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_go_receivers_and_named_results() {
        let source: Vec<char> = r#"
func (r *Service) Handle(id pkg.ID) (ok bool, count bool, names, labels []string, err error) {
    var value = 1
    ok = true
}
func Plain() (int, string) { return 1, "" }
func (r *T) M() (x int) { x = 1 }
"#
        .chars()
        .collect();
        let analysis = analyze(&source);
        let functions = &analysis.functions;
        assert_eq!(functions.len(), 3);
        assert_eq!(functions[0].receiver.as_deref(), Some("r"));
        assert_eq!(functions[0].params, ["id"]);
        assert_eq!(
            functions[0].results,
            ["ok", "count", "names", "labels", "err"]
        );
        assert_eq!(functions[1].receiver, None);
        assert!(functions[1].results.is_empty());
        assert_eq!(functions[2].receiver.as_deref(), Some("r"));
        assert_eq!(functions[2].results, ["x"]);
    }

    #[test]
    fn finds_short_declared_temporaries_but_not_existing_names() {
        let source: Vec<char> = r#"
func f(input int) (err error) {
    var total = 1
    if label, _ := lookup(); label != nil {
        err = nil
    }
    first, err := compute()
    total, second := pair()
    _ = total
    _ = first
    _ = second
    return
}
"#
        .chars()
        .collect();
        let analysis = analyze(&source);
        let names: Vec<&str> = analysis
            .temporaries
            .iter()
            .map(|binding| binding.name.as_str())
            .collect();
        assert_eq!(names, ["label", "first", "second"]);
        let kinds_of = |word: &str| -> Vec<TokenKind> {
            lex(&source)
                .into_iter()
                .filter(|token| token.kind == Kind::Ident && text(&source, token) == word)
                .map(|token| {
                    classify(
                        &analysis,
                        &source,
                        token.start,
                        token.end,
                        TokenKind::Variable,
                    )
                })
                .collect()
        };
        assert_eq!(
            kinds_of("label"),
            [TokenKind::Temporary, TokenKind::Temporary]
        );
        assert_eq!(
            kinds_of("err"),
            [
                TokenKind::Parameter,
                TokenKind::Parameter,
                TokenKind::Parameter
            ]
        );
        assert_eq!(
            kinds_of("first"),
            [TokenKind::Temporary, TokenKind::Temporary]
        );
        assert_eq!(
            kinds_of("total"),
            [
                TokenKind::Variable,
                TokenKind::Variable,
                TokenKind::Variable
            ]
        );
        assert_eq!(
            kinds_of("second"),
            [TokenKind::Temporary, TokenKind::Temporary]
        );
    }
}
