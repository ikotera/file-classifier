//! フォルダ単位の自動タグ（R-010、R-027、Q10）。
//!
//! タグの付いたフォルダ（`仕事{wk}`、`amgen{ag_wk}`）は自動タグのフォルダで、その全てのタグを直下の
//! ファイル名に書き込む（R-086。以前はタグが1つだけのフォルダに限っていた）。付けるのは、アプリで
//! そのフォルダへ移したとき、フォルダにタグを付けたとき（確認画面で提案）、
//! 手動で継承したとき。サブフォルダやその中のファイルへは自動では付けず、継承の範囲（[`InheritScope`]）を
//! 選んで付ける（R-043〜R-046）。
//!
//! タグが1つだけのフォルダの名前（タグを除いた部分。上の例では「仕事」）は、そのタグの別名として扱う
//! （タグが複数のフォルダの名前は、どのタグの別名とも決められないので扱わない）。
//! 同じタグに異なるフォルダ名があると混乱するため、[`FolderAliases::conflicts`] で検出して変更を促す（R-028）。
//!
//! ファイルを自動タグのフォルダから外へ移しても、付いたタグは外さない（Q6: 想定どおり）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::exclude::Exclusions;
use crate::filename::TaggedName;
use crate::tag::TagName;

/// フォルダの自動タグ（フォルダ名に付いている全てのタグ）。タグが無ければ空（自動タグのフォルダではない）。
pub fn auto_tags_of(dir: &Path) -> Vec<TagName> {
    let mut tags = dir
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|name| TaggedName::parse(name, true))
        .map(|parsed| parsed.tags)
        .unwrap_or_default();
    // バックアップ先の印（bu）は中身に継承しない（R-114）
    tags.retain(|t| !t.is_backup());
    tags
}

pub fn is_enabled(dir: &Path) -> bool {
    !auto_tags_of(dir).is_empty()
}

/// `dir` の直下に置かれるファイルに付くべきタグ（自動タグのフォルダでなければ空）。
pub fn tags_for_contents_of(dir: &Path) -> Vec<TagName> {
    auto_tags_of(dir)
}

/// `dir` の直下のファイル（フォルダと隠しファイルは含まない）。
pub fn direct_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_file())
                && !e.file_name().to_string_lossy().starts_with('.')
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// 自動タグのフォルダの名前と、タグの対応（フォルダ名をタグの別名として扱う）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderAliases {
    names: BTreeMap<TagName, BTreeSet<String>>,
}

impl FolderAliases {
    /// フォルダを1つ調べ、タグが1つだけで、そのタグを親から継承していなければ、名前を記録する。
    pub fn add_folder(&mut self, dir: &Path) {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let Some(parsed) = TaggedName::parse(name, true) else {
            return;
        };
        // 親フォルダから継承したタグ（親にも同じタグがある）は、そのフォルダが名付けたタグではないので扱わない
        // （継承したサブフォルダの名前が別名として集まり、⚠ になっていた。R-091）
        let inherited = |tag: &TagName| {
            dir.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .and_then(|n| TaggedName::parse(n, true))
                .is_some_and(|p| p.tags.contains(tag))
        };
        if let [tag] = parsed.tags.as_slice()
            && !tag.is_backup()
            && !parsed.base.trim().is_empty()
            && !inherited(tag)
        {
            self.names
                .entry(tag.clone())
                .or_default()
                .insert(parsed.base.trim().to_owned());
        }
    }

    /// タグの表示名（フォルダ名）。異なる名前が複数あれば `None`（どれとも決められないため）。
    pub fn label(&self, tag: &TagName) -> Option<&str> {
        let names = self.names.get(tag)?;
        (names.len() == 1)
            .then(|| names.iter().next().map(String::as_str))
            .flatten()
    }

    /// 入力された語がフォルダ名なら、そのタグ。複数のタグに同じ名前があれば `None`。
    pub fn tag_for(&self, name: &str) -> Option<TagName> {
        let mut found = self
            .names
            .iter()
            .filter(|(_, ns)| ns.contains(name))
            .map(|(t, _)| t);
        let first = found.next()?.clone();
        found.next().is_none().then_some(first)
    }

    /// 同じタグに異なるフォルダ名があるもの（R-028。フォルダ名かタグの変更を促す）。
    pub fn conflicts(&self) -> Vec<(TagName, Vec<String>)> {
        self.names
            .iter()
            .filter(|(_, ns)| ns.len() > 1)
            .map(|(t, ns)| (t.clone(), ns.iter().cloned().collect()))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// フォルダのタグを継承させる範囲（R-043〜R-046）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InheritScope {
    /// 直下のファイル（「ファイルへタグを継承」）。
    Files,
    /// 1階層下のサブフォルダ（「サブフォルダへタグを継承」。中のファイルには付けない）。
    Subfolders,
    /// 全ての階層のサブフォルダ（ファイルには付けない）。
    AllSubfolders,
    /// 全ての階層のサブフォルダとファイル。
    Everything,
}

impl InheritScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Files => "ファイルへタグを継承",
            Self::Subfolders => "サブフォルダへタグを継承",
            Self::AllSubfolders => "全階層のサブフォルダへタグを継承",
            Self::Everything => "全階層のサブフォルダとファイルへタグを継承",
        }
    }
}

