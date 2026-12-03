//! Git で管理するフォルダの変更の自動の commit・push（R-136・Q15）。
//!
//! 操作（名前の変更・移動・タグ・ゴミ箱・取り消し・新規フォルダ・コピー等）が終わるたびに、触った項目の
//! 旧パス・新パスを、`git rev-parse --show-toplevel` でリポジトリごとに分け（[`group_by_repo`]）、
//! リポジトリごとに次を行う（[`commit_and_push`]）。
//!
//! 1. `git add -A -- <パス…>`（無視された項目・Git が知らない消えた項目は除く）
//! 2. 変わった物があれば `git commit -m "file-classifier: <操作>" -- <パス…>`（`--only` の動き。利用者が
//!    ほかに変更・ステージしている物は commit に含めず、ステージもそのまま残る）
//! 3. 上流のブランチがあれば `git push <remote> HEAD:<上流のブランチ>`
//!
//! pull・merge は行わない。push を拒まれた（他で更新された等）・認証に失敗したときはエラーを返す。
//! パスは `--literal-pathspecs` で渡し、名前の `*` `[` などをパターンとして扱わない。
//! リポジトリのフォルダそのもの（名前の変更等）は、リポジトリの中の変更ではないので扱わない。
//! `git` が見つからない・リポジトリでない所は何もしない。

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// git の1回の実行の上限（push は通信を含むので長め）。
const LOCAL_LIMIT: Duration = Duration::from_secs(60);
const PUSH_LIMIT: Duration = Duration::from_secs(120);

/// 1つのリポジトリで commit する項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBatch {
    /// リポジトリのルート（`--show-toplevel`）。
    pub root: PathBuf,
    /// ルートからの相対パス（重複なし、並べた物）。
    pub paths: Vec<PathBuf>,
}

/// 1つのリポジトリの結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOutcome {
    pub root: PathBuf,
    /// 作った commit（変わった物が無ければ `None`）。
    pub commit: Option<String>,
    /// push した上流（`origin/main` 等）。上流が無い・push しない設定なら `None`。
    pub pushed: Option<String>,
}

/// git の失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitError {
    pub root: PathBuf,
    /// 段階（"add"・"commit"・"push" 等）。
    pub step: &'static str,
    pub message: String,
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "git {} に失敗しました（{}）: {}",
            self.step,
            self.root.display(),
            self.message
        )
    }
}

/// 触った項目（旧パス・新パス）を、リポジトリごとに分ける。リポジトリの外・`.git` の中・リポジトリの
/// ルートそのものは除く。消えたパスは、残っている一番近い親フォルダで調べる。
pub fn group_by_repo(paths: &[PathBuf]) -> Vec<RepoBatch> {
    let mut tops: BTreeMap<PathBuf, Option<PathBuf>> = BTreeMap::new();
    let mut batches: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for path in paths {
        if path
            .components()
            .any(|c| c.as_os_str() == OsStr::new(".git"))
        {
            continue;
        }
        // 調べるフォルダ: 自身がフォルダなら親（自身がリポジトリのルートかを見分けるため）、それ以外も親
        let Some(start) = path.parent() else {
            continue;
        };
        let Some(dir) = start.ancestors().find(|d| d.is_dir()) else {
            continue;
        };
        let top = tops
            .entry(dir.to_owned())
            .or_insert_with(|| toplevel(dir))
            .clone();
        let Some(top) = top else {
            continue;
        };
        // 自身がリポジトリ（入れ子のリポジトリ・サブモジュール）なら、外のリポジトリの変更として扱わない
        if path.join(".git").exists() {
            continue;
        }
        let Some(rel) = relative_to(path, &top) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        batches.entry(top).or_default().push(rel);
    }
    batches
        .into_iter()
        .map(|(root, mut paths)| {
            paths.sort();
            paths.dedup();
            RepoBatch { root, paths }
        })
        .collect()
}

