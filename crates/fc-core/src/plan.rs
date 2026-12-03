//! リネーム計画（PLAN.md §6.2 プレビュー）。
//!
//! 要求（タグの付与・削除、名前変更、移動、自動タグの適用）を「変更前 → 変更後」の一覧にし、
//! 各件を検証する。計画はファイルシステムを変更しない。実行は [`crate::exec`] が行う。
//!
//! 同じ要求を再度計画すると、済んだ件は変更なしとして除かれる。分割実行の続きは、
//! 同じ要求をもう一度実行すればよい（移動は移動済みの件が「見つからない」になる）。

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::autotag::{self, InheritScope};
use crate::config::Config;
use crate::exclude::{ExcludeReason, Exclusions};
use crate::filename::TaggedName;
use crate::tag::TagName;
use crate::validate::{self, Issue, NameProblem, Severity};
use crate::vocab::Vocabulary;

/// 計画の元になる要求。
#[derive(Debug, Clone)]
pub enum Request {
    /// タグを付ける（R-002・R-009）。
    AddTags {
        targets: Vec<PathBuf>,
        tags: Vec<TagName>,
    },
    /// タグを外す（Q7: 付与とは別の操作）。
    RemoveTags {
        targets: Vec<PathBuf>,
        tags: Vec<TagName>,
    },
    /// タグと拡張子を除いた元の名前を変える（R-005）。
    Rename { target: PathBuf, base: String },
    /// 複数の項目の名前（タグと拡張子を除いた部分）をそれぞれ変える（R-062〜R-064 のブロック編集）。
    RenameMany { items: Vec<(PathBuf, String)> },
    /// タグを別のタグに置き換える（タグの管理でタグ名を変えたとき。R-120）。`pairs` は（前, 後）。
    ReplaceTags {
        targets: Vec<PathBuf>,
        pairs: Vec<(TagName, TagName)>,
    },
    /// フォルダへ移動する（R-002）。移動先で自動タグがオンなら、そのタグも付ける（R-010）。
    Move {
        targets: Vec<PathBuf>,
        dest: PathBuf,
    },
    /// 自動タグのフォルダ（複数可）のタグを、`scope` の範囲の項目に付ける（R-010・R-027・R-043〜R-046）。
    ApplyAutoTags {
        dirs: Vec<PathBuf>,
        scope: InheritScope,
    },
}

impl Request {
    /// ジャーナルと画面に出す説明。
    /// 完全なパスはジャーナルの各行に残るため、説明には名前だけを書く。
    pub fn describe(&self) -> String {
        let tags = |t: &[TagName]| t.iter().map(TagName::as_str).collect::<Vec<_>>().join(", ");
        let name = |p: &Path| {
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        };
        match self {
            Self::AddTags { targets, tags: t } => {
                format!("タグ付与 [{}]（{} 件）", tags(t), targets.len())
            }
            Self::RemoveTags { targets, tags: t } => {
                format!("タグ削除 [{}]（{} 件）", tags(t), targets.len())
            }
            Self::ReplaceTags { targets, pairs } => {
                let p: Vec<String> = pairs.iter().map(|(a, b)| format!("{a} → {b}")).collect();
                format!("タグの置き換え [{}]（{} 件）", p.join(", "), targets.len())
            }
            Self::Rename { target, base } => format!("名前変更 {} → {base}", name(target)),
            Self::RenameMany { items } => match items.as_slice() {
                [(target, base)] => format!("名前変更 {} → {base}", name(target)),
                _ => format!("名前変更（{} 件）", items.len()),
            },
            Self::Move { targets, dest } => {
                format!("移動 → {}（{} 件）", name(dest), targets.len())
            }
            Self::ApplyAutoTags { dirs, scope } => {
                let what = scope.label();
                match dirs.as_slice() {
                    [dir] => format!("{what} {}", name(dir)),
                    _ => format!("{what}（{} フォルダ）", dirs.len()),
                }
            }
        }
    }
}

/// 計画の1件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub from: PathBuf,
    pub to: PathBuf,
    /// 名前の検証結果（警告を含む）。
    pub issues: Vec<Issue>,
    /// 実行しない理由。`None` なら実行できる。
    pub skip: Option<SkipReason>,
}

impl PlanItem {
    pub fn is_ready(&self) -> bool {
        self.skip.is_none()
    }
}

