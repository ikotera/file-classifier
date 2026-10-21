//! 計画の実行、取り消し、再試行（PLAN.md §6.2）。
//!
//! - 衝突した件は実行せず、失敗として記録して残りを続ける。
//! - ボリュームをまたぐ移動はコピー＋削除で行う。
//! - 取り消しは操作で成功したリネームを逆順に戻す。分割実行の上限はかけない。
//! - 再試行は操作で失敗した件（その後の再試行で成功した件を除く）をもう一度実行する。

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::journal::{Journal, OpSummary, Record, new_op_id, now_secs};
use crate::plan::{Plan, PlanItem, SkipReason, same_file};

/// 実行結果。
#[derive(Debug, Default)]
pub struct Outcome {
    /// 記録した操作 ID。実行する件が無ければ `None`。
    pub op_id: Option<String>,
    pub done: Vec<PlanItem>,
    pub failed: Vec<(PlanItem, String)>,
    /// 分割実行の上限で実行しなかった件数。
    pub remaining: usize,
}

impl Outcome {
    /// 成功したリネームの（変更前, 変更後）。登録済フォルダのパスの追従に使う。
    pub fn renames(&self) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
        self.done
            .iter()
            .map(|i| (i.from.clone(), i.to.clone()))
            .collect()
    }
}

/// 各件の前に（何件目（0 から）, 全件数, その件）で呼ぶ知らせ先。
pub type ReportFn<'a> = &'a (dyn Fn(usize, usize, &PlanItem) + Sync);

/// 実行の進み具合の知らせ先と中止の旗（R-111）。
#[derive(Clone, Copy, Default)]
pub struct Progress<'a> {
    /// 各件の前に（何件目（0 から）, 全件数, その件）で呼ぶ。
    pub report: Option<ReportFn<'a>>,
    /// 立ったら、残りの件を実行せずに止める（実行済みの件は記録に残り、取り消せる）。
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
}

/// 計画の実行可能な件を実行する。`limit` は分割実行の上限。
pub fn execute(plan: &Plan, journal: &Journal, limit: Option<usize>) -> io::Result<Outcome> {
    run(plan, journal, limit, None, None, Progress::default())
}

/// [`execute`] と同じだが、進み具合を知らせ、途中で止められる（R-111）。
pub fn execute_with(
    plan: &Plan,
    journal: &Journal,
    limit: Option<usize>,
    progress: Progress<'_>,
) -> io::Result<Outcome> {
    run(plan, journal, limit, None, None, progress)
}

fn run(
    plan: &Plan,
    journal: &Journal,
    limit: Option<usize>,
    undo_of: Option<String>,
    retry_of: Option<String>,
    progress: Progress<'_>,
) -> io::Result<Outcome> {
    let ready: Vec<&PlanItem> = plan.ready().collect();
    let take = limit.map_or(ready.len(), |l| l.min(ready.len()));
    let mut outcome = Outcome {
        remaining: ready.len() - take,
        ..Outcome::default()
    };
    if take == 0 {
        return Ok(outcome);
    }
    let id = new_op_id(&journal.ops()?);
    journal.append(&Record::Op {
        id: id.clone(),
        time: now_secs(),
        description: plan.description.clone(),
        undo_of,
        retry_of,
    })?;
    for (i, item) in ready.into_iter().take(take).enumerate() {
        if progress
            .cancel
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
        {
            outcome.remaining += take - i;
            break;
        }
        if let Some(report) = progress.report {
            report(i, take, item);
        }
        let result = rename(&item.from, &item.to);
        journal.append(&Record::Rename {
            op: id.clone(),
            from: item.from.clone(),
            to: item.to.clone(),
            error: result.as_ref().err().map(ToString::to_string),
        })?;
        match result {
            Ok(()) => outcome.done.push(item.clone()),
            Err(e) => outcome.failed.push((item.clone(), e.to_string())),
        }
    }
    outcome.op_id = Some(id);
    Ok(outcome)
}

/// アプリの外の仕組みで行った移動（ゴミ箱へ移す等）を、1つの操作として記録する。
/// 各件は（元のパス, 移動後のパスまたはエラー）。記録しておけば [`undo`] で元に戻せる。
pub fn record_external(
    journal: &Journal,
    description: &str,
    results: Vec<(PathBuf, Result<PathBuf, String>)>,
) -> io::Result<Outcome> {
    let mut outcome = Outcome::default();
    if results.is_empty() {
        return Ok(outcome);
    }
    let id = new_op_id(&journal.ops()?);
    journal.append(&Record::Op {
        id: id.clone(),
        time: now_secs(),
        description: description.to_owned(),
        undo_of: None,
        retry_of: None,
    })?;
    for (from, result) in results {
        let (to, error) = match result {
            Ok(to) => (to, None),
            Err(e) => (from.clone(), Some(e)),
        };
        journal.append(&Record::Rename {
            op: id.clone(),
            from: from.clone(),
            to: to.clone(),
            error: error.clone(),
        })?;
        let item = PlanItem {
            from,
            to,
            issues: Vec::new(),
            skip: None,
        };
        match error {
            None => outcome.done.push(item),
            Some(e) => outcome.failed.push((item, e)),
        }
    }
    outcome.op_id = Some(id);
    Ok(outcome)
}