/// `path` の `top` からの相対パス。`top` は git が返す実パス（/private/var 等）のことがあるので、
/// 文字どおりに合わなければ、親フォルダを実パスにして比べる。
fn relative_to(path: &Path, top: &Path) -> Option<PathBuf> {
    if let Ok(rel) = path.strip_prefix(top) {
        return Some(rel.to_owned());
    }
    let name = path.file_name()?;
    let parent = path.parent()?.ancestors().find(|d| d.is_dir())?;
    let rest = path.parent()?.strip_prefix(parent).ok()?;
    let real = parent.canonicalize().ok()?;
    let top_real = top.canonicalize().unwrap_or_else(|_| top.to_owned());
    let rel = real.strip_prefix(&top_real).ok()?;
    Some(rel.join(rest).join(name))
}

/// `dir` を含むリポジトリのルート。リポジトリの外・git が無ければ `None`。
fn toplevel(dir: &Path) -> Option<PathBuf> {
    let out = git(dir, &["rev-parse", "--show-toplevel"], LOCAL_LIMIT).ok()?;
    let top = out.trim();
    (!top.is_empty()).then(|| PathBuf::from(top))
}

/// 1つのリポジトリで、触った項目だけを commit し、`push` なら上流へ push する。
pub fn commit_and_push(
    batch: &RepoBatch,
    message: &str,
    push: bool,
) -> Result<RepoOutcome, GitError> {
    let root = &batch.root;
    let err = |step: &'static str| {
        move |e: io::Error| GitError {
            root: root.clone(),
            step,
            message: e.to_string(),
        }
    };
    // 1. 加えるパス: 今あるもの（無視された物を除く）と、Git が知っている消えたもの
    let mut existing = Vec::new();
    let mut missing = Vec::new();
    for p in &batch.paths {
        if root.join(p).symlink_metadata().is_ok() {
            existing.push(p.clone());
        } else {
            missing.push(p.clone());
        }
    }
    let ignored = ignored_paths(root, &existing).map_err(err("check-ignore"))?;
    existing.retain(|p| !ignored.contains(p));
    let tracked_missing: Vec<PathBuf> = if missing.is_empty() {
        Vec::new()
    } else {
        let mut args: Vec<&OsStr> = vec![OsStr::new("ls-files"), OsStr::new("-z"), "--".as_ref()];
        args.extend(missing.iter().map(|p| p.as_os_str()));
        let out = git_os(root, &args, LOCAL_LIMIT).map_err(err("ls-files"))?;
        // 消えたフォルダは中のファイルが出るので、元のパスで残す
        missing
            .into_iter()
            .filter(|m| {
                out.split('\0')
                    .any(|f| !f.is_empty() && Path::new(f).starts_with(m))
            })
            .collect()
    };
    let mut paths = existing;
    paths.extend(tracked_missing);
    paths.sort();
    if paths.is_empty() {
        return Ok(RepoOutcome {
            root: root.clone(),
            commit: None,
            pushed: None,
        });
    }
    let with_paths = |head: &[&str]| -> Vec<std::ffi::OsString> {
        head.iter()
            .map(|s| s.into())
            .chain(std::iter::once("--".into()))
            .chain(paths.iter().map(|p| p.as_os_str().to_owned()))
            .collect()
    };
    let add = with_paths(&["add", "-A"]);
    git_os(root, &as_refs(&add), LOCAL_LIMIT).map_err(err("add"))?;
    // 2. 触った項目のうち、ステージで変わったファイル（空のフォルダ等は Git に現れない）。
    //    無ければ commit しない
    let diff = with_paths(&["diff", "--cached", "--no-renames", "--name-only", "-z"]);
    let changed: Vec<String> = git_os(root, &as_refs(&diff), LOCAL_LIMIT)
        .map_err(err("diff"))?
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if changed.is_empty() {
        return Ok(RepoOutcome {
            root: root.clone(),
            commit: None,
            pushed: None,
        });
    }
    let msg = format!("file-classifier: {message}");
    let mut commit: Vec<std::ffi::OsString> = ["commit", "--quiet", "-m", &msg, "--"]
        .iter()
        .map(|s| s.into())
        .collect();
    commit.extend(changed.iter().map(|s| s.into()));
    git_os(root, &as_refs(&commit), LOCAL_LIMIT).map_err(err("commit"))?;
    let hash = git(root, &["rev-parse", "--short", "HEAD"], LOCAL_LIMIT)
        .map(|h| h.trim().to_owned())
        .ok();
    // 3. 上流があれば push する
    let pushed = if push {
        match upstream(root) {
            Some((remote, branch, label)) => {
                git(
                    root,
                    &["push", "--quiet", &remote, &format!("HEAD:{branch}")],
                    PUSH_LIMIT,
                )
                .map_err(err("push"))?;
                Some(label)
            }
            None => None,
        }
    } else {
        None
    };
    Ok(RepoOutcome {
        root: root.clone(),
        commit: hash,
        pushed,
    })
}

