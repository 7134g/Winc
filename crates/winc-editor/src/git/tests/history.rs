//! 读取历史的测试：日志、提交、追溯、贮藏和版本的解析。

use std::sync::Arc;

use super::*;

use crate::encoding::{Encoding, TextEncoding};

#[test]
fn log_subject_cannot_forge_a_record() {
    let (a, p) = ("a".repeat(40), "1".repeat(40));
    // 提交说明中含有 `0x1e`，之后是一条提交号为选项的伪造记录。
    let text = format!(
        "{a}\x1f{p}\x1fAnn\x1fann@x\x1f1700000000\x1f2023-11-15 06:13\x1f\x1fx\x1e--output=/tmp/x\x1f{p}\x1fa\x1fe\x1f0\x1fl\x1f\x1fs\x1e\n\
         {p}\x1f--all\x1fBob\x1fbob@x\x1f1600000000\x1f2020-09-13 20:26\x1f\x1fbad parent\x1e\n"
    );
    let commits = parse_log(&text);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].oid, a);
}

#[test]
fn blame_tracks_paths_when_the_same_commit_appears_under_two_names() {
    let oid = "a".repeat(40);
    let parent = "b".repeat(40);
    let text = format!(
        "{oid} 5 1 2\nauthor Ann\nprevious {parent} first old.rs\nfilename first.rs\n\ta\n\
         {oid} 6 2\nfilename first.rs\n\tb\n\
         {oid} 3 3 1\nprevious {parent} second old.rs\nfilename second.rs\n\tc\n"
    );
    let blame = parse_blame(text.as_bytes());
    let position = |line| {
        let (file, original) = blame.origin(line).unwrap();
        (file.path.as_path(), original)
    };
    assert_eq!(position(0), (Path::new("first.rs"), 5));
    assert_eq!(position(1), (Path::new("first.rs"), 6));
    assert_eq!(position(2), (Path::new("second.rs"), 3));
    assert_eq!(
        blame.origin(2).unwrap().0.previous,
        Some((parent, "second old.rs".into()))
    );
}

