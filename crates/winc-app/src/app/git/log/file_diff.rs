//! 一个文件的并排差异：两个版本之间，或某个版本与工作区之间；以及读取各版本文字的公共部分。
//!
//! 这些函数运行 `git` 或读取磁盘，都在后台线程调用。

use winc_editor::Encoding;
use winc_editor::encoding::TextEncoding;
use winc_editor::git::VersionContent;

use super::*;
use crate::app::git::merge::MergeReview;

/// 日志里一个文件打开成的视图。
pub(in crate::app) enum Prepared {
    /// 两个版本之间的并排差异。
    Diff(Box<DiffView>),
    /// 合并提交里两个父提交都改过的文件：三栏审阅，以及放不下三栏时显示的两栏差异。
    Review(Box<DiffView>, Box<MergeReview>),
}

/// 在后台准备日志里 `source` 打开的第 `file` 个文件。
///
/// 合并提交里合并结果既不同于第一个父提交、也不同于第二个父提交的文件给出三栏审阅；其余文件
/// （以及读不到、二进制、超大的文件）仍是两栏差异。
pub(in crate::app) fn prepare_log_file(
    git: &Git,
    source: &LogDiffSource,
    file: usize,
    indent_heuristic: bool,
) -> Result<Prepared, String> {
    let (old, new) = source.revs(file);
    let file = &source.files[file];
    let view = commit_diff(git, &source.root, old, new, file, indent_heuristic)?;
    Ok(match merge_review(git, source, file) {
        Some(review) => Prepared::Review(Box::new(view), Box::new(review)),
        None => Prepared::Diff(Box::new(view)),
    })
}

/// 合并提交里 `file` 的审阅内容：结果是合并提交中的版本，两侧是两个父提交的版本。
///
/// 不是恰有两个父提交的合并，或者结果与某一侧相同时返回 `None`：那样的文件只被一侧改过，两栏
/// 差异已经说明问题。读不到、二进制、超过 [`LARGE_FILE`] 时同样返回 `None`，由两栏差异给出
/// 原因。
fn merge_review(git: &Git, source: &LogDiffSource, file: &CommitFile) -> Option<MergeReview> {
    if !source.merge {
        return None;
    }
    let cancel = Cancel::default();
    let first = source.old.clone()?;
    let second = git
        .resolve_revision(&source.root, &format!("{}^2", source.new), &cancel)
        .ok()?;
    let from = file.from.clone().unwrap_or_else(|| file.path.clone());
    let wanted = [
        (first.as_str(), from.as_path()),
        (source.new.as_str(), file.path.as_path()),
        (second.as_str(), from.as_path()),
    ];
    let contents = git
        .contents_at(&source.root, &wanted, LARGE_FILE, &cancel)
        .ok()?;
    let name = winc_editor::display_name(&file.path);
    let texts: Vec<String> = contents
        .into_iter()
        .map(|content| stored_text(content, &name).ok().flatten())
        .collect::<Option<Vec<String>>>()?;
    let [first_side, result, second_side] = <[String; 3]>::try_from(texts).ok()?;
    if first_side == result || second_side == result {
        return None;
    }
    Some(MergeReview {
        root: source.root.clone(),
        oid: source.new.clone(),
        path: file.path.clone(),
        from,
        parents: [first, second],
        texts: [first_side, second_side],
    })
}

/// 读取文件 `path` 在版本 `rev` 中的文字；该版本中没有这个文件时为 `None`。
///
/// 读取失败、超过 [`LARGE_FILE`] 或是二进制内容时返回说明原因的文字，`name` 为其中的文件名。
/// 运行 `git`，应在后台线程调用。
pub(in crate::app) fn revision_text(
    git: &Git,
    (root, rev, path): (&Path, &str, &Path),
    name: &str,
    cancel: &Cancel,
) -> Result<Option<String>, String> {
    let bytes = git
        .content_at(root, rev, path, cancel)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e))?;
    bytes
        .map(|b| checked_text(&b, name).map(|(text, _)| text))
        .transpose()
}