/// `dir` のタグを継承させる項目と、それがフォルダかどうか。
/// 深い物から順に並べる（フォルダの名前を変える前に、その中の項目の名前を変えるため）。
pub fn inherit_targets(
    dir: &Path,
    scope: InheritScope,
    exclusions: &mut Exclusions,
) -> Vec<(PathBuf, bool)> {
    let (files, dirs, deep) = match scope {
        InheritScope::Files => (true, false, false),
        InheritScope::Subfolders => (false, true, false),
        InheritScope::AllSubfolders => (false, true, true),
        InheritScope::Everything => (true, true, true),
    };
    let mut items: Vec<(PathBuf, bool)> = walk(dir, exclusions, deep)
        .into_iter()
        .filter(|(_, is_dir)| if *is_dir { dirs } else { files })
        .collect();
    items.sort_by(|(a, _), (b, _)| {
        b.components()
            .count()
            .cmp(&a.components().count())
            .then_with(|| a.cmp(b))
    });
    items
}

/// `root` の下のファイル（フォルダは含まない）を列挙する。対象外のフォルダには立ち入らない。
/// シンボリックリンクはたどらない。読めないフォルダは飛ばす。
pub fn walk_files(root: &Path, exclusions: &mut Exclusions) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = walk(root, exclusions, true)
        .into_iter()
        .filter(|(_, is_dir)| !is_dir)
        .map(|(p, _)| p)
        .collect();
    files.sort();
    files
}

/// `root` の下のファイルとフォルダ（隠し項目と対象外のフォルダは含まない）。`deep` でなければ直下だけ。
fn walk(root: &Path, exclusions: &mut Exclusions, deep: bool) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                if exclusions.check_dir_entry(&path).is_none() {
                    if deep {
                        stack.push(path.clone());
                    }
                    found.push((path, true));
                }
            } else if ft.is_file() {
                found.push((path, false));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    fn t(s: &str) -> TagName {
        TagName::new(s).unwrap()
    }

    #[test]
    fn auto_tag_needs_exactly_one_tag() {
        assert_eq!(auto_tags_of(Path::new("/x/仕事{wk}")), [t("wk")]);
        assert!(auto_tags_of(Path::new("/x/仕事")).is_empty());
        // タグが複数のフォルダも自動タグのフォルダ（R-086）
        assert_eq!(
            auto_tags_of(Path::new("/x/仕事{wk_tx}")),
            [t("wk"), t("tx")]
        );
        // 旧形式のタグはタグとして認めない（Q9）
        assert!(auto_tags_of(Path::new("/x/work{work}")).is_empty());
        assert_eq!(
            tags_for_contents_of(Path::new("/x/税金{tx}")),
            vec![t("tx")]
        );
        assert!(tags_for_contents_of(Path::new("/x/plain")).is_empty());
    }

    #[test]
    fn backup_tag_is_not_inherited() {
        // バックアップ先の印（bu）は自動タグにしない（R-114）
        assert!(auto_tags_of(Path::new("/Volumes/8TB/Documents{bu}")).is_empty());
        assert_eq!(auto_tags_of(Path::new("/x/仕事{wk_bu}")), [t("wk")]);
        let mut aliases = FolderAliases::default();
        aliases.add_folder(Path::new("/Volumes/8TB/Documents{bu}"));
        assert!(aliases.label(&t("bu")).is_none());
    }

    #[test]
    fn aliases_and_conflicts() {
        let mut a = FolderAliases::default();
        a.add_folder(Path::new("/a/仕事{wk}"));
        a.add_folder(Path::new("/b/仕事{wk}")); // 同じ名前とタグの組は何個あってもよい
        a.add_folder(Path::new("/c/税金{tx}"));
        a.add_folder(Path::new("/d/両方{wk_tx}")); // タグが2つならフォルダ名を別名にしない
        assert_eq!(a.label(&t("wk")), Some("仕事"));
        assert_eq!(a.tag_for("税金"), Some(t("tx")));
        assert!(a.conflicts().is_empty());
        a.add_folder(Path::new("/e/業務{wk}"));
        assert_eq!(
            a.conflicts(),
            vec![(t("wk"), vec!["仕事".to_owned(), "業務".to_owned()])]
        );
        assert_eq!(a.label(&t("wk")), None);
        // 親から継承したタグのフォルダの名前は別名にしない
        let mut b = FolderAliases::default();
        b.add_folder(Path::new("/x/work{wk}"));
        b.add_folder(Path::new("/x/work{wk}/toronto{ut_wk}/Deconvolution{wk}"));
        b.add_folder(Path::new("/x/work{wk}/sub{wk}"));
        assert!(b.conflicts().is_empty());
        assert_eq!(b.label(&t("wk")), Some("work"));
    }

    #[test]
    fn direct_files_only() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("sub")).unwrap();
        fs::write(r.join("a.txt"), "").unwrap();
        fs::write(r.join(".dot"), "").unwrap();
        fs::write(r.join("sub/b.txt"), "").unwrap();
        assert_eq!(direct_files(r), [r.join("a.txt")]);
    }

    #[test]
    fn walk_skips_excluded_and_hidden() {
        let tmp = tempdir();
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

    #[test]
    fn inherit_scopes() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("a/b/c")).unwrap();
        fs::create_dir_all(r.join("a/.hidden")).unwrap();
        for f in ["a/1.txt", "a/b/2.txt", "a/b/c/3.txt"] {
            fs::write(r.join(f), "").unwrap();
        }
        let mut ex = Exclusions::new(Vec::new(), r.join("data"));
        let a = r.join("a");
        let mut run = |scope| -> Vec<String> {
            inherit_targets(&a, scope, &mut ex)
                .into_iter()
                .map(|(p, _)| p.strip_prefix(&a).unwrap().display().to_string())
                .collect()
        };
        assert_eq!(run(InheritScope::Files), ["1.txt"]);
        assert_eq!(run(InheritScope::Subfolders), ["b"]);
        // 深い物が先
        assert_eq!(run(InheritScope::AllSubfolders), ["b/c", "b"]);
        assert_eq!(
            run(InheritScope::Everything),
            ["b/c/3.txt", "b/2.txt", "b/c", "1.txt", "b"]
        );
    }
}