/// 工作区的换行符写法和提交里的不同（仓库里是 LF，工作区是 CRLF，`core.autocrlf` 为 false）
/// 时，逐行追溯仍把没改的行算到原提交。
#[test]
fn blame_text_ignores_line_ending_style() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("blame-line-endings");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    let sh = |args: &[&str]| {
        let ok = fixture_command(&root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    sh(&["config", "core.autocrlf", "false"]);
    let lf = root.join("lf.go");
    let crlf = root.join("crlf.go");
    std::fs::write(&lf, "package main\nfunc a() {}\n").unwrap();
    std::fs::write(&crlf, "package main\r\nfunc b() {}\r\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "init"]);
    let cancel = Cancel::default();
    let encoding = TextEncoding::new(Encoding::Utf8);
    let uncommitted = |blame: &Blame| blame.commits.iter().any(|commit| commit.uncommitted);

    // 工作区是 CRLF，提交里是 LF。
    let blame = git
        .blame_text(
            &root,
            &lf,
            "package main\r\nfunc a() {}\r\n",
            &encoding,
            &cancel,
        )
        .unwrap();
    assert!(!uncommitted(&blame), "CRLF 的文字应追溯到提交");
    // 提交里是 CRLF，文字是 LF。
    let blame = git
        .blame_text(
            &root,
            &crlf,
            "package main\nfunc b() {}\n",
            &encoding,
            &cancel,
        )
        .unwrap();
    assert!(!uncommitted(&blame), "LF 的文字应追溯到提交");
    let _ = remove_repo(&dir);
}

/// 逐行追溯按文件编码还原编辑器文字：GBK、UTF-16、按 Unicode 转义显示的 `.properties`，
/// 以及编码表示不了的新行都不影响其余行的追溯。
#[test]
fn blame_text_restores_file_encoding_and_unicode_escapes() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("blame-encodings");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    let sh = |args: &[&str]| {
        let ok = fixture_command(&root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    let gbk = root.join("gbk.txt");
    let (gbk_bytes, _, _) = encoding_rs::GBK.encode("中文\n第二行\n");
    std::fs::write(&gbk, gbk_bytes.as_ref()).unwrap();
    let u16_path = root.join("u16.txt");
    let mut u16_bytes = vec![0xFF, 0xFE];
    for unit in "中文\r\n第二行\r\n".encode_utf16() {
        u16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&u16_path, &u16_bytes).unwrap();
    let props = root.join("zh.properties");
    let raw = "a=你\rb=\\u597D\rc=世\r";
    std::fs::write(&props, raw.as_bytes()).unwrap();
    let big5 = root.join("big5.txt");
    let (big5_bytes, _, _) = encoding_rs::BIG5.encode("繁體中文\n");
    std::fs::write(&big5, big5_bytes.as_ref()).unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "init"]);
    let cancel = Cancel::default();
    let uncommitted = |blame: &Blame| blame.commits.iter().any(|commit| commit.uncommitted);

    let (text, encoding) = crate::encoding::decode_unknown(&gbk_bytes);
    let blame = git
        .blame_text(&root, &gbk, &text, &TextEncoding::new(encoding), &cancel)
        .unwrap();
    assert!(!uncommitted(&blame), "GBK 文件应按原编码追溯");

    let (text, encoding) = crate::encoding::decode_unknown(&u16_bytes);
    assert_eq!(text, "中文\r\n第二行\r\n");
    let blame = git
        .blame_text(
            &root,
            &u16_path,
            &text,
            &TextEncoding::new(encoding),
            &cancel,
        )
        .unwrap();
    assert!(!uncommitted(&blame), "UTF-16 文件应按原编码追溯");

    let (shown, encoding, origin) =
        crate::encoding::unicode_escapes_view(raw, Encoding::Utf8, None).unwrap();
    let text_encoding = TextEncoding::with_origin(encoding, Some(Arc::new(origin)));
    let blame = git
        .blame_text(&root, &props, &shown, &text_encoding, &cancel)
        .unwrap();
    assert!(!uncommitted(&blame), "Unicode 转义的行应按原来的写法追溯");

    // Big5 表示不了新输入的 emoji：只有这一行算作未提交，原来的行仍追溯到提交。
    let blame = git
        .blame_text(
            &root,
            &big5,
            "繁體中文\n😀\n",
            &TextEncoding::new(Encoding::Legacy(encoding_rs::BIG5)),
            &cancel,
        )
        .unwrap();
    let line = blame.lines[0] as usize;
    assert!(!blame.commits[line].uncommitted);
    assert!(uncommitted(&blame));
    let _ = remove_repo(&dir);
}

#[cfg(unix)]
#[test]
fn partial_commits_keep_other_staged_files_and_the_execute_bit() {
    use std::os::unix::fs::PermissionsExt;

    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-partial-index");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    let script = root.join("run.sh");
    std::fs::write(&script, "1\n2\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    sh(&["add", "run.sh"]);
    sh(&["commit", "-q", "-m", "first"]);

    // `staged.txt` 已暂存；再把 `run.sh` 的一部分登记到暂存区，其他文件的暂存状态不变。
    std::fs::write(root.join("staged.txt"), "s\n").unwrap();
    sh(&["add", "staged.txt"]);
    std::fs::write(&script, "1\n2\n3\n4\n").unwrap();
    git.stage_content(&root, &script, b"1\n2\n3\n".to_vec())
        .unwrap();
    assert_eq!(
        sh(&["diff", "--cached", "--name-only"]),
        "run.sh\nstaged.txt"
    );
    git.commit(&root, "part", false).unwrap();

    assert_eq!(sh(&["diff", "--cached", "--name-only"]), "");
    assert!(sh(&["ls-tree", "HEAD", "run.sh"]).starts_with("100755 "));
    assert_eq!(sh(&["show", "HEAD:run.sh"]), "1\n2\n3");
    let _ = remove_repo(&dir);
}

#[test]
fn partial_commits_failed_commits_and_missing_contents() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-unborn");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    init_repo(&root);
    let cancel = Cancel::default();

    // 还没有提交过：文件不在 `HEAD` 里，不算失败；只暂存一部分时同样可以提交，也可以取消暂存。
    let a = root.join("a.txt");
    std::fs::write(&a, "1\n2\n").unwrap();
    assert_eq!(git.head_content(&root, &a, &cancel), Ok(None));
    git.stage_content(&root, &a, b"1\n".to_vec()).unwrap();
    git.unstage(&root, std::slice::from_ref(&a)).unwrap();
    assert_eq!(git.index_content(&root, &a, &cancel), Ok(None));
    git.stage_content(&root, &a, b"1\n".to_vec()).unwrap();
    git.commit(&root, "first", false).unwrap();
    let head = git.head_content(&root, &a, &cancel).unwrap();
    assert_eq!(head.as_deref(), Some(&b"1\n"[..]));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "1\n2\n");

    // 版本不存在不是「没有该文件」。
    assert!(git.content_at(&root, "no-such-rev", &a, &cancel).is_err());
    assert_eq!(
        git.content_at(&root, "HEAD", &root.join("none.txt"), &cancel),
        Ok(None)
    );

    // 提交被 hooks 拒绝时返回钩子的说明。
    let hook = root.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    winc_backend::testing::write_script(&hook, "#!/bin/sh\necho 不许提交 >&2\nexit 1\n");
    let risks = git.inspect(&root).unwrap();
    git.trust(&root, risks.fingerprint);
    std::fs::write(&a, "1\n2\n3\n").unwrap();
    git.stage(&root, std::slice::from_ref(&a)).unwrap();
    let refused = git.commit(&root, "second", false);
    assert!(refused.unwrap_err().contains("不许提交"));
    // 跳过钩子时可以提交；签署行附加在提交信息末尾。
    let options = CommitOptions {
        sign_off: true,
        no_verify: true,
        ..CommitOptions::default()
    };
    git.commit_with(&root, "second", options).unwrap();
    let message = git.last_message(&root);
    assert!(
        message.starts_with("second\n\nSigned-off-by: t <t@t>"),
        "{message}"
    );

    // 必需的过滤器失败：返回错误，不能当成文件不在 `HEAD` 里。
    std::fs::remove_file(&hook).unwrap();
    std::fs::write(root.join(".gitattributes"), "*.t filter=x\n").unwrap();
    let t = root.join("a.t");
    std::fs::write(&t, "hi\n").unwrap();
    sh(&["add", "a.t", ".gitattributes"]);
    sh(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "t",
    ]);
    sh(&["config", "filter.x.smudge", "false"]);
    sh(&["config", "filter.x.required", "true"]);
    let risks = git.inspect(&root).unwrap();
    git.trust(&root, risks.fingerprint);
    assert!(git.head_content(&root, &t, &cancel).is_err());

    let _ = remove_repo(&dir);
}

