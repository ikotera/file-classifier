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

use crate::autotag;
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
    /// フォルダへ移動する（R-002）。移動先で自動タグがオンなら、そのタグも付ける（R-010）。
    Move {
        targets: Vec<PathBuf>,
        dest: PathBuf,
    },
    /// フォルダ（複数可）の中の全ファイルに自動タグを付け直す（R-010）。
    ApplyAutoTags { dirs: Vec<PathBuf> },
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
            Self::Rename { target, base } => format!("名前変更 {} → {base}", name(target)),
            Self::Move { targets, dest } => {
                format!("移動 → {}（{} 件）", name(dest), targets.len())
            }
            Self::ApplyAutoTags { dirs } => match dirs.as_slice() {
                [dir] => format!("自動タグ適用 {}", name(dir)),
                _ => format!("自動タグ適用（{} フォルダ）", dirs.len()),
            },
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
        let exclusions = Exclusions::new(config.exclude.clone(), data_dir.to_owned());
        Self {
            config,
            vocab,
            exclusions,
        }
    }

    pub fn plan(&mut self, request: &Request) -> Plan {
        let mut draft = Draft::default();
        match request {
            Request::AddTags { targets, tags } => {
                for t in targets {
                    self.retag(&mut draft, t, |cur| cur.extend(tags.iter().cloned()));
                }
            }
            Request::RemoveTags { targets, tags } => {
                for t in targets {
                    self.retag(&mut draft, t, |cur| cur.retain(|c| !tags.contains(c)));
                }
            }
            Request::Rename { target, base } => self.rename_base(&mut draft, target, base),
            Request::Move { targets, dest } => {
                for t in targets {
                    self.move_item(&mut draft, t, dest);
                }
            }
            Request::ApplyAutoTags { dirs } => {
                // 他の対象の中にあるフォルダは、外側の走査に含まれるので除く
                for dir in dirs
                    .iter()
                    .filter(|d| !dirs.iter().any(|o| o != *d && d.starts_with(o)))
                {
                    self.apply_auto(&mut draft, dir);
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
        let new_name = parsed.with_tags(tags, self.vocab);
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
        // ファイルは移動と同時に自動タグを付ける。フォルダは名前を変えずに移し、中のファイルに付ける
        let new_name = match TaggedName::parse(&name, is_dir) {
            Some(parsed) if !is_dir && !auto.is_empty() => {
                let mut tags = parsed.tags.clone();
                tags.extend(auto.iter().cloned());
                parsed.with_tags(tags, self.vocab)
            }
            _ => name.clone(),
        };
        let to = dest.join(&new_name);
        draft.push(path, to.clone(), &name, &new_name);
        if is_dir && !auto.is_empty() {
            // 移動後のパスで中のファイルに自動タグを付ける。衝突は移動前の場所で調べる
            for file in autotag::walk_files(path, &mut self.exclusions) {
                let Ok(rel) = file.strip_prefix(path) else {
                    continue;
                };
                self.add_auto_tags(draft, &file, Some(&to.join(rel)), &auto);
            }
        }
    }

    fn apply_auto(&mut self, draft: &mut Draft, dir: &Path) {
        if let Some(reason) = self.exclusions.check(dir) {
            return draft.skip(dir, dir, SkipReason::Excluded(reason));
        }
        for file in autotag::walk_files(dir, &mut self.exclusions) {
            let Some(parent) = file.parent() else {
                continue;
            };
            let auto = autotag::tags_for_contents_of(parent);
            if !auto.is_empty() {
                self.add_auto_tags(draft, &file, None, &auto);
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
        let new_name = parsed.with_tags(tags, self.vocab);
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
        fs::write(r.join("b{inv}.pdf"), "").unwrap();
        fs::create_dir(r.join("dir")).unwrap();
        let targets = vec![r.join("a.pdf"), r.join("b{inv}.pdf"), r.join("dir")];

        let p = plan(
            r,
            Request::AddTags {
                targets: targets.clone(),
                tags: vec![t("inv")],
            },
        );
        assert_eq!(
            names(&p),
            [
                ("a.pdf".into(), "a{inv}.pdf".into()),
                ("dir".into(), "dir{inv}".into())
            ]
        );
        assert_eq!(p.unchanged, 1);

        let p = plan(
            r,
            Request::RemoveTags {
                targets,
                tags: vec![t("inv")],
            },
        );
        assert_eq!(names(&p), [("b{inv}.pdf".into(), "b.pdf".into())]);
    }

    #[test]
    fn skips() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a.pdf"), "").unwrap();
        fs::write(r.join("a{inv}.pdf"), "").unwrap();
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
                tags: vec![t("inv")],
            },
        );
        let skips: Vec<_> = p.items.iter().map(|i| i.skip.clone()).collect();
        assert!(matches!(skips[0], Some(SkipReason::Collision)));
        assert!(matches!(
            skips[1],
            Some(SkipReason::Excluded(ExcludeReason::Hidden(_)))
        ));
        assert!(matches!(
            skips[2],
            Some(SkipReason::Excluded(ExcludeReason::Marker { .. }))
        ));
        assert!(matches!(skips[3], Some(SkipReason::Missing)));
    }

    #[test]
    fn duplicate_targets() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a{x}.pdf"), "").unwrap();
        fs::write(r.join("a{y}.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::RemoveTags {
                targets: vec![r.join("a{x}.pdf"), r.join("a{y}.pdf")],
                tags: vec![t("x"), t("y")],
            },
        );
        assert_eq!(p.ready_count(), 1);
        assert_eq!(p.items[1].skip, Some(SkipReason::DuplicateTarget));
    }

    #[test]
    fn rename_keeps_tags() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("old{inv}.pdf"), "").unwrap();
        let p = plan(
            r,
            Request::Rename {
                target: r.join("old{inv}.pdf"),
                base: "new".into(),
            },
        );
        assert_eq!(names(&p), [("old{inv}.pdf".into(), "new{inv}.pdf".into())]);
        let p = plan(
            r,
            Request::Rename {
                target: r.join("old{inv}.pdf"),
                base: "a:b".into(),
            },
        );
        assert_eq!(p.items[0].skip, Some(SkipReason::InvalidName));
    }

    #[test]
    fn move_applies_auto_tags() {
        let tmp = tempdir();
        let r = tmp.path();
        let work = r.join("work{work}");
        fs::create_dir_all(work.join("tax{tax}")).unwrap();
        fs::create_dir_all(r.join("src/sub")).unwrap();
        fs::write(r.join("src/a.pdf"), "").unwrap();
        fs::write(r.join("src/sub/b.pdf"), "").unwrap();
        crate::autotag::enable(&work).unwrap();
        let dest = work.join("tax{tax}");

        let p = plan(
            r,
            Request::Move {
                targets: vec![r.join("src/a.pdf"), r.join("src/sub")],
                dest: dest.clone(),
            },
        );
        let items: Vec<_> = p.ready().map(|i| (i.from.clone(), i.to.clone())).collect();
        assert_eq!(
            items,
            [
                (r.join("src/a.pdf"), dest.join("a{work}.pdf")),
                (r.join("src/sub"), dest.join("sub")),
                (dest.join("sub/b.pdf"), dest.join("sub/b{work}.pdf")),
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
    fn apply_auto_tags_to_tree() {
        let tmp = tempdir();
        let r = tmp.path();
        let pj = r.join("pj{pj-a}");
        fs::create_dir_all(pj.join("docs{doc}")).unwrap();
        fs::write(pj.join("x.txt"), "").unwrap();
        fs::write(pj.join("docs{doc}/y{pj-a}.txt"), "").unwrap();
        fs::write(pj.join("docs{doc}/z.txt"), "").unwrap();
        crate::autotag::enable(&pj).unwrap();
        crate::autotag::enable(&pj.join("docs{doc}")).unwrap();
        // 内側のフォルダを重ねて指定しても二重にならない
        let p = plan(
            r,
            Request::ApplyAutoTags {
                dirs: vec![pj.clone(), pj.join("docs{doc}")],
            },
        );
        assert_eq!(
            names(&p),
            [
                ("y{pj-a}.txt".into(), "y{doc_pj-a}.txt".into()),
                ("z.txt".into(), "z{doc_pj-a}.txt".into()),
                ("x.txt".into(), "x{pj-a}.txt".into()),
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
            tags: vec![t("inv")],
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
