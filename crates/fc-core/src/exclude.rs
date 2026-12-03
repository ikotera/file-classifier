//! 対象外の判定（PLAN.md §6.1）。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

/// 中身に立ち入らない macOS のパッケージの拡張子（小文字）。
const PACKAGE_EXTENSIONS: [&str; 18] = [
    "app",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "pkg",
    "mpkg",
    "photoslibrary",
    "musiclibrary",
    "tvlibrary",
    "imovielibrary",
    "fcpbundle",
    "xcodeproj",
    "xcworkspace",
    "rtfd",
    "pages",
    "numbers",
    "key",
];

/// これを含むフォルダは、その中ごと対象外にする（Git 管理下、Obsidian の vault）。
/// `.git` は設定「Git 管理のフォルダも操作する」（R-136・Q14）がオンなら目印にしない
/// （`.git` フォルダ自体は隠し項目なので、引き続き立ち入らない）。
const MARKER_DIRS: [&str; 2] = [".git", ".obsidian"];

/// 対象外の理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExcludeReason {
    /// 設定で指定した除外フォルダの中。
    Configured(PathBuf),
    /// file-classifier 自身のデータフォルダの中。
    DataDir,
    /// `.git` や `.obsidian` を含むフォルダの中。
    Marker { dir: PathBuf, marker: &'static str },
    /// macOS のパッケージ、またはその中。
    Package(PathBuf),
    /// 名前が `.` で始まる項目、またはその中。
    Hidden(PathBuf),
}

impl fmt::Display for ExcludeReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configured(p) => write!(f, "除外フォルダ {} の中です", p.display()),
            Self::DataDir => write!(f, "file-classifier のデータフォルダです"),
            Self::Marker { dir, marker } => {
                write!(f, "{marker} を含むフォルダ {} の中です", dir.display())
            }
            Self::Package(p) => write!(f, "パッケージ {} です", p.display()),
            Self::Hidden(p) => write!(f, "隠し項目 {} です", p.display()),
        }
    }
}

/// 対象外の判定。フォルダごとの判定結果を覚えて、同じフォルダを何度も調べない。
#[derive(Debug)]
pub struct Exclusions {
    configured: Vec<PathBuf>,
    data_dir: PathBuf,
    /// Git 管理のフォルダも対象にするか（R-136）。
    git_folders: bool,
    /// フォルダ自身（祖先は含まない）の判定結果。
    cache: HashMap<PathBuf, Option<ExcludeReason>>,
}

impl Exclusions {
    /// Git 管理のフォルダは対象外にする（従来の判定）。設定に従うには [`Self::for_config`]。
    pub fn new(configured: Vec<PathBuf>, data_dir: PathBuf) -> Self {
        Self {
            configured,
            data_dir,
            git_folders: false,
            cache: HashMap::new(),
        }
    }

    /// 設定（除外フォルダ、Git 管理のフォルダも操作するか）に従う判定。
    pub fn for_config(config: &crate::config::Config, data_dir: PathBuf) -> Self {
        Self::new(config.exclude.clone(), data_dir).with_git_folders(config.git_folders)
    }

    /// Git 管理のフォルダ（`.git` を含むフォルダの中）も対象にするか（R-136・Q14）。
    pub fn with_git_folders(mut self, allow: bool) -> Self {
        self.git_folders = allow;
        self.cache.clear();
        self
    }

    /// パス（自身と全ての祖先）が対象外か。パスは絶対パスで渡す。
    pub fn check(&mut self, path: &Path) -> Option<ExcludeReason> {
        if let Some(name) = path.file_name()
            && let Some(reason) = name_reason(path, name)
        {
            return Some(reason);
        }
        if let Some(reason) = self.prefix_reason(path) {
            return Some(reason);
        }
        // 自身がフォルダなら自身の中の目印も見る（Git リポジトリそのもの等）
        let mut dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent()
        };
        while let Some(d) = dir {
            if let Some(reason) = self.dir_reason(d) {
                return Some(reason);
            }
            dir = d.parent();
        }
        None
    }

    /// 走査中のフォルダに立ち入ってよいか。祖先は判定済みとみなし、自身だけを調べる。
    pub fn check_dir_entry(&mut self, dir: &Path) -> Option<ExcludeReason> {
        if let Some(name) = dir.file_name()
            && let Some(reason) = name_reason(dir, name)
        {
            return Some(reason);
        }
        self.prefix_reason(dir).or_else(|| self.dir_reason(dir))
    }

    fn prefix_reason(&self, path: &Path) -> Option<ExcludeReason> {
        if path.starts_with(&self.data_dir) {
            return Some(ExcludeReason::DataDir);
        }
        self.configured
            .iter()
            .find(|c| path.starts_with(c))
            .map(|c| ExcludeReason::Configured(c.clone()))
    }

    /// フォルダ自身の名前と、中の目印を調べる。
    fn dir_reason(&mut self, dir: &Path) -> Option<ExcludeReason> {
        if let Some(cached) = self.cache.get(dir) {
            return cached.clone();
        }
        let reason = dir
            .file_name()
            .and_then(|n| name_reason(dir, n))
            .or_else(|| {
                MARKER_DIRS
                    .iter()
                    .filter(|m| !(self.git_folders && **m == ".git"))
                    .find(|m| dir.join(m).exists())
                    .map(|&marker| ExcludeReason::Marker {
                        dir: dir.to_owned(),
                        marker,
                    })
            });
        self.cache.insert(dir.to_owned(), reason.clone());
        reason
    }
}