/// `cat-file --batch-check` 的输出：文件给出大小；没有该文件、名称含空格时也认得出，目录和
/// 子模块不是文件内容。
#[test]
fn batch_check_lines_give_file_sizes() {
    let output = b"aaaa blob 12\nHEAD:a b.txt missing\nbbbb tree 40\ncccc blob 0\n";
    assert_eq!(
        super::contents::parse_batch_check(output, 4),
        Ok(vec![Some(12), None, None, Some(0)])
    );
    // 行数不够：输出被截断，不当作全部读到。
    assert!(super::contents::parse_batch_check(b"aaaa blob 12\n", 2).is_err());
}

/// `cat-file --batch` 的输出：每个版本是一行说明和该长度的内容，内容可以含换行符和任意字节。
#[test]
fn batch_output_splits_into_contents() {
    use super::contents::parse_batch;
    let output = b"aaaa blob 4\nx\ny\n\nHEAD:gone missing\nbbbb blob 2\n\x00\xff\n";
    assert_eq!(
        parse_batch(output, 3),
        Ok(vec![
            VersionContent::Bytes(b"x\ny\n".to_vec()),
            VersionContent::Absent,
            VersionContent::Bytes(vec![0, 0xff]),
        ])
    );
    assert!(parse_batch(b"aaaa blob 9\nshort\n", 1).is_err());
}
