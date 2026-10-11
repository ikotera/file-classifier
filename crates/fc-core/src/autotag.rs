//! フォルダ単位の自動タグ（R-010、Q6）。
//!
//! 自動タグをオンにしたフォルダのタグを、その中（下の階層を含む）のファイル名に実際に書き込む。
//! 既定はオフで、フォルダごとにオンにする。オンかどうかはフォルダ内の目印ファイル
//! [`MARKER_FILE`] で表す。フォルダ名にタグを付けるとパスが変わるため、パスで覚える方式だと
//! 対応が切れる。目印ファイルならアプリ外でのリネームや、SMB 越しに別の Mac から見ても保たれる。
//!
//! ファイルを自動タグのフォルダから外へ移しても、付いたタグは外さない（Q6: 想定どおり）。

use std::io;
use std::path::{Path, PathBuf};

use crate::exclude::Exclusions;
use crate::filename::TaggedName;
use crate::tag::TagName;

/// 自動タグをオンにしたフォルダに置く目印ファイル（ドットファイルなのでタグ付け対象外）。
pub const MARKER_FILE: &str = ".fc-autotag";

pub fn is_enabled(dir: &Path) -> bool {
    dir.join(MARKER_FILE).is_file()
}

/// 自動タグをオンにする（目印ファイルを作る）。
pub fn enable(dir: &Path) -> io::Result<()> {
    std::fs::write(
        dir.join(MARKER_FILE),
        "file-classifier: このフォルダのタグを中のファイルに自動で付けます。消すとオフになります。\n",
    )
}

/// 自動タグをオフにする（目印ファイルを消す）。既に付いたタグは外さない。
pub fn disable(dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(dir.join(MARKER_FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `dir` 自身と祖先のうち、自動タグがオンのフォルダのタグを集める。
/// `dir` の中に置かれるファイルに付くべきタグになる。
pub fn tags_for_contents_of(dir: &Path) -> Vec<TagName> {
    let mut tags = Vec::new();
    for d in dir.ancestors().filter(|d| is_enabled(d)) {
        if let Some(parsed) = d
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| TaggedName::parse(n, true))
        {
            tags.extend(parsed.tags);
        }
    }
    tags
}

/// `root` の下のファイル（フォルダは含まない）を列挙する。対象外のフォルダには立ち入らない。
/// シンボリックリンクはたどらない。読めないフォルダは飛ばす。
pub fn walk_files(root: &Path, exclusions: &mut Exclusions) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                if exclusions.check_dir_entry(&path).is_none() {
                    stack.push(path);
                }
            } else if ft.is_file() && !entry.file_name().to_string_lossy().starts_with('.') {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn collects_tags_from_enabled_ancestors() {
        let tmp = crate::test_util::tempdir();
        let work = tmp.path().join("work{work}");
        let tax = work.join("tax{tax}");
        let plain = tax.join("plain{misc}");
        fs::create_dir_all(&plain).unwrap();

        assert!(tags_for_contents_of(&plain).is_empty());
        enable(&work).unwrap();
        enable(&plain).unwrap();
        let names: Vec<_> = tags_for_contents_of(&plain)
            .iter()
            .map(|t| t.to_string())
            .collect();
        assert_eq!(names, ["misc", "work"]); // tax はオフ
        disable(&plain).unwrap();
        disable(&plain).unwrap(); // 2回目もエラーにしない
        assert!(!is_enabled(&plain));
    }

    #[test]
    fn walk_skips_excluded_and_hidden() {
        let tmp = crate::test_util::tempdir();
        let r = tmp.path();
        for d in ["a/b", "a/.hidden", "a/repo/.git", "a/X.app"] {
            fs::create_dir_all(r.join(d)).unwrap();
        }
        for f in [
            "a/1.txt",
            "a/b/2.txt",
            "a/.dot",
            "a/.hidden/3.txt",
            "a/repo/4.txt",
            "a/X.app/5",
        ] {
            fs::write(r.join(f), "").unwrap();
        }
        let mut ex = Exclusions::new(Vec::new(), r.join("data"));
        let files = walk_files(&r.join("a"), &mut ex);
        assert_eq!(files, [r.join("a/1.txt"), r.join("a/b/2.txt")]);
    }
}
