//! フォルダの中身の一覧（R-001）。表示に必要な情報を1回の走査で集める。
//!
//! タグはファイル名に含まれるため、ディレクトリ一覧と `lstat` だけで表示できる（§3.2）。

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::filename::TaggedName;
use crate::tag::TagName;

/// 一覧の1項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    /// ファイル名全体。
    pub name: String,
    /// タグを除いた表示名（元の名前＋拡張子）。
    pub display_name: String,
    pub tags: Vec<TagName>,
    pub kind: EntryKind,
    /// ファイルのサイズ（バイト）。フォルダは `None`（R-018 で別途計算する）。
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// フォルダの自動タグがオンか（§6.3）。ファイルは常に `false`。
    pub auto_tag: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    /// シンボリックリンク（たどらない）。
    Symlink,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

/// フォルダの中身を名前順（大文字小文字を区別しない）で返す。隠し項目は含めない。
/// UTF-8 でない名前は、置換文字に変えた表示名で含める（タグは扱えない）。
pub fn list_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let os_name = item.file_name();
        let lossy = os_name.to_string_lossy();
        if lossy.starts_with('.') {
            continue;
        }
        let Ok(meta) = item.metadata() else { continue }; // DirEntry::metadata は lstat 相当
        let kind = if meta.is_dir() {
            EntryKind::Dir
        } else if meta.file_type().is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::File
        };
        let (display_name, tags) = match os_name
            .to_str()
            .and_then(|n| TaggedName::parse(n, kind == EntryKind::Dir))
        {
            Some(parsed) => (format!("{}{}", parsed.base, parsed.ext), parsed.tags),
            None => (lossy.to_string(), Vec::new()),
        };
        entries.push(Entry {
            path: item.path(),
            name: lossy.into_owned(),
            display_name,
            tags,
            kind,
            size: (kind != EntryKind::Dir).then_some(meta.len()),
            modified: meta.modified().ok(),
            auto_tag: kind == EntryKind::Dir && crate::autotag::is_enabled(&item.path()),
        });
    }
    entries.sort_by_cached_key(|e| (e.display_name.to_lowercase(), e.name.clone()));
    Ok(entries)
}

/// バイト数を人が読みやすい形にする（Finder と同じ 1000 進）。
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} バイト");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    #[test]
    fn lists_with_tags() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("b{inv_y2026}.pdf"), "12345").unwrap();
        fs::write(r.join("A.txt"), "").unwrap();
        fs::write(r.join(".hidden"), "").unwrap();
        fs::create_dir(r.join("dir{pj}")).unwrap();
        let list = list_dir(r).unwrap();
        let names: Vec<_> = list.iter().map(|e| e.display_name.as_str()).collect();
        assert_eq!(names, ["A.txt", "b.pdf", "dir"]);
        assert_eq!(list[1].tags.len(), 2);
        assert_eq!(list[1].size, Some(5));
        assert!(list[2].is_dir());
        assert_eq!(list[2].size, None);
        assert_eq!(list[2].tags[0].as_str(), "pj");
        assert!(!list[2].auto_tag);
        crate::autotag::enable(&r.join("dir{pj}")).unwrap();
        assert!(list_dir(r).unwrap()[2].auto_tag);
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(999), "999 バイト");
        assert_eq!(format_size(1500), "1.5 KB");
        assert_eq!(format_size(25_000_000), "25 MB");
        assert_eq!(format_size(3_200_000_000), "3.2 GB");
    }
}