/// 触った項目をリポジトリごとに commit・push する（[`group_by_repo`] → [`commit_and_push`]）。
pub fn sync(touched: &[PathBuf], message: &str, push: bool) -> Vec<Result<RepoOutcome, GitError>> {
    group_by_repo(touched)
        .iter()
        .map(|b| commit_and_push(b, message, push))
        .collect()
}

/// 今のブランチの上流（remote, そのブランチの ref, 表示用の `remote/branch`）。無ければ `None`。
fn upstream(root: &Path) -> Option<(String, String, String)> {
    let branch = git(
        root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        LOCAL_LIMIT,
    )
    .ok()?;
    let branch = branch.trim();
    let remote = git(
        root,
        &["config", &format!("branch.{branch}.remote")],
        LOCAL_LIMIT,
    )
    .ok()?;
    let merge = git(
        root,
        &["config", &format!("branch.{branch}.merge")],
        LOCAL_LIMIT,
    )
    .ok()?;
    let (remote, merge) = (remote.trim().to_owned(), merge.trim().to_owned());
    // 上流が同じリポジトリの別のブランチ（remote = "."）なら push しない
    if remote.is_empty() || remote == "." || merge.is_empty() {
        return None;
    }
    let short = merge
        .strip_prefix("refs/heads/")
        .unwrap_or(&merge)
        .to_owned();
    let label = format!("{remote}/{short}");
    Some((remote, merge, label))
}

/// `paths` のうち、.gitignore で無視される物。
fn ignored_paths(root: &Path, paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let args: Vec<&OsStr> = vec!["check-ignore".as_ref(), "--stdin".as_ref(), "-z".as_ref()];
    let mut input = Vec::new();
    for p in paths {
        input.extend_from_slice(p.as_os_str().as_encoded_bytes());
        input.push(0);
    }
    // 終了コード 1 は「どれも無視されていない」
    // check-ignore はパスをパターンとして扱わない（--literal-pathspecs を付けると拒まれる）
    let (code, out, err) = run_git_with_input(root, &args, Some(input), false, LOCAL_LIMIT)?;
    if code > 1 {
        return Err(io::Error::other(err));
    }
    Ok(out
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect())
}

fn as_refs(args: &[std::ffi::OsString]) -> Vec<&OsStr> {
    args.iter().map(|a| a.as_os_str()).collect()
}

fn git(dir: &Path, args: &[&str], limit: Duration) -> io::Result<String> {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    git_os(dir, &args, limit)
}

/// git を動かし、成功したら標準出力を返す。失敗したら標準エラー出力をエラーにする。
fn git_os(dir: &Path, args: &[&OsStr], limit: Duration) -> io::Result<String> {
    let (code, out, err) = run_git(dir, args, limit)?;
    if code == 0 {
        Ok(out)
    } else {
        Err(io::Error::other(if err.is_empty() {
            format!("終了コード {code}")
        } else {
            err
        }))
    }
}

/// git を動かし、(終了コード, 標準出力, 標準エラー出力) を返す。`limit` を過ぎたら止める。
/// 認証を端末で尋ねて止まらないよう、`GIT_TERMINAL_PROMPT=0` にする。
fn run_git(dir: &Path, args: &[&OsStr], limit: Duration) -> io::Result<(i32, String, String)> {
    run_git_with_input(dir, args, None, true, limit)
}

