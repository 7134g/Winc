//! 语义标记的语言适配：通用映射保持语言中立，这里集中处理各语言的偏差和源码分析。

mod go;

use ropey::Rope;
use winc_syntax::TokenKind;

/// 语义标记携带的修饰符，只保留影响着色的几位。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Modifiers {
    /// 是否带 `defaultLibrary` 修饰符，即语言内建符号。
    pub(super) default_library: bool,
    /// 是否带 `readonly` 修饰符，即常量。
    pub(super) readonly: bool,
    /// 是否带 `static` 修饰符，即包级变量。
    pub(super) static_: bool,
    /// 是否带 gopls 的 `number` 修饰符；其他语言的同名自定义修饰符由各自适配器解释。
    pub(super) number: bool,
}

/// 按语言保存的源码分析。
#[derive(Debug)]
enum Analysis {
    Go(go::Analysis),
}

/// 一份按文本版本缓存的源码分析；没有源码启发式的语言不缓存。
#[derive(Debug)]
pub(super) struct Source {
    language: &'static str,
    revision: u64,
    chars: Vec<char>,
    analysis: Analysis,
}

impl Source {
    /// 为需要源码分析的语言建立分析；没有适配器的语言返回 `None`。
    pub(super) fn build(language: &'static str, rope: &Rope, revision: u64) -> Option<Self> {
        match language {
            "go" => {
                let chars: Vec<char> = rope.chars().collect();
                let analysis = Analysis::Go(go::analyze(&chars));
                Some(Self {
                    language,
                    revision,
                    chars,
                    analysis,
                })
            }
            _ => None,
        }
    }

    /// 是否属于同一语言和文本版本。
    pub(super) fn matches(&self, language: &str, revision: u64) -> bool {
        self.language == language && self.revision == revision
    }

    /// 分析所用文本的版本。
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    /// 按源码结构修正单个语义标记的类别。
    pub(super) fn classify(&self, start: usize, end: usize, kind: TokenKind) -> TokenKind {
        match &self.analysis {
            Analysis::Go(analysis) => go::classify(analysis, &self.chars, start, end, kind),
        }
    }
}

/// 把语言特有的 LSP 类型和修饰符差异叠在通用映射结果上。
pub(super) fn adjust_kind(
    language: &str,
    name: &str,
    mods: Modifiers,
    kind: TokenKind,
) -> TokenKind {
    match language {
        "go" => go::adjust_kind(name, mods, kind),
        _ => kind,
    }
}