/// 上書きしないリネーム。直前に変更後の名前の有無を調べる。
/// ボリュームをまたぐ移動は、コピーしてから元を消す（[`crate::transfer`]）。
fn rename(from: &Path, to: &Path) -> Result<(), RenameError> {
    if to.symlink_metadata().is_ok() && !same_file(from, to) {
        return Err(RenameError::Exists);
    }
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            crate::transfer::move_across(from, to).map_err(RenameError::Io)
        }
        other => other.map_err(RenameError::Io),
    }
}

#[derive(Debug)]
enum RenameError {
    Exists,
    Io(io::Error),
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => write!(f, "同じ名前のファイルが既にあります"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// 取り消し・再試行の対象を選べなかった理由。
#[derive(Debug)]
pub enum SelectError {
    Io(io::Error),
    NotFound(String),
    NothingToDo,
    AlreadyUndone(String),
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "ジャーナルを読めません: {e}"),
            Self::NotFound(id) => write!(f, "操作 {id} は記録にありません"),
            Self::NothingToDo => write!(f, "対象の操作がありません"),
            Self::AlreadyUndone(id) => write!(f, "操作 {id} は取り消し済みです"),
        }
    }
}

impl std::error::Error for SelectError {}

impl From<io::Error> for SelectError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 取り消しの計画を作る。`op_id` が無ければ、取り消していない最後の操作を選ぶ。
pub fn plan_undo(journal: &Journal, op_id: Option<&str>) -> Result<(Plan, String), SelectError> {
    let ops = journal.ops()?;
    let undone = |id: &str| ops.iter().any(|o| o.undo_of.as_deref() == Some(id));
    let target = match op_id {
        Some(id) => {
            let op = find(&ops, id)?;
            if undone(id) {
                return Err(SelectError::AlreadyUndone(id.to_owned()));
            }
            op
        }
        None => ops
            .iter()
            .rev()
            .find(|o| o.undo_of.is_none() && !o.succeeded.is_empty() && !undone(&o.id))
            .ok_or(SelectError::NothingToDo)?,
    };
    // 後から実行した件がフォルダの名前を変えていると、先の件の変更後のパスは今そこに無い。
    // 取り消しは後の件から戻すので、各件はその時点の位置（後の件の変更を当てはめた位置）で確かめる
    let done = &target.succeeded;
    let items = (0..done.len())
        .rev()
        .map(|i| {
            let (from, to) = &done[i];
            let now = |p: &Path| moved_by(p, &done[i + 1..]);
            reverse_item_at(to, from, &now(to), &now(from))
        })
        .collect();
    let plan = Plan {
        description: format!("取り消し: {}", target.description),
        items,
        unchanged: 0,
    };
    Ok((plan, target.id.clone()))
}

/// 取り消しを実行する。
pub fn undo(journal: &Journal, op_id: Option<&str>) -> Result<(Plan, Outcome), SelectError> {
    let (plan, target) = plan_undo(journal, op_id)?;
    let outcome = run(
        &plan,
        journal,
        None,
        Some(target),
        None,
        Progress::default(),
    )?;
    Ok((plan, outcome))
}

/// 再試行の計画を作る。`op_id` が無ければ、未解決の失敗がある最後の操作を選ぶ。
pub fn plan_retry(journal: &Journal, op_id: Option<&str>) -> Result<(Plan, String), SelectError> {
    let ops = journal.ops()?;
    let pending = |op: &OpSummary| -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
        let resolved: Vec<_> = ops
            .iter()
            .filter(|o| o.retry_of.as_deref() == Some(&op.id))
            .flat_map(|o| o.succeeded.iter())
            .collect();
        op.failed
            .iter()
            // 外部の操作（record_external）の失敗は変更後のパスを持たないため再試行しない
            .filter(|(f, t, _)| f != t)
            .map(|(f, t, _)| (f.clone(), t.clone()))
            .filter(|pair| !resolved.contains(&pair))
            .collect()
    };
    let target = match op_id {
        Some(id) => find(&ops, id)?,
        None => ops
            .iter()
            .rev()
            .find(|o| o.retry_of.is_none() && !pending(o).is_empty())
            .ok_or(SelectError::NothingToDo)?,
    };
    let items = pending(target)
        .iter()
        .map(|(from, to)| reverse_item(from, to))
        .collect();
    let plan = Plan {
        description: format!("再試行: {}", target.description),
        items,
        unchanged: 0,
    };
    Ok((plan, target.id.clone()))
}