/// [`run_git`] に、標準入力へ渡すデータを足した物。
fn run_git_with_input(
    dir: &Path,
    args: &[&OsStr],
    input: Option<Vec<u8>>,
    literal: bool,
    limit: Duration,
) -> io::Result<(i32, String, String)> {
    let mut cmd = Command::new("git");
    if literal {
        cmd.arg("--literal-pathspecs");
    }
    let mut child = cmd
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(&data);
        });
    }
    // 出力が多くても詰まらないよう、別のスレッドで読む
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} 秒で終わりませんでした", limit.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = out_thread.join().unwrap_or_default();
    let err = err_thread.join().unwrap_or_default();
    Ok((status.code().unwrap_or(-1), out, err.trim().to_owned()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// 作業用のリポジトリ（`work`）と、その remote にしたローカルの bare リポジトリ（`remote.git`）。
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempdir();
        let remote = tmp.path().join("remote.git");
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        sh(
            tmp.path(),
            &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
        );
        sh(&work, &["init", "--quiet", "-b", "main"]);
        sh(&work, &["config", "user.name", "fc test"]);
        sh(&work, &["config", "user.email", "fc@example.invalid"]);
        sh(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("a.txt"), "a").unwrap();
        fs::write(work.join("other.txt"), "o").unwrap();
        fs::write(work.join("staged.txt"), "s").unwrap();
        fs::write(work.join(".gitignore"), "ignored*\n").unwrap();
        fs::create_dir_all(work.join("dir")).unwrap();
        fs::write(work.join("dir/x.txt"), "x").unwrap();
        sh(&work, &["add", "-A"]);
        sh(&work, &["commit", "--quiet", "-m", "init"]);
        sh(
            &work,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        sh(&work, &["push", "--quiet", "-u", "origin", "main"]);
        (tmp, work, remote)
    }

    fn files_in_head(work: &Path) -> Vec<String> {
        let out = sh(work, &["show", "--name-status", "--format=", "HEAD"]);
        let mut v: Vec<String> = out.lines().map(str::to_owned).collect();
        v.sort();
        v
    }

    #[test]
    fn commits_only_touched_paths_and_pushes() {
        let (_tmp, work, remote) = setup();
        // 利用者のほかの変更とステージ済みの変更
        fs::write(work.join("other.txt"), "changed by user").unwrap();
        fs::write(work.join("staged.txt"), "staged by user").unwrap();
        sh(&work, &["add", "staged.txt"]);
        // アプリの操作: a.txt の名前を変え、dir を移す
        fs::rename(work.join("a.txt"), work.join("a{wk}.txt")).unwrap();
        fs::create_dir_all(work.join("moved")).unwrap();
        fs::rename(work.join("dir"), work.join("moved/dir")).unwrap();
        let touched = vec![
            work.join("a.txt"),
            work.join("a{wk}.txt"),
            work.join("dir"),
            work.join("moved/dir"),
        ];
        let results = sync(&touched, "タグ付与 [wk]", true);
        assert_eq!(results.len(), 1);
        let outcome = results[0].clone().unwrap();
        assert!(outcome.commit.is_some());
        assert_eq!(outcome.pushed.as_deref(), Some("origin/main"));
        assert_eq!(
            files_in_head(&work),
            vec!["R100\ta.txt\ta{wk}.txt", "R100\tdir/x.txt\tmoved/dir/x.txt"]
        );
        assert_eq!(
            sh(&work, &["log", "-1", "--format=%s"]),
            "file-classifier: タグ付与 [wk]"
        );
        // 利用者の変更は commit されず、ステージもそのまま
        let status = sh(&work, &["status", "--porcelain"]);
        assert!(status.contains("M  staged.txt"), "{status}");
        assert!(status.contains("M other.txt"), "{status}");
        // remote にも届いている
        assert_eq!(
            sh(&remote, &["rev-parse", "main"]),
            sh(&work, &["rev-parse", "HEAD"])
        );
    }

    #[test]
    fn trash_new_folder_and_ignored() {
        let (tmp, work, remote) = setup();
        // ゴミ箱へ（リポジトリの外へ移す）
        let trash = tmp.path().join("Trash");
        fs::create_dir_all(&trash).unwrap();
        fs::rename(work.join("a.txt"), trash.join("a.txt")).unwrap();
        // 新規フォルダ（空なので Git には何も変わらない）と、無視されるファイル
        fs::create_dir_all(work.join("名称未設定フォルダ")).unwrap();
        fs::write(work.join("ignored.log"), "i").unwrap();
        let results = sync(
            &[
                work.join("a.txt"),
                trash.join("a.txt"),
                work.join("名称未設定フォルダ"),
                work.join("ignored.log"),
            ],
            "ゴミ箱へ移動",
            true,
        );
        // ゴミ箱（リポジトリの外）は対象外なので、1つのリポジトリだけ
        assert_eq!(results.len(), 1);
        assert!(results[0].as_ref().unwrap().commit.is_some());
        assert_eq!(files_in_head(&work), vec!["D\ta.txt"]);
        assert_eq!(
            sh(&remote, &["rev-parse", "main"]),
            sh(&work, &["rev-parse", "HEAD"])
        );
        // 何も変わらない操作では commit しない
        let head = sh(&work, &["rev-parse", "HEAD"]);
        let results = sync(&[work.join("名称未設定フォルダ")], "新規フォルダ", true);
        assert_eq!(results[0].as_ref().unwrap().commit, None);
        assert_eq!(sh(&work, &["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn no_upstream_commits_without_push_and_outside_is_skipped() {
        let tmp = tempdir();
        let work = tmp.path().join("solo");
        fs::create_dir_all(&work).unwrap();
        sh(&work, &["init", "--quiet", "-b", "main"]);
        sh(&work, &["config", "user.name", "fc test"]);
        sh(&work, &["config", "user.email", "fc@example.invalid"]);
        sh(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("*star [1].txt"), "x").unwrap();
        let outside = tmp.path().join("outside.txt");
        fs::write(&outside, "o").unwrap();
        let results = sync(&[work.join("*star [1].txt"), outside], "コピー", true);
        assert_eq!(results.len(), 1);
        let outcome = results[0].clone().unwrap();
        assert!(outcome.commit.is_some());
        assert_eq!(outcome.pushed, None);
        assert_eq!(files_in_head(&work), vec!["A\t*star [1].txt"]);
    }

    #[test]
    fn repo_root_and_git_dir_are_not_items() {
        let (tmp, work, _remote) = setup();
        let groups = group_by_repo(&[
            work.clone(),
            work.join(".git/config"),
            tmp.path().join("elsewhere.txt"),
        ]);
        assert!(groups.is_empty());
    }

    #[test]
    fn push_rejection_is_an_error() {
        let (tmp, work, remote) = setup();
        // 他の場所で remote が先に進む
        let other = tmp.path().join("other");
        sh(
            tmp.path(),
            &["clone", "--quiet", remote.to_str().unwrap(), "other"],
        );
        sh(&other, &["config", "user.name", "x"]);
        sh(&other, &["config", "user.email", "x@example.invalid"]);
        sh(&other, &["config", "commit.gpgsign", "false"]);
        fs::write(other.join("new.txt"), "n").unwrap();
        sh(&other, &["add", "-A"]);
        sh(&other, &["commit", "--quiet", "-m", "elsewhere"]);
        sh(&other, &["push", "--quiet"]);
        fs::rename(work.join("a.txt"), work.join("b.txt")).unwrap();
        let results = sync(
            &[work.join("a.txt"), work.join("b.txt")],
            "名前の変更",
            true,
        );
        let e = results[0].clone().unwrap_err();
        assert_eq!(e.step, "push");
        // commit はローカルに残る（pull・merge はしない）
        assert_eq!(
            sh(&work, &["log", "-1", "--format=%s"]),
            "file-classifier: 名前の変更"
        );
    }
}