/// 读取工作区中的文件 `path` 的文字和编码；限制同 [`revision_text`]。读取磁盘，应在后台线程
/// 调用。
pub(in crate::app) fn worktree_text(
    path: &Path,
    name: &str,
) -> Result<(String, TextEncoding), String> {
    let bytes = winc_backend::fs::read(path)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e.to_string()))?;
    let (text, encoding) = checked_text(&bytes, name)?;
    Ok((text, TextEncoding::new(encoding)))
}

/// 把文件内容 `bytes` 解码为文字和识别出的编码；超过 [`LARGE_FILE`] 或是二进制内容时返回说明
/// 原因的文字。
fn checked_text(bytes: &[u8], name: &str) -> Result<(String, Encoding), String> {
    if bytes.len() as u64 > LARGE_FILE {
        return Err(t!("git-diff-too-large", name = name));
    }
    if looks_binary(bytes) {
        return Err(t!("git-diff-binary", name = name));
    }
    Ok(decode_unknown(bytes))
}

/// 在后台准备一个文件在两个版本之间的差异，见 [`commit_diffs`]。
pub(in crate::app) fn commit_diff(
    git: &Git,
    root: &Path,
    old_rev: Option<&str>,
    new_rev: &str,
    file: &CommitFile,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let mut view = Err(t!("git-run-failed").to_owned());
    let files = std::slice::from_ref(file);
    commit_diffs(
        git,
        root,
        (old_rev, new_rev),
        files,
        indent_heuristic,
        &Cancel::default(),
        |_, v| view = v,
    );
    view
}

/// 在后台准备 `files` 中各文件在两个版本之间的差异，按顺序每准备好一个交给 `each`。
///
/// 左侧为 `old` 中的版本（重命名的文件取旧路径；`None` 表示根提交之前，内容为空），右侧为
/// `new` 中的版本。两侧都取仓库中保存的内容（[`Git::contents_at`]），不套用检出时的转换，同
/// `git show`；全部文件的读取只启动少数几个 `git`。读取失败时每个文件都得到失败的原因；
/// 超过 [`LARGE_FILE`] 或是二进制内容的文件得到说明原因的文字。运行 `git`，应在后台线程调用。
pub(in crate::app) fn commit_diffs(
    git: &Git,
    root: &Path,
    (old, new): (Option<&str>, &str),
    files: &[CommitFile],
    indent_heuristic: bool,
    cancel: &Cancel,
    mut each: impl FnMut(&CommitFile, Result<DiffView, String>),
) {
    let old_path = |file: &CommitFile| file.from.clone().unwrap_or_else(|| file.path.clone());
    let paths: Vec<(PathBuf, PathBuf)> = (files.iter())
        .map(|f| (old_path(f), f.path.clone()))
        .collect();
    let mut wanted: Vec<(&str, &Path)> = Vec::with_capacity(files.len() * 2);
    for (from, to) in &paths {
        if let Some(old) = old {
            wanted.push((old, from));
        }
        wanted.push((new, to));
    }
    let read = git.contents_at(root, &wanted, LARGE_FILE, cancel);
    let mut contents = match read {
        Ok(contents) => contents.into_iter(),
        Err(e) => {
            for file in files {
                let name = winc_editor::display_name(&file.path);
                each(
                    file,
                    Err(t!("git-read-file-failed", name = &*name, error = &*e)),
                );
            }
            return;
        }
    };
    for (file, (from, _)) in files.iter().zip(&paths) {
        let name = winc_editor::display_name(&file.path).into_owned();
        let old_text = match old {
            Some(_) => stored_text(contents.next().unwrap_or_default(), &name),
            None => Ok(None),
        };
        let new_text = stored_text(contents.next().unwrap_or_default(), &name);
        let view = old_text.and_then(|old_text| {
            let new_text = new_text?;
            Ok(revisions_view(
                root,
                (old, new),
                (from, file),
                (old_text, new_text),
                indent_heuristic,
            ))
        });
        each(file, view);
    }
}