/// 実行しない理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    Missing,
    Excluded(ExcludeReason),
    /// ドットファイルや UTF-8 でない名前など、タグを扱えない名前。
    NotTaggable,
    /// 名前の検証でエラーがある（§4.4）。
    InvalidName,
    /// 変更後の名前のファイルが既にある。
    Collision,
    /// 同じ計画の中で変更後の名前が重なる。
    DuplicateTarget,
    /// フォルダを自分の中へ移そうとしている。
    IntoItself,
    /// 自動タグのフォルダ（タグの付いたフォルダ）ではない。
    NotAutoTag,
    /// ロックされている（Finder の「ロック」など、変更できない印が付いている。R-087）。
    Locked,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "見つかりません"),
            Self::Excluded(r) => write!(f, "対象外: {r}"),
            Self::NotTaggable => write!(f, "タグを扱えない名前です"),
            Self::InvalidName => write!(f, "変更後の名前に問題があります"),
            Self::Collision => write!(f, "同じ名前のファイルが既にあります"),
            Self::DuplicateTarget => write!(f, "他の項目と変更後の名前が重なります"),
            Self::IntoItself => write!(f, "フォルダを自分の中へは移せません"),
            Self::NotAutoTag => write!(f, "タグの付いたフォルダ（名前{{tg}}）ではありません"),
            Self::Locked => write!(
                f,
                "ロックされています（Finder の「情報を見る」でロックを外せます）"
            ),
        }
    }
}

/// リネーム計画。
#[derive(Debug, Clone)]
pub struct Plan {
    pub description: String,
    pub items: Vec<PlanItem>,
    /// 変更が不要だった件数（既にタグが付いている等）。
    pub unchanged: usize,
}

impl Plan {
    pub fn ready(&self) -> impl Iterator<Item = &PlanItem> {
        self.items.iter().filter(|i| i.is_ready())
    }

    pub fn ready_count(&self) -> usize {
        self.ready().count()
    }
}

/// 計画に必要な情報。
pub struct Planner<'a> {
    pub config: &'a Config,
    pub vocab: &'a Vocabulary,
    pub exclusions: Exclusions,
}

impl<'a> Planner<'a> {
    pub fn new(config: &'a Config, vocab: &'a Vocabulary, data_dir: &Path) -> Self {
        let exclusions = Exclusions::for_config(config, data_dir.to_owned());
        Self {
            config,
            vocab,
            exclusions,
        }
    }

    pub fn plan(&mut self, request: &Request) -> Plan {
        let mut draft = Draft::default();
        match request {
            // 違う階層の項目を一緒に選んだときは、深い物から順に名前を変える（親を先に変えると、
            // 中の項目のパスが古くなって失敗するため。R-121）
            Request::AddTags { targets, tags } => {
                for t in deepest_first(targets.iter()) {
                    self.retag(&mut draft, t, |cur| cur.extend(tags.iter().cloned()));
                }
            }
            Request::RemoveTags { targets, tags } => {
                for t in deepest_first(targets.iter()) {
                    self.retag(&mut draft, t, |cur| cur.retain(|c| !tags.contains(c)));
                }
            }
            Request::ReplaceTags { targets, pairs } => {
                for t in deepest_first(targets.iter()) {
                    self.retag(&mut draft, t, |cur| {
                        for c in cur.iter_mut() {
                            if let Some((_, to)) = pairs.iter().find(|(from, _)| from == c) {
                                *c = to.clone();
                            }
                        }
                    });
                }
            }
            Request::Rename { target, base } => self.rename_base(&mut draft, target, base),
            Request::RenameMany { items } => {
                let order = deepest_first(items.iter().map(|(p, _)| p));
                for target in order {
                    let Some((_, base)) = items.iter().find(|(p, _)| p == target) else {
                        continue;
                    };
                    self.rename_base(&mut draft, target, base);
                }
            }
            Request::Move { targets, dest } => {
                for t in targets {
                    self.move_item(&mut draft, t, dest);
                }
            }
            Request::ApplyAutoTags { dirs, scope } => {
                for dir in dirs {
                    self.apply_auto(&mut draft, dir, *scope);
                }
            }
        }
        draft.finish(request.describe(), self.config)
    }

