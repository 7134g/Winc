//! 冲突识别的测试：两种冲突写法、标记与名字的解析、换行符保留，以及伪标记与不完整标记不算冲突。
//!
//! 跨块与按文件检查标记的样本用重复字符填充，使标记落在 rope 分块和 64 KiB 读取块的边界上。

use super::*;

const TEXT: &str = "keep\n\
<<<<<<< HEAD\n\
ours 1\n\
ours 2\n\
=======\n\
theirs\n\
>>>>>>> feature/x\n\
middle\n\
<<<<<<< HEAD\n\
a\n\
||||||| base\n\
b\n\
=======\n\
c\n\
>>>>>>> feature/x\n";

#[test]
fn resolutions_keep_line_endings() {
    let rope = Rope::from_str(TEXT);
    let first = &find_conflicts(&rope)[0];
    assert_eq!(resolution(&rope, first, Pick::Ours), "ours 1\nours 2\n");
    assert_eq!(resolution(&rope, first, Pick::Theirs), "theirs\n");
    assert_eq!(
        resolution(&rope, first, Pick::Both),
        "ours 1\nours 2\ntheirs\n"
    );
    let crlf = Rope::from_str("<<<<<<< a\r\nx\r\n=======\r\ny\r\n>>>>>>> b\r\n");
    let c = &find_conflicts(&crlf)[0];
    assert_eq!(resolution(&crlf, c, Pick::Both), "x\r\ny\r\n");
}

#[test]
fn simple_conflicts_resolve_without_losing_other_hunks() {
    // 第一段两侧相同，第二段对方未改（带共同祖先），第三段两边都改了。
    let text = "start\n\
<<<<<<< a\n\
same\n\
=======\n\
same\n\
>>>>>>> b\n\
mid\n\
<<<<<<< a\n\
changed\n\
||||||| base\n\
old\n\
=======\n\
old\n\
>>>>>>> b\n\
<<<<<<< a\n\
left\n\
||||||| base\n\
base\n\
=======\n\
right\n\
>>>>>>> b\n\
end\n";
    let rope = Rope::from_str(text);
    let conflicts = find_conflicts(&rope);
    assert_eq!(conflicts.len(), 3);
    assert_eq!(simple_pick(&rope, &conflicts[0]), Some(Pick::Ours));
    assert_eq!(simple_pick(&rope, &conflicts[1]), Some(Pick::Ours));
    assert_eq!(simple_pick(&rope, &conflicts[2]), None);
    let (resolved, count) = resolve_simple_conflicts(text);
    assert_eq!(count, 2);
    assert_eq!(
        resolved,
        "start\nsame\nmid\nchanged\n<<<<<<< a\nleft\n||||||| base\nbase\n=======\nright\n>>>>>>> b\nend\n"
    );
    let without_last = resolve_conflict_text(&resolved, 0, Pick::Theirs).unwrap();
    assert_eq!(without_last, "start\nsame\nmid\nchanged\nright\nend\n");
    assert!(resolve_conflict_text("no conflicts\n", 0, Pick::Ours).is_none());
}

/// 回归：检查提交的文件时，整个文件先读进内存，再按有损解码复制并建 rope，同时占约三倍文件
/// 大小的内存。
///
/// 先按块找 `<<<<<<<`，没有就不建 rope；跨块的标记同样找得到。
#[test]
fn files_are_checked_for_conflicts_block_by_block() {
    let dir = crate::test_util::scratch("conflict-blocks");
    let path = dir.join("big.txt");
    // 标记横跨 64 KiB 的读取块边界。
    let pad = "x".repeat((64 << 10) - 3);
    let conflict = "\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> b\n";
    std::fs::write(&path, format!("{pad}{conflict}")).unwrap();
    assert!(file_has_conflicts(&path));
    // 只有像标记的文字、不成对：不算。
    std::fs::write(&path, format!("{pad}\n<<<<<<< HEAD\nonly\n")).unwrap();
    assert!(!file_has_conflicts(&path));
    std::fs::write(&path, "no markers\n").unwrap();
    assert!(!file_has_conflicts(&path));
    // 不是 UTF-8 的文件按有损解码检查。
    std::fs::write(&path, b"\xff\n<<<<<<< a\n1\n=======\n2\n>>>>>>> b\n").unwrap();
    assert!(file_has_conflicts(&path));
    assert!(!file_has_conflicts(&dir.join("missing")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 命令行的三路合并（`winc -m`）：两侧的修改不重叠时直接合并；重叠时写入带共同祖先和名字的
/// 冲突标记，能被 [`find_conflicts`] 认出。
#[test]
fn three_files_merge_with_marked_conflicts() {
    let Some(git) = crate::git::tests::real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("merge-file");
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let base = write("base.txt", "a\nb\nc\nd\ne\n");
    let ours = write("ours.txt", "a\nB\nc\nd\ne\n");
    let theirs = write("theirs.txt", "a\nb\nc\nD\ne\n");
    let clash = write("clash.txt", "a\nX\nc\nd\ne\n");
    let cancel = Cancel::default();
    let labels = ["ours.txt", "base.txt", "theirs.txt"];
    let merge = |theirs: &Path| git.merge_file(&dir, [&ours, &base, theirs], labels, &cancel);
    assert_eq!(merge(&theirs).unwrap(), b"a\nB\nc\nD\ne\n");

    let merged = String::from_utf8(merge(&clash).unwrap()).unwrap();
    let conflicts = find_conflicts(&Rope::from_str(&merged));
    assert_eq!(conflicts.len(), 1, "{merged}");
    let conflict = &conflicts[0];
    assert!(conflict.base.is_some());
    assert_eq!(
        (conflict.ours_label.as_str(), conflict.theirs_label.as_str()),
        ("ours.txt", "theirs.txt")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