/// 名前だけで決まる理由（隠し項目、パッケージ）。
fn name_reason(path: &Path, name: &OsStr) -> Option<ExcludeReason> {
    let name = name.to_string_lossy();
    if name.starts_with('.') {
        return Some(ExcludeReason::Hidden(path.to_owned()));
    }
    let ext = Path::new(name.as_ref())
        .extension()?
        .to_string_lossy()
        .to_ascii_lowercase();
    PACKAGE_EXTENSIONS
        .contains(&ext.as_str())
        .then(|| ExcludeReason::Package(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detects_each_reason() {
        let tmp = crate::test_util::tempdir();
        let root = tmp.path();
        for d in [
            "repo/.git",
            "repo/src",
            "vault/.obsidian",
            "Foo.app/Contents",
            "ok/sub",
            "private/x",
            "data",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut ex = Exclusions::new(vec![root.join("private")], root.join("data"));

        assert!(matches!(
            ex.check(&root.join("repo/src/main.rs")),
            Some(ExcludeReason::Marker { marker: ".git", .. })
        ));
        assert!(matches!(
            ex.check(&root.join("repo")),
            Some(ExcludeReason::Marker { .. })
        ));
        assert!(matches!(
            ex.check(&root.join("vault/note.md")),
            Some(ExcludeReason::Marker {
                marker: ".obsidian",
                ..
            })
        ));
        assert!(matches!(
            ex.check(&root.join("Foo.app")),
            Some(ExcludeReason::Package(_))
        ));
        assert!(matches!(
            ex.check(&root.join("Foo.app/Contents/Info.plist")),
            Some(ExcludeReason::Package(_))
        ));
        assert!(matches!(
            ex.check(&root.join("private/x/a.txt")),
            Some(ExcludeReason::Configured(_))
        ));
        assert_eq!(
            ex.check(&root.join("data/journal.jsonl")),
            Some(ExcludeReason::DataDir)
        );
        assert!(matches!(
            ex.check(&root.join("ok/.hidden")),
            Some(ExcludeReason::Hidden(_))
        ));
        assert_eq!(ex.check(&root.join("ok/sub/a.txt")), None);
        assert_eq!(ex.check(&root.join("ok/sub")), None);
    }

    #[test]
    fn git_folders_can_be_allowed() {
        let tmp = crate::test_util::tempdir();
        let root = tmp.path();
        for d in ["repo/.git", "repo/src", "repo/vault/.obsidian"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut ex = Exclusions::new(Vec::new(), root.join("data")).with_git_folders(true);
        assert_eq!(ex.check(&root.join("repo/src/main.rs")), None);
        assert_eq!(ex.check(&root.join("repo")), None);
        // .git フォルダ自体には立ち入らない。Obsidian の vault の除外は残る
        assert!(matches!(
            ex.check(&root.join("repo/.git/config")),
            Some(ExcludeReason::Hidden(_))
        ));
        assert!(matches!(
            ex.check(&root.join("repo/vault/note.md")),
            Some(ExcludeReason::Marker {
                marker: ".obsidian",
                ..
            })
        ));
        let config = crate::config::Config::default();
        assert!(config.git_folders);
        let mut ex = Exclusions::for_config(&config, root.join("data"));
        assert_eq!(ex.check(&root.join("repo/src/main.rs")), None);
    }

    #[test]
    fn package_extension_is_case_insensitive() {
        let mut ex = Exclusions::new(Vec::new(), PathBuf::from("/nonexistent-data"));
        assert!(matches!(
            ex.check(Path::new("/x/Report.PAGES")),
            Some(ExcludeReason::Package(_))
        ));
        assert_eq!(ex.check(Path::new("/x/report.pdf")), None);
    }
}