/// 再試行を実行する。
pub fn retry(
    journal: &Journal,
    op_id: Option<&str>,
    limit: Option<usize>,
) -> Result<(Plan, Outcome), SelectError> {
    let (plan, target) = plan_retry(journal, op_id)?;
    let outcome = run(
        &plan,
        journal,
        limit,
        None,
        Some(target),
        Progress::default(),
    )?;
    Ok((plan, outcome))
}

fn find<'a>(ops: &'a [OpSummary], id: &str) -> Result<&'a OpSummary, SelectError> {
    ops.iter()
        .find(|o| o.id == id)
        .ok_or_else(|| SelectError::NotFound(id.to_owned()))
}

/// `from → to` の1件を、現在のファイルの状態で検証して作る。
fn reverse_item(from: &Path, to: &Path) -> PlanItem {
    reverse_item_at(from, to, from, to)
}

/// `from → to` の1件を作る。検証は、今それぞれがある位置 `from_now`・`to_now` で行う。
fn reverse_item_at(from: &Path, to: &Path, from_now: &Path, to_now: &Path) -> PlanItem {
    let skip = if from_now.symlink_metadata().is_err() {
        Some(SkipReason::Missing)
    } else if to_now.symlink_metadata().is_ok() && !same_file(from_now, to_now) {
        Some(SkipReason::Collision)
    } else {
        None
    };
    PlanItem {
        from: from.to_owned(),
        to: to.to_owned(),
        issues: Vec::new(),
        skip,
    }
}