    /// 現在のタグを `edit` で変えた名前へのリネームを加える。
    fn retag(&mut self, draft: &mut Draft, path: &Path, edit: impl FnOnce(&mut Vec<TagName>)) {
        let Some((name, is_dir)) = self.precheck(draft, path) else {
            return;
        };
        let Some(parsed) = TaggedName::parse(&name, is_dir) else {
            return draft.skip(path, path, SkipReason::NotTaggable);
        };
        let mut tags = parsed.tags.clone();
        edit(&mut tags);
        let new_name = parsed.with_tags(tags);
        draft.push(path, sibling(path, &new_name), &name, &new_name);
    }

    fn rename_base(&mut self, draft: &mut Draft, path: &Path, base: &str) {
        let Some((name, is_dir)) = self.precheck(draft, path) else {
            return;
        };
        let Some(parsed) = TaggedName::parse(&name, is_dir) else {
            return draft.skip(path, path, SkipReason::NotTaggable);
        };
        let new_name = parsed.with_base(base);
        draft.push(path, sibling(path, &new_name), &name, &new_name);
    }

    fn move_item(&mut self, draft: &mut Draft, path: &Path, dest: &Path) {
        if let Some(reason) = self.exclusions.check(dest) {
            return draft.skip(path, dest, SkipReason::Excluded(reason));
        }
        let Some((name, is_dir)) = self.precheck(draft, path) else {
            return;
        };
        if is_dir && dest.starts_with(path) {
            return draft.skip(path, dest, SkipReason::IntoItself);
        }
        let auto = autotag::tags_for_contents_of(dest);
        // ファイルは移動と同時に自動タグを付ける。フォルダは名前を変えずに移す
        // （中のファイルはサブフォルダの中になるので、自動では付けない。R-027）
        let new_name = match TaggedName::parse(&name, is_dir) {
            Some(parsed) if !is_dir && !auto.is_empty() => {
                let mut tags = parsed.tags.clone();
                tags.extend(auto.iter().cloned());
                parsed.with_tags(tags)
            }
            _ => name.clone(),
        };
        let to = dest.join(&new_name);
        draft.push(path, to, &name, &new_name);
    }

    fn apply_auto(&mut self, draft: &mut Draft, dir: &Path, scope: InheritScope) {
        if let Some(reason) = self.exclusions.check(dir) {
            return draft.skip(dir, dir, SkipReason::Excluded(reason));
        }
        // フォルダの全てのタグを継承する（R-086）
        let tags = autotag::auto_tags_of(dir);
        if tags.is_empty() {
            return draft.skip(dir, dir, SkipReason::NotAutoTag);
        }
        // 深い物から順に並んでいるので、フォルダの名前を変える前に中の項目の名前が変わる
        for (path, is_dir) in autotag::inherit_targets(dir, scope, &mut self.exclusions) {
            if is_dir {
                let tags = tags.clone();
                self.retag(draft, &path, |cur| cur.extend(tags));
            } else {
                self.add_auto_tags(draft, &path, None, &tags);
            }
        }
    }

    /// `file` に自動タグを足す。`moved_to` は先行する移動の後のパス（あれば）。
    fn add_auto_tags(
        &mut self,
        draft: &mut Draft,
        file: &Path,
        moved_to: Option<&Path>,
        auto: &[TagName],
    ) {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            return draft.skip(file, file, SkipReason::NotTaggable);
        };
        let Some(parsed) = TaggedName::parse(name, false) else {
            return;
        };
        let mut tags = parsed.tags.clone();
        tags.extend(auto.iter().cloned());
        let new_name = parsed.with_tags(tags);
        let from = moved_to.unwrap_or(file);
        if new_name == name {
            draft.unchanged += 1;
            return;
        }
        let collision = file.with_file_name(&new_name).symlink_metadata().is_ok();
        draft.push_checked(from, sibling(from, &new_name), name, &new_name, collision);
    }

    /// 存在・対象外・名前の文字コードを調べ、名前とフォルダかどうかを返す。
    fn precheck(&mut self, draft: &mut Draft, path: &Path) -> Option<(String, bool)> {
        let Ok(meta) = path.symlink_metadata() else {
            draft.skip(path, path, SkipReason::Missing);
            return None;
        };
        if let Some(reason) = self.exclusions.check(path) {
            draft.skip(path, path, SkipReason::Excluded(reason));
            return None;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            draft.skip(path, path, SkipReason::NotTaggable);
            return None;
        };
        Some((name.to_owned(), meta.is_dir()))
    }
}

