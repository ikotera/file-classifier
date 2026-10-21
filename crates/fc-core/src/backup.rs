//! バックアップ（R-114）。元のフォルダを、名前に `bu` タグの付いたフォルダ（例: `/Volumes/8TB/Documents{bu}`）へ
//! 一方向に写す。
//!
//! - 同期ではない。バックアップ先だけを変え、元のフォルダには触れない。
//! - 先に無いファイルは写し、大きさか変更日時（2 秒の誤差まで同じとみなす。exFAT の精度）が違えば上書きする。
//!   写した後は、変更日時を元に揃える。書き込みは一時ファイルに写してから置き換える（途中で止まっても壊さない）。
//! - 元で消えた（先にだけある）項目は、先でゴミ箱へ移す（ゴミ箱の扱いは呼び出し側が渡す）。
//! - 名前は NFC にそろえて照らし合わせる（SMB や古い HFS+ で正規化が違っても、別物とみなして写し直さない）。
//! - シンボリックリンクはたどらず、写さない。`.DS_Store` などの macOS の管理用の項目は扱わない。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use unicode_normalization::UnicodeNormalization;

use crate::TaggedName;

/// 写さず、消しもしない名前（macOS の管理用）。
const IGNORED: &[&str] = &[
    ".DS_Store",
    ".Trashes",
    ".fseventsd",
    ".Spotlight-V100",
    ".TemporaryItems",
    ".DocumentRevisions-V100",
];
/// 書き込み途中の一時ファイルの名前の接頭辞。
const TMP_PREFIX: &str = ".fcbackup-";
/// 同じとみなす変更日時の差。
const MTIME_SLACK: Duration = Duration::from_secs(2);

/// バックアップの結果。
#[derive(Debug, Default, Clone)]
pub struct Report {
    /// 調べたファイルの数。
    pub scanned: usize,
    /// 新しく写したファイル。
    pub copied: usize,
    /// 上書きしたファイル。
    pub updated: usize,
    /// 先でゴミ箱へ移した項目（元で消えた物）。
    pub trashed: usize,
    /// 作ったフォルダ。
    pub created_dirs: usize,
    /// 写さなかったシンボリックリンク。
    pub skipped: usize,
    /// 失敗（パスと理由）。
    pub errors: Vec<(PathBuf, String)>,
    /// 途中で止めたか。
    pub cancelled: bool,
}

impl Report {
    /// 一行の説明（「写した 3・上書き 1・ゴミ箱へ 2・失敗 0」など）。
    pub fn summary(&self) -> String {
        let mut s = format!(
            "新規 {}・上書き {}・ゴミ箱へ {}・調べた {}",
            self.copied, self.updated, self.trashed, self.scanned
        );
        if !self.errors.is_empty() {
            s += &format!("・失敗 {}", self.errors.len());
        }
        if self.cancelled {
            s += "（中止）";
        }
        s
    }
}

/// ファイルを1つ調べるたびの知らせ先（今の結果と、そのファイル）。
pub type ProgressFn<'a> = &'a (dyn Fn(&Report, &Path) + Sync);

/// 実行の設定。
pub struct Options<'a> {
    /// 先の項目をゴミ箱へ移す。移した先のパスか、失敗の理由を返す。
    pub trash: &'a (dyn Fn(&Path) -> Result<PathBuf, String> + Sync),
    /// ファイルを1つ調べるたびに呼ぶ（今の結果と、そのファイル）。
    pub progress: Option<ProgressFn<'a>>,
    pub cancel: Option<&'a AtomicBool>,
    /// 先にあっても消さない項目（先がボリュームのルートのときのゴミ箱フォルダなど）。
    pub keep: &'a [PathBuf],
}

/// `path` が名前に `bu` タグの付いたフォルダか。
pub fn is_backup_folder(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| TaggedName::parse(n, true))
        .is_some_and(|t| t.tags.iter().any(|t| t.is_backup()))
}

/// バックアップの元と先を確かめる。先が無ければ、親があれば作ってよい（`run` が作る）。
pub fn validate(source: &Path, dest: &Path) -> Result<(), String> {
    if !source.is_absolute() || !dest.is_absolute() {
        return Err("元と先は / で始まるパスで入れてください".into());
    }
    if !source.is_dir() {
        return Err(format!("元のフォルダがありません: {}", source.display()));
    }
    if !is_backup_folder(dest) {
        return Err(format!(
            "先のフォルダの名前に {{bu}} タグがありません: {}",
            dest.display()
        ));
    }
    if dest.starts_with(source) || source.starts_with(dest) {
        return Err("元と先が重なっています（片方がもう片方の中にあります）".into());
    }
    if !dest.is_dir() && !dest.parent().is_some_and(Path::is_dir) {
        return Err(format!(
            "先のフォルダの親がありません（ディスクがつながっていない？）: {}",
            dest.display()
        ));
    }
    Ok(())
}