/// `renames` を順に実行した後に、`path` がある位置。
fn moved_by(path: &Path, renames: &[(PathBuf, PathBuf)]) -> PathBuf {
    let mut path = path.to_owned();
    for (from, to) in renames {
        if let Ok(rest) = path.strip_prefix(from) {
            path = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::plan::{Planner, Request};
    use crate::tag::TagName;
    use crate::test_util::tempdir;
    use crate::vocab::Vocabulary;
    use std::fs;

    fn listing(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn add(root: &Path, files: &[&str], tag: &str) -> Plan {
        let config = Config::default();
        let vocab = Vocabulary::default();
        let targets: Vec<PathBuf> = files.iter().map(|f| root.join(f)).collect();
        Planner::new(&config, &vocab, &root.join("data")).plan(&Request::AddTags {
            targets,
            tags: vec![TagName::new(tag).unwrap()],
        })
    }

    #[test]
    fn undo_nested_folder_renames() {
        // 中のフォルダ、外のフォルダの順に名前を変えた操作も、取り消しで全て戻る
        let tmp = tempdir();
        let root = tmp.path().join("files");
        let pj = root.join("案件{pa}");
        fs::create_dir_all(pj.join("資料/深い")).unwrap();
        fs::write(pj.join("資料/深い/z.txt"), "").unwrap();
        let journal = Journal::new(tmp.path().join("journal.jsonl"));
        let config = Config::default();
        let vocab = crate::vocab::Vocabulary::default();
        let plan =
            Planner::new(&config, &vocab, &tmp.path().join("data")).plan(&Request::ApplyAutoTags {
                dirs: vec![pj.clone()],
                scope: crate::autotag::InheritScope::Everything,
            });
        let outcome = execute(&plan, &journal, None).unwrap();
        assert_eq!(outcome.done.len(), 3);
        assert!(pj.join("資料{pa}/深い{pa}/z{pa}.txt").exists());
        let (_, outcome) = undo(&journal, None).unwrap();
        assert_eq!(outcome.done.len(), 3);
        assert!(pj.join("資料/深い/z.txt").exists());
    }

    #[test]
    fn execute_and_undo_restores_bytes() {
        let tmp = tempdir();
        let root = tmp.path().join("files");
        fs::create_dir(&root).unwrap();
        let nfd = "か\u{3099}いド.pdf";
        for f in [nfd, "b.txt"] {
            fs::write(root.join(f), "").unwrap();
        }
        let before = listing(&root);
        let journal = Journal::new(tmp.path().join("journal.jsonl"));

        let outcome = execute(&add(&root, &[nfd, "b.txt"], "iv"), &journal, None).unwrap();
        assert_eq!(outcome.done.len(), 2);
        assert_eq!(listing(&root), ["b{iv}.txt", "か\u{3099}いド{iv}.pdf"]);

        let (_, outcome) = undo(&journal, None).unwrap();
        assert_eq!(outcome.done.len(), 2);
        assert_eq!(listing(&root), before);
        // 2回目は対象なし
        assert!(matches!(
            undo(&journal, None),
            Err(SelectError::NothingToDo)
        ));
    }

    #[test]
    fn progress_reports_and_cancels() {
        let dir = crate::test_util::tempdir();
        let journal = Journal::new(dir.path().join("j.jsonl"));
        let mut items = Vec::new();
        for n in 0..3 {
            let from = dir.path().join(format!("f{n}.txt"));
            std::fs::write(&from, "").unwrap();
            items.push(PlanItem {
                to: dir.path().join(format!("g{n}.txt")),
                from,
                issues: Vec::new(),
                skip: None,
            });
        }
        let plan = Plan {
            description: "test".into(),
            items,
            unchanged: 0,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let seen = std::sync::Mutex::new(Vec::new());
        let report = |i: usize, n: usize, _: &PlanItem| {
            seen.lock().unwrap().push((i, n));
            if i == 1 {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        };
        let outcome = execute_with(
            &plan,
            &journal,
            None,
            Progress {
                report: Some(&report),
                cancel: Some(&cancel),
            },
        )
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![(0, 3), (1, 3)]);
        assert_eq!(outcome.done.len(), 2);
        assert_eq!(outcome.remaining, 1);
    }

    #[test]
    fn batch_limit_and_rerun() {
        let tmp = tempdir();
        let root = tmp.path();
        for f in ["a", "b", "c"] {
            fs::write(root.join(f), "").unwrap();
        }
        let journal = Journal::new(root.join("data/journal.jsonl"));
        let outcome = execute(&add(root, &["a", "b", "c"], "xx"), &journal, Some(2)).unwrap();
        assert_eq!((outcome.done.len(), outcome.remaining), (2, 1));
        // 同じ要求を計画し直すと、済んだ件は変更なしになる（ジャーナルのある data は除外）
        let plan = add(root, &["a{xx}", "b{xx}", "c"], "xx");
        assert_eq!((plan.ready_count(), plan.unchanged), (1, 2));
    }

    #[test]
    fn collision_at_execution_is_recorded_and_retried() {
        let tmp = tempdir();
        let root = tmp.path();
        fs::write(root.join("a"), "").unwrap();
        let journal = Journal::new(root.join("data/journal.jsonl"));
        let plan = add(root, &["a"], "xx");
        // 計画後に同名ファイルができた
        fs::write(root.join("a{xx}"), "other").unwrap();
        let outcome = execute(&plan, &journal, None).unwrap();
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(fs::read_to_string(root.join("a{xx}")).unwrap(), "other"); // 上書きしない

        fs::remove_file(root.join("a{xx}")).unwrap();
        let (_, outcome) = retry(&journal, None, None).unwrap();
        assert_eq!(outcome.done.len(), 1);
        assert!(matches!(
            retry(&journal, None, None),
            Err(SelectError::NothingToDo)
        ));
    }

    #[test]
    fn external_moves_can_be_undone() {
        let tmp = tempdir();
        let root = tmp.path();
        fs::create_dir(root.join("trash")).unwrap();
        fs::write(root.join("a"), "").unwrap();
        // 外部の仕組みでの移動を模す
        fs::rename(root.join("a"), root.join("trash/a 2")).unwrap();
        let journal = Journal::new(root.join("data/journal.jsonl"));
        let results = vec![
            (root.join("a"), Ok(root.join("trash/a 2"))),
            (root.join("b"), Err("ゴミ箱がありません".to_owned())),
        ];
        let outcome = record_external(&journal, "ゴミ箱へ移動（2 件）", results).unwrap();
        assert_eq!((outcome.done.len(), outcome.failed.len()), (1, 1));
        undo(&journal, None).unwrap();
        assert!(root.join("a").exists());
    }

    #[test]
    fn undo_skips_items_changed_since() {
        let tmp = tempdir();
        let root = tmp.path();
        fs::write(root.join("a"), "").unwrap();
        fs::write(root.join("b"), "").unwrap();
        let journal = Journal::new(root.join("data/journal.jsonl"));
        let op = execute(&add(root, &["a", "b"], "xx"), &journal, None)
            .unwrap()
            .op_id
            .unwrap();
        fs::remove_file(root.join("a{xx}")).unwrap();
        let (plan, outcome) = undo(&journal, Some(&op)).unwrap();
        assert_eq!(outcome.done.len(), 1);
        assert_eq!(
            plan.items
                .iter()
                .filter(|i| i.skip == Some(SkipReason::Missing))
                .count(),
            1
        );
        assert!(matches!(
            undo(&journal, Some(&op)),
            Err(SelectError::AlreadyUndone(_))
        ));
    }
}