/// 中に別の対象を含むフォルダがあれば、深い物から順に（同じ深さは元の順）。無ければ元の順のまま。
fn deepest_first<'p>(paths: impl Iterator<Item = &'p PathBuf>) -> Vec<&'p PathBuf> {
    let mut v: Vec<&PathBuf> = paths.collect();
    let set: std::collections::HashSet<&Path> = v.iter().map(|p| p.as_path()).collect();
    let nested = v
        .iter()
        .any(|p| p.ancestors().skip(1).any(|a| set.contains(a)));
    if nested {
        v.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    }
    v
}

/// ロックされているか（ユーザーかシステムの「変更不可」「追記のみ」の印。Finder の「ロック」は `uchg`）。
#[cfg(target_os = "macos")]
fn is_locked(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    // UF_IMMUTABLE・UF_APPEND・SF_IMMUTABLE・SF_APPEND（sys/stat.h）
    const LOCK_FLAGS: u32 = 0x0000_0002 | 0x0000_0004 | 0x0002_0000 | 0x0004_0000;
    path.symlink_metadata()
        .is_ok_and(|m| m.st_flags() & LOCK_FLAGS != 0)
}

#[cfg(not(target_os = "macos"))]
fn is_locked(_: &Path) -> bool {
    false
}

fn sibling(path: &Path, name: &str) -> PathBuf {
    path.with_file_name(name)
}

/// 計画の組み立て途中。
#[derive(Default)]
struct Draft {
    items: Vec<PlanItem>,
    unchanged: usize,
}

impl Draft {
    fn skip(&mut self, from: &Path, to: &Path, reason: SkipReason) {
        self.items.push(PlanItem {
            from: from.to_owned(),
            to: to.to_owned(),
            issues: Vec::new(),
            skip: Some(reason),
        });
    }

    /// 変更前後の名前を検証し、衝突を実際のファイルで調べて加える。
    fn push(&mut self, from: &Path, to: PathBuf, old_name: &str, new_name: &str) {
        if from == to {
            self.unchanged += 1;
            return;
        }
        let collision = to.symlink_metadata().is_ok() && !same_file(from, &to);
        self.push_checked(from, to, old_name, new_name, collision);
    }

    fn push_checked(
        &mut self,
        from: &Path,
        to: PathBuf,
        old_name: &str,
        new_name: &str,
        collision: bool,
    ) {
        let issues = validate::check_rename(old_name, new_name);
        let skip = if validate::has_error(&issues) {
            Some(SkipReason::InvalidName)
        } else if collision {
            Some(SkipReason::Collision)
        } else if is_locked(from)
            || from.parent().is_some_and(is_locked)
            || to.parent().is_some_and(is_locked)
        {
            // 項目自体か、名前を書き換えるフォルダがロックされていると、macOS が変更を拒む（R-087）
            Some(SkipReason::Locked)
        } else {
            None
        };
        self.items.push(PlanItem {
            from: from.to_owned(),
            to,
            issues,
            skip,
        });
    }

    /// 計画内の重なりと、Windows から見たパスの長さを調べて仕上げる。
    fn finish(mut self, description: String, config: &Config) -> Plan {
        // 大文字小文字を区別しないファイルシステム（APFS・SMB の既定）を前提に比べる
        let mut seen = HashSet::new();
        for item in self.items.iter_mut().filter(|i| i.skip.is_none()) {
            if !seen.insert(item.to.to_string_lossy().to_lowercase()) {
                item.skip = Some(SkipReason::DuplicateTarget);
            }
            if let Some(len) = windows_path_len(&item.to, config)
                && len > WINDOWS_MAX_PATH
            {
                item.issues.push(Issue {
                    problem: NameProblem::PathTooLong(len),
                    severity: Severity::Warning,
                });
            }
        }
        Plan {
            description,
            items: self.items,
            unchanged: self.unchanged,
        }
    }
}

/// Windows の従来のパス長の上限（MAX_PATH）。
const WINDOWS_MAX_PATH: usize = 260;

