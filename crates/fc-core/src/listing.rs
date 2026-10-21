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
    /// 一覧には出るが、名前で開けない（SMB の共有で、サーバーに NFD の名前で置かれた物。R-106）。
    pub unreachable: bool,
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
    list_dir_with(dir, false)
}

/// [`list_dir`] と同じだが、`show_hidden` なら名前が `.` で始まる項目も含める（R-030）。
pub fn list_dir_with(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        if !show_hidden && item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        // DirEntry::metadata は名前での lstat 相当。SMB の共有では、サーバーに NFD の名前で置かれた物は
        // 一覧に出ても名前で開けない（Mac は名前を NFC にして問い合わせるため。推測）。そうした物は
        // 開けない印を付けて残す（R-106）。それ以外の読めない物は除く
        match item.metadata() {
            Ok(meta) => entries.push(make_entry(item.path(), Some(&meta))),
            Err(_) if crate::nfc::is_non_nfc(&item.file_name().to_string_lossy()) => {
                let is_dir = item.file_type().is_ok_and(|t| t.is_dir());
                let mut entry = make_entry(item.path(), None);
                if is_dir {
                    entry.kind = EntryKind::Dir;
                    entry.size = None;
                }
                entries.push(entry);
            }
            Err(_) => {}
        }
    }
    entries.sort_by_cached_key(|e| (e.display_name.to_lowercase(), e.name.clone()));
    Ok(entries)
}

/// 1つのパスの情報（Spotlight の検索結果など、一覧以外から得たパスに使う）。読めなければ `None`。
pub fn entry_for(path: &Path) -> Option<Entry> {
    let meta = path.symlink_metadata().ok()?;
    Some(make_entry(path.to_owned(), Some(&meta)))
}

/// `meta` が `None` なら、名前で開けない物（[`Entry::unreachable`]）として作る（種類はファイル）。
fn make_entry(path: PathBuf, meta: Option<&std::fs::Metadata>) -> Entry {
    let kind = match meta {
        Some(m) if m.is_dir() => EntryKind::Dir,
        Some(m) if m.file_type().is_symlink() => EntryKind::Symlink,
        _ => EntryKind::File,
    };
    let lossy = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (display_name, tags) = match path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| TaggedName::parse(n, kind == EntryKind::Dir))
    {
        Some(parsed) => (format!("{}{}", parsed.base, parsed.ext), parsed.tags),
        None => (lossy.clone(), Vec::new()),
    };
    Entry {
        auto_tag: meta.is_some() && kind == EntryKind::Dir && crate::autotag::is_enabled(&path),
        path,
        name: lossy,
        display_name,
        tags,
        kind,
        size: meta.filter(|_| kind != EntryKind::Dir).map(|m| m.len()),
        modified: meta.and_then(|m| m.modified().ok()),
        unreachable: meta.is_none(),
    }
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

/// `parent` の中に新しいフォルダを作り、そのパスを返す（R-082）。`name` が使われていれば、Finder と同じく
/// 「名前 2」「名前 3」…とする。
pub fn create_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    for n in 1..1000 {
        let candidate = if n == 1 {
            parent.join(name)
        } else {
            parent.join(format!("{name} {n}"))
        };
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("空いている名前が見つかりません"))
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
        fs::write(r.join("b{iv_y26}.pdf"), "12345").unwrap();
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
        // タグの付いたフォルダは自動タグのフォルダ（R-086）
        assert!(list[2].auto_tag);
        let e = entry_for(&r.join("b{iv_y26}.pdf")).unwrap();
        assert_eq!(
            (e.display_name.as_str(), e.tags.len(), e.size),
            ("b.pdf", 2, Some(5))
        );
        assert!(entry_for(&r.join("nope")).is_none());
        let with_hidden = list_dir_with(r, true).unwrap();
        assert!(with_hidden.iter().any(|e| e.name == ".hidden"));
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(999), "999 バイト");
        assert_eq!(format_size(1500), "1.5 KB");
        assert_eq!(format_size(25_000_000), "25 MB");
        assert_eq!(format_size(3_200_000_000), "3.2 GB");
    }

    #[test]
    fn create_folder_numbers_taken_names() {
        let dir = crate::test_util::tempdir();
        let a = create_folder(dir.path(), "名称未設定フォルダ").unwrap();
        let b = create_folder(dir.path(), "名称未設定フォルダ").unwrap();
        assert_eq!(a, dir.path().join("名称未設定フォルダ"));
        assert_eq!(b, dir.path().join("名称未設定フォルダ 2"));
        assert!(a.is_dir() && b.is_dir());
        assert!(create_folder(&dir.path().join("無い"), "x").is_err());
    }
}