/// `source` の中身を `dest` へ写す。
pub fn run(source: &Path, dest: &Path, opts: &Options<'_>) -> Report {
    let mut report = Report::default();
    if let Err(e) = validate(source, dest) {
        report.errors.push((dest.to_owned(), e));
        return report;
    }
    if !dest.is_dir() {
        match std::fs::create_dir(dest) {
            Ok(()) => report.created_dirs += 1,
            Err(e) => {
                report.errors.push((dest.to_owned(), e.to_string()));
                return report;
            }
        }
    }
    sync_dir(source, dest, opts, &mut report);
    report
}

fn cancelled(opts: &Options<'_>) -> bool {
    opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn key(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().nfc().collect()
}

fn ignored(name: &str) -> bool {
    IGNORED.contains(&name) || name.starts_with(TMP_PREFIX)
}

/// 1つのフォルダを写す（下の階層も）。
fn sync_dir(src: &Path, dst: &Path, opts: &Options<'_>, report: &mut Report) {
    let src_entries = match std::fs::read_dir(src) {
        Ok(it) => it.flatten().collect::<Vec<_>>(),
        Err(e) => {
            report.errors.push((src.to_owned(), e.to_string()));
            return;
        }
    };
    // 先にある物（NFC の名前 → パス・フォルダか）
    let mut existing: HashMap<String, (PathBuf, bool)> = match std::fs::read_dir(dst) {
        Ok(it) => it
            .flatten()
            .filter(|e| !ignored(&e.file_name().to_string_lossy()))
            .map(|e| {
                let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                (key(&e.file_name()), (e.path(), is_dir))
            })
            .collect(),
        Err(e) => {
            report.errors.push((dst.to_owned(), e.to_string()));
            return;
        }
    };
    for entry in src_entries {
        if cancelled(opts) {
            report.cancelled = true;
            return;
        }
        let name = entry.file_name();
        if ignored(&name.to_string_lossy()) {
            continue;
        }
        let from = entry.path();
        let found = existing.remove(&key(&name));
        let Ok(kind) = entry.file_type() else {
            report.errors.push((from, "種類を読めません".to_owned()));
            continue;
        };
        if kind.is_symlink() {
            report.skipped += 1;
            continue;
        }
        if kind.is_dir() {
            let to = match found {
                Some((path, true)) => path,
                other => {
                    // 同じ名前のファイルがあれば、ゴミ箱へ移してからフォルダを作る
                    if let Some((path, false)) = other
                        && !trash(&path, opts, report)
                    {
                        continue;
                    }
                    let to = dst.join(&name);
                    if let Err(e) = std::fs::create_dir(&to) {
                        report.errors.push((to, e.to_string()));
                        continue;
                    }
                    report.created_dirs += 1;
                    to
                }
            };
            sync_dir(&from, &to, opts, report);
        } else {
            report.scanned += 1;
            if let Some(progress) = opts.progress {
                progress(report, &from);
            }
            let target = match found {
                Some((path, true)) => {
                    if !trash(&path, opts, report) {
                        continue;
                    }
                    None
                }
                Some((path, false)) => Some(path),
                None => None,
            };
            match target {
                Some(path) if same(&from, &path) => {}
                Some(path) => match copy_file(&from, &path) {
                    Ok(()) => report.updated += 1,
                    Err(e) => report.errors.push((from, e)),
                },
                None => match copy_file(&from, &dst.join(&name)) {
                    Ok(()) => report.copied += 1,
                    Err(e) => report.errors.push((from, e)),
                },
            }
        }
    }
    if cancelled(opts) {
        report.cancelled = true;
        return;
    }
    // 元で消えた物は、先でゴミ箱へ
    let mut gone: Vec<PathBuf> = existing.into_values().map(|(p, _)| p).collect();
    gone.sort();
    for path in gone {
        if !opts.keep.contains(&path) {
            trash(&path, opts, report);
        }
    }
}

fn trash(path: &Path, opts: &Options<'_>, report: &mut Report) -> bool {
    match (opts.trash)(path) {
        Ok(_) => {
            report.trashed += 1;
            true
        }
        Err(e) => {
            report
                .errors
                .push((path.to_owned(), format!("ゴミ箱へ移せません: {e}")));
            false
        }
    }
}

/// 大きさと変更日時（誤差まで）が同じか。
fn same(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (a.metadata(), b.metadata()) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    match (ma.modified(), mb.modified()) {
        (Ok(ta), Ok(tb)) => diff(ta, tb) <= MTIME_SLACK,
        _ => false,
    }
}

fn diff(a: SystemTime, b: SystemTime) -> Duration {
    a.duration_since(b)
        .or_else(|_| b.duration_since(a))
        .unwrap_or_default()
}

/// 一時ファイルに写して変更日時を揃えてから、`to` を置き換える。
fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    let dir = to.parent().ok_or("親フォルダがありません")?;
    let name = to
        .file_name()
        .ok_or("名前がありません")?
        .to_string_lossy()
        .into_owned();
    let tmp = dir.join(format!("{TMP_PREFIX}{name}"));
    let result = (|| {
        std::fs::copy(from, &tmp)?;
        if let Ok(modified) = from.metadata().and_then(|m| m.modified()) {
            std::fs::File::options()
                .write(true)
                .open(&tmp)?
                .set_modified(modified)?;
        }
        std::fs::rename(&tmp, to)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        _dir: tempfile::TempDir,
        src: PathBuf,
        dst: PathBuf,
        trash: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = crate::test_util::tempdir();
        let src = dir.path().join("Documents");
        let dst = dir.path().join("8TB/Documents{bu}");
        let trash = dir.path().join("trash");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::create_dir_all(&trash).unwrap();
        fs::write(src.join("a.txt"), "aaa").unwrap();
        fs::write(src.join("sub/b.txt"), "bbb").unwrap();
        Fixture {
            _dir: dir,
            src,
            dst,
            trash,
        }
    }

    fn run_with(f: &Fixture) -> Report {
        let trash_dir = f.trash.clone();
        let mover = move |p: &Path| -> Result<PathBuf, String> {
            let to = trash_dir.join(p.file_name().unwrap());
            fs::rename(p, &to).map_err(|e| e.to_string())?;
            Ok(to)
        };
        run(
            &f.src,
            &f.dst,
            &Options {
                trash: &mover,
                progress: None,
                cancel: None,
                keep: &[],
            },
        )
    }

    #[test]
    fn copies_then_skips_unchanged() {
        let f = fixture();
        let r = run_with(&f);
        assert_eq!(
            (r.copied, r.created_dirs, r.errors.len()),
            (2, 2, 0),
            "{r:?}"
        );
        assert_eq!(fs::read_to_string(f.dst.join("sub/b.txt")).unwrap(), "bbb");
        // 変更日時を揃えるので、2回目は何も写さない
        let r = run_with(&f);
        assert_eq!((r.copied, r.updated, r.scanned), (0, 0, 2), "{r:?}");
    }

    #[test]
    fn updates_changed_and_trashes_removed() {
        let f = fixture();
        run_with(&f);
        fs::write(f.src.join("a.txt"), "changed!").unwrap();
        fs::remove_dir_all(f.src.join("sub")).unwrap();
        let r = run_with(&f);
        assert_eq!((r.updated, r.trashed), (1, 1), "{r:?}");
        assert_eq!(fs::read_to_string(f.dst.join("a.txt")).unwrap(), "changed!");
        assert!(!f.dst.join("sub").exists());
        assert!(f.trash.join("sub/b.txt").exists());
        // 元には触れない
        assert!(f.src.join("a.txt").exists());
    }

    #[test]
    fn matches_names_across_normalization() {
        let f = fixture();
        let nfd = "\u{30AB}\u{3099}.txt"; // ガ（分解形）
        let nfc = "\u{30AC}.txt";
        fs::write(f.src.join(nfc), "x").unwrap();
        run_with(&f);
        // 先の名前が分解形になっていても、同じ物とみなす
        fs::rename(f.dst.join(nfc), f.dst.join(nfd)).unwrap();
        let r = run_with(&f);
        assert_eq!((r.copied, r.trashed), (0, 0), "{r:?}");
    }

    #[test]
    fn rejects_bad_destinations() {
        let f = fixture();
        let plain = f.dst.parent().unwrap().join("Documents");
        assert!(validate(&f.src, &plain).unwrap_err().contains("bu"));
        let inside = f.src.join("x{bu}");
        assert!(validate(&f.src, &inside).is_err());
        assert!(validate(Path::new("rel"), &f.dst).is_err());
        assert!(validate(&f.src, &f.dst).is_ok());
    }

    #[test]
    fn cancel_stops_early() {
        let f = fixture();
        let cancel = AtomicBool::new(true);
        let mover = |_: &Path| -> Result<PathBuf, String> { Err("no".into()) };
        let r = run(
            &f.src,
            &f.dst,
            &Options {
                trash: &mover,
                progress: None,
                cancel: Some(&cancel),
                keep: &[],
            },
        );
        assert!(r.cancelled);
        assert_eq!(r.copied, 0);
    }
}