/// Windows から見たときのパスの長さ（UTF-16 単位）。対応するルートが無ければ `None`。
fn windows_path_len(path: &Path, config: &Config) -> Option<usize> {
    let root = config
        .windows_roots
        .iter()
        .find(|r| path.starts_with(&r.path))?;
    let rel = path.strip_prefix(&root.path).ok()?;
    let rel_len: usize = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().encode_utf16().count() + 1)
        .sum();
    Some(root.share_path.encode_utf16().count() + rel_len)
}

/// 同じファイルを指すか（大文字小文字だけのリネームで衝突と誤判定しないため）。
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (a.symlink_metadata(), b.symlink_metadata()) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    fn t(s: &str) -> TagName {
        TagName::new(s).unwrap()
    }

    fn plan(root: &Path, req: Request) -> Plan {
        let config = Config::default();
        let vocab = Vocabulary::default();
        Planner::new(&config, &vocab, &root.join("data")).plan(&req)
    }

    fn names(plan: &Plan) -> Vec<(String, String)> {
        let n = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        plan.ready().map(|i| (n(&i.from), n(&i.to))).collect()
    }

    #[test]
    fn add_and_remove() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a.pdf"), "").unwrap();
        fs::write(r.join("b{iv}.pdf"), "").unwrap();
        fs::create_dir(r.join("dir")).unwrap();
        let targets = vec![r.join("a.pdf"), r.join("b{iv}.pdf"), r.join("dir")];

        let p = plan(
            r,
            Request::AddTags {
                targets: targets.clone(),
                tags: vec![t("iv")],
            },
        );
        assert_eq!(
            names(&p),
            [
                ("a.pdf".into(), "a{iv}.pdf".into()),
                ("dir".into(), "dir{iv}".into())
            ]
        );
        assert_eq!(p.unchanged, 1);

        let p = plan(
            r,
            Request::RemoveTags {
                targets,
                tags: vec![t("iv")],
            },
        );
        assert_eq!(names(&p), [("b{iv}.pdf".into(), "b.pdf".into())]);
    }

    #[test]
    fn nested_targets_all_retagged() {
        // 違う階層の項目を一緒に選んでも、全て付く（R-121）
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("dir/sub")).unwrap();
        fs::write(r.join("dir/sub/a.pdf"), "").unwrap();
        let targets = vec![r.join("dir"), r.join("dir/sub"), r.join("dir/sub/a.pdf")];
        let p = plan(
            r,
            Request::AddTags {
                targets,
                tags: vec![t("iv")],
            },
        );
        assert_eq!(p.ready_count(), 3);
        let journal = crate::journal::Journal::new(r.join("j.jsonl"));
        let out = crate::exec::execute(&p, &journal, None).unwrap();
        assert!(out.failed.is_empty(), "{:?}", out.failed);
        assert!(r.join("dir{iv}/sub{iv}/a{iv}.pdf").exists());
    }

    #[test]
    fn replace_tag() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a{wk_tx}.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::ReplaceTags {
                targets: vec![r.join("a{wk_tx}.pdf")],
                pairs: vec![(t("wk"), t("wo"))],
            },
        );
        assert!(p.items[0].to.to_string_lossy().contains("wo"));
        assert!(!p.items[0].to.to_string_lossy().contains("wk"));
    }

    #[test]
    fn skips() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a.pdf"), "").unwrap();
        fs::write(r.join("a{iv}.pdf"), "").unwrap();
        fs::write(r.join(".env"), "").unwrap();
        fs::create_dir_all(r.join("repo/.git")).unwrap();
        fs::write(r.join("repo/x.txt"), "").unwrap();
        let p = plan(
            r,
            Request::AddTags {
                targets: vec![
                    r.join("a.pdf"),
                    r.join(".env"),
                    r.join("repo/x.txt"),
                    r.join("nope.txt"),
                ],
                tags: vec![t("iv")],
            },
        );
        let skips: Vec<_> = p.items.iter().map(|i| i.skip.clone()).collect();
        assert!(matches!(skips[0], Some(SkipReason::Collision)));
        assert!(matches!(
            skips[1],
            Some(SkipReason::Excluded(ExcludeReason::Hidden(_)))
        ));
        // Git 管理のフォルダは既定で操作できる（R-136）
        assert_eq!(skips[2], None);
        assert!(matches!(skips[3], Some(SkipReason::Missing)));
        // 設定でオフにすれば従来どおり除外する
        let config = Config {
            git_folders: false,
            ..Config::default()
        };
        let vocab = Vocabulary::default();
        let p = Planner::new(&config, &vocab, &r.join("data")).plan(&Request::AddTags {
            targets: vec![r.join("repo/x.txt")],
            tags: vec![t("iv")],
        });
        assert!(matches!(
            p.items[0].skip,
            Some(SkipReason::Excluded(ExcludeReason::Marker { .. }))
        ));
    }

    #[test]
    fn duplicate_targets() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a{xa}.pdf"), "").unwrap();
        fs::write(r.join("a{ya}.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::RemoveTags {
                targets: vec![r.join("a{xa}.pdf"), r.join("a{ya}.pdf")],
                tags: vec![t("xa"), t("ya")],
            },
        );
        assert_eq!(p.ready_count(), 1);
        assert_eq!(p.items[1].skip, Some(SkipReason::DuplicateTarget));
    }

    #[test]
    fn rename_keeps_tags() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("old{iv}.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::Rename {
                target: r.join("old{iv}.pdf"),
                base: "new".into(),
            },
        );
        assert_eq!(names(&p), [("old{iv}.pdf".into(), "new{iv}.pdf".into())]);
        let p = plan(
            r,
            Request::Rename {
                target: r.join("old{iv}.pdf"),
                base: "a:b".into(),
            },
        );
        assert_eq!(p.items[0].skip, Some(SkipReason::InvalidName));
    }

    #[test]
    fn move_applies_auto_tags() {
        let tmp = tempdir();
        let r = tmp.path();
        // 「税金{tx}」は自動タグのフォルダ。親の「仕事{wk}」のタグは継承しない（R-027）
        let dest = r.join("仕事{wk}/税金{tx}");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(r.join("src/sub")).unwrap();
        fs::write(r.join("src/a.pdf"), "").unwrap();
        fs::write(r.join("src/sub/b.pdf"), "").unwrap();

        let p = plan(
            r,
            Request::Move {
                targets: vec![r.join("src/a.pdf"), r.join("src/sub")],
                dest: dest.clone(),
            },
        );
        let items: Vec<_> = p.ready().map(|i| (i.from.clone(), i.to.clone())).collect();
        // フォルダの中のファイル（sub/b.pdf）には自動では付けない
        assert_eq!(
            items,
            [
                (r.join("src/a.pdf"), dest.join("a{tx}.pdf")),
                (r.join("src/sub"), dest.join("sub"))
            ]
        );
    }

    #[test]
    fn move_into_itself_is_skipped() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("a/b")).unwrap();
        let p = plan(
            r,
            Request::Move {
                targets: vec![r.join("a")],
                dest: r.join("a/b"),
            },
        );
        assert_eq!(p.items[0].skip, Some(SkipReason::IntoItself));
    }

    #[test]
    fn apply_auto_tags_from_multi_tag_folder() {
        // タグが複数のフォルダは、全てのタグを継承する（R-086）
        let tmp = tempdir();
        let r = tmp.path();
        let dir = r.join("amgen{ag_wk}");
        fs::create_dir_all(dir.join("入社")).unwrap();
        fs::write(dir.join("契約.pdf"), "").unwrap();
        fs::write(dir.join("メモ{wk}.txt"), "").unwrap();
        fs::write(dir.join("入社/書類.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::ApplyAutoTags {
                dirs: vec![dir.clone()],
                scope: InheritScope::Everything,
            },
        );
        assert_eq!(
            names(&p),
            [
                ("書類.pdf".into(), "書類{ag_wk}.pdf".into()),
                ("メモ{wk}.txt".into(), "メモ{ag_wk}.txt".into()),
                ("入社".into(), "入社{ag_wk}".into()),
                ("契約.pdf".into(), "契約{ag_wk}.pdf".into()),
            ]
        );
        // 移したファイルにも全てのタグが付く
        fs::write(r.join("外.txt"), "").unwrap();
        let p = plan(
            r,
            Request::Move {
                targets: vec![r.join("外.txt")],
                dest: dir.clone(),
            },
        );
        assert_eq!(names(&p), [("外.txt".into(), "外{ag_wk}.txt".into())]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locked_items_are_skipped() {
        // Finder の「ロック」（uchg）の付いたファイルは、実行前に理由を示して外す（R-087）
        let tmp = tempdir();
        let r = tmp.path();
        let dir = r.join("work{wk}");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("locked.pdf"), "").unwrap();
        fs::write(dir.join("free.pdf"), "").unwrap();
        let chflags = |flag: &str| {
            assert!(
                std::process::Command::new("chflags")
                    .arg(flag)
                    .arg(dir.join("locked.pdf"))
                    .status()
                    .unwrap()
                    .success()
            );
        };
        chflags("uchg");
        let p = plan(
            r,
            Request::ApplyAutoTags {
                dirs: vec![dir.clone()],
                scope: InheritScope::Files,
            },
        );
        let locked = p
            .items
            .iter()
            .find(|i| i.from.ends_with("locked.pdf"))
            .unwrap();
        assert_eq!(locked.skip, Some(SkipReason::Locked));
        let free = p
            .items
            .iter()
            .find(|i| i.from.ends_with("free.pdf"))
            .unwrap();
        assert!(free.is_ready());
        chflags("nouchg");
    }

    #[test]
    fn apply_auto_tags_direct_and_recursive() {
        let tmp = tempdir();
        let r = tmp.path();
        let pj = r.join("案件{pa}");
        fs::create_dir_all(pj.join("資料")).unwrap();
        fs::write(pj.join("x.txt"), "").unwrap();
        fs::write(pj.join("資料/y{pa}.txt"), "").unwrap();
        fs::write(pj.join("資料/z.txt"), "").unwrap();
        let auto = |scope| Request::ApplyAutoTags {
            dirs: vec![pj.clone()],
            scope,
        };
        // 直下のファイルだけ
        let p = plan(r, auto(InheritScope::Files));
        assert_eq!(names(&p), [("x.txt".into(), "x{pa}.txt".into())]);
        // サブフォルダへ継承: 1階層下のフォルダだけ（中のファイルには付けない。R-043）
        let p = plan(r, auto(InheritScope::Subfolders));
        assert_eq!(names(&p), [("資料".into(), "資料{pa}".into())]);
        // 全階層のサブフォルダとファイル: 中の項目が先、フォルダが後（既に付いている物は変更不要）
        let p = plan(r, auto(InheritScope::Everything));
        assert_eq!(
            names(&p),
            [
                ("z.txt".into(), "z{pa}.txt".into()),
                ("x.txt".into(), "x{pa}.txt".into()),
                ("資料".into(), "資料{pa}".into()),
            ]
        );
        assert_eq!(p.unchanged, 1);
        // タグの無いフォルダは対象外
        fs::create_dir(r.join("普通")).unwrap();
        let p = plan(
            r,
            Request::ApplyAutoTags {
                dirs: vec![r.join("普通")],
                scope: InheritScope::Files,
            },
        );
        assert_eq!(p.items[0].skip, Some(SkipReason::NotAutoTag));
    }

    #[test]
    fn rename_many_keeps_tags_and_ext() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("報告書1{iv}.pdf"), "").unwrap();
        fs::create_dir(r.join("資料{pa}")).unwrap();
        let p = plan(
            r,
            Request::RenameMany {
                items: vec![
                    (r.join("報告書1{iv}.pdf"), "レポート1".into()),
                    (r.join("資料{pa}"), "書類".into()),
                ],
            },
        );
        assert_eq!(
            names(&p),
            [
                ("報告書1{iv}.pdf".into(), "レポート1{iv}.pdf".into()),
                ("資料{pa}".into(), "書類{pa}".into())
            ]
        );
    }

    #[test]
    fn windows_path_length_warning() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a.pdf"), "").unwrap();
        let config = Config {
            windows_roots: vec![crate::config::WindowsRoot {
                path: r.to_owned(),
                share_path: "x".repeat(255),
            }],
            ..Config::default()
        };
        let vocab = Vocabulary::default();
        let p = Planner::new(&config, &vocab, &r.join("data")).plan(&Request::AddTags {
            targets: vec![r.join("a.pdf")],
            tags: vec![t("iv")],
        });
        assert!(p.items[0].is_ready());
        assert!(matches!(
            p.items[0].issues[..],
            [Issue {
                problem: NameProblem::PathTooLong(_),
                severity: Severity::Warning
            }]
        ));
    }
}