/// 把批量读到的一个版本解码为文字：没有该文件时为 `None`；超过 [`LARGE_FILE`] 或是二进制
/// 内容时返回说明原因的文字。
fn stored_text(content: VersionContent, name: &str) -> Result<Option<String>, String> {
    match content {
        VersionContent::Absent => Ok(None),
        VersionContent::TooLarge(_) => Err(t!("git-diff-too-large", name = name)),
        VersionContent::Bytes(bytes) => checked_text(&bytes, name).map(|(text, _)| Some(text)),
    }
}

/// 两个版本之间的差异：左侧为 `old` 中的 `from`（`None` 表示根提交之前），右侧为 `new` 中的
/// 文件 `file.path`；`texts` 是两侧的文字，该版本中没有这个文件时为 `None`。
fn revisions_view(
    root: &Path,
    (old, new): (Option<&str>, &str),
    (from, file): (&Path, &CommitFile),
    (old_text, new_text): (Option<String>, Option<String>),
    indent_heuristic: bool,
) -> DiffView {
    let name = winc_editor::display_name(&file.path);
    let language = winc_syntax::detect(&name);
    let side_title = |oid: Option<&str>, present: bool| match (oid, present) {
        (Some(oid), true) => short(oid).to_owned(),
        (Some(oid), false) => t!("git-diff-side-commit-missing", commit = short(oid)),
        (None, _) => t!("git-diff-side-before-root").to_owned(),
    };
    let blame = |rev: &str, path: &Path| BlameSource {
        root: root.to_path_buf(),
        path: path.to_path_buf(),
        rev: Some(rev.to_owned()),
        text_encoding: None,
    };
    let mut old_side = DiffSide::new(
        side_title(old, old_text.is_some()),
        old_text.as_deref().unwrap_or(""),
        None,
        language,
    )
    .with_missing(old.is_some() && old_text.is_none());
    if let Some(rev) = old {
        old_side = old_side.with_blame(blame(rev, from));
    }
    let mut view = DiffView::new_with(
        old_side,
        DiffSide::new(
            side_title(Some(new), new_text.is_some()),
            new_text.as_deref().unwrap_or(""),
            None,
            language,
        )
        .with_missing(new_text.is_none())
        .with_blame(blame(new, &file.path)),
        indent_heuristic,
    );
    view.snapshot_path = Some(file.path.clone());
    view
}

/// 文件 `path` 在版本 `rev` 里与工作区里的并排差异：左边是该版本，右边是磁盘上的内容。
pub(super) fn local_diff(
    git: &Git,
    root: &Path,
    rev: &str,
    path: &Path,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let name = winc_editor::display_name(path).into_owned();
    let old = revision_text(git, (root, rev, path), &name, &Cancel::default())?;
    let (new, encoding) = worktree_text(path, &name)?;
    let language = winc_syntax::detect(&name);
    let old_title = match old {
        Some(_) => short(rev).to_owned(),
        None => t!("git-diff-side-commit-missing", commit = short(rev)),
    };
    let blame = |rev: Option<&str>, text_encoding: Option<TextEncoding>| BlameSource {
        root: root.to_path_buf(),
        path: path.to_path_buf(),
        rev: rev.map(str::to_owned),
        text_encoding,
    };
    let mut view = DiffView::new_with(
        DiffSide::new(old_title, old.as_deref().unwrap_or(""), None, language)
            .with_missing(old.is_none())
            .with_blame(blame(Some(rev), None)),
        DiffSide::new(t!("git-diff-side-worktree"), &new, None, language)
            .with_blame(blame(None, Some(encoding))),
        indent_heuristic,
    );
    view.snapshot_path = Some(path.to_path_buf());
    Ok(view)
}
