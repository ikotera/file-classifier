//! zip・rar の圧縮、解凍、相互変換（R-019）。
//!
//! - zip は macOS 標準の `ditto`（Finder の「圧縮」と同じ形式。日本語の名前も崩れない）を使う。
//! - rar の作成は `rar`、解凍は `unrar`（どちらも Homebrew 等で別途入れる。rar の作成は有償のライセンス）。
//! - 出力は元と同じフォルダに、タグを保った同じ名前で作る（`報告書{inv}.pdf` → `報告書{inv}.zip`）。
//! - 元のファイルは消さない。消す（ゴミ箱へ移す）かどうかは呼び出し側が決める。
//! - 途中で失敗したら作りかけを消す。解凍は隠しフォルダに展開してから移すので、中途半端な状態が残らない。
//! - 解凍先の名前が使われていれば、Finder と同じく「名前 2」のように番号を付ける。
//! - 進み具合（0〜1）を知らせ、途中で止められる（R-065。[`Ctl`]）。止めたときも作りかけは残さない。

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use fc_core::TaggedName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    Rar,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::Rar => ".rar",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Rar => "rar",
        }
    }

    /// 名前の拡張子からアーカイブの種類を判定する。
    pub fn of(path: &Path) -> Option<Self> {
        match path
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "zip" => Some(Self::Zip),
            "rar" => Some(Self::Rar),
            _ => None,
        }
    }
}

/// 時間の掛かる処理の進み具合を受け取り、途中で止めるための窓口（R-065）。
#[derive(Clone, Copy)]
pub struct Ctl<'a> {
    /// 立てると、実行中の外部コマンドを止めて作りかけを消し、`ErrorKind::Interrupted` を返す。
    pub cancel: &'a AtomicBool,
    /// 進み具合（0〜1）。
    pub report: &'a (dyn Fn(f32) + Sync),
}

static NEVER: AtomicBool = AtomicBool::new(false);

impl Ctl<'_> {
    /// 進み具合を受け取らず、止めもしない。
    pub fn none() -> Ctl<'static> {
        Ctl {
            cancel: &NEVER,
            report: &|_| {},
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// 止めたときのエラー。
pub fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "キャンセルしました")
}

/// `path` を `format` で圧縮し、作ったアーカイブのパスを返す。
pub fn compress(path: &Path, format: Format) -> io::Result<PathBuf> {
    compress_with(path, format, Ctl::none())
}

/// [`compress`] の進み具合を知らせ、止められる版。
pub fn compress_with(path: &Path, format: Format, ctl: Ctl) -> io::Result<PathBuf> {
    let parent = parent_of(path)?;
    let name = file_name(path)?;
    let is_dir = path.is_dir();
    let archive_name = TaggedName::parse(&name, is_dir).map_or_else(
        || format!("{name}{}", format.ext()),
        |t| t.with_ext(format.ext()),
    );
    let dest = parent.join(archive_name);
    ensure_free(&dest)?;
    let result = match format {
        // フォルダは --keepParent でフォルダごと入れる。ファイルに付けると親フォルダまで入るので付けない
        Format::Zip => {
            let mut cmd = Command::new("/usr/bin/ditto");
            cmd.args(["-V", "-c", "-k", "--sequesterRsrc"]);
            if is_dir {
                cmd.arg("--keepParent");
            }
            run_tracked(
                cmd.arg(path).arg(&dest),
                Meter::bytes(tree_size(path)),
                Some(&dest),
                ctl,
            )
        }
        // -ep1: 親フォルダまでのパスを含めない、-r: フォルダの中も入れる
        Format::Rar => tool("rar").and_then(|rar| {
            run_tracked(
                Command::new(rar)
                    .args(["a", "-ep1", "-r", "-idc", "--"])
                    .arg(&dest)
                    .arg(path),
                Meter::Percent(0),
                None,
                ctl,
            )
        }),
    };
    finish(result, &dest)
}

/// アーカイブを同じフォルダに解凍し、出来た項目のパスを返す。
/// 中身が1項目でその名前が空いていれば、その項目をそのまま置く。
/// そうでなければ、アーカイブと同じ名前（拡張子を除く）のフォルダにまとめる。
pub fn extract(archive: &Path) -> io::Result<PathBuf> {
    extract_with(archive, Ctl::none())
}

/// [`extract`] の進み具合を知らせ、止められる版。
pub fn extract_with(archive: &Path, ctl: Ctl) -> io::Result<PathBuf> {
    let format = Format::of(archive).ok_or_else(|| io::Error::other("zip・rar ではありません"))?;
    let parent = parent_of(archive)?;
    let tmp = extract_to_temp(archive, format, &parent, ctl)?;
    let result = place_extracted(&tmp, archive, &parent);
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result
}

/// zip ↔ rar を変換し、作ったアーカイブのパスを返す。中身の構成はそのまま。
pub fn convert(archive: &Path, to: Format) -> io::Result<PathBuf> {
    convert_with(archive, to, Ctl::none())
}

/// [`convert`] の進み具合を知らせ、止められる版。解凍と圧縮で半分ずつとして数える。
pub fn convert_with(archive: &Path, to: Format, ctl: Ctl) -> io::Result<PathBuf> {
    let from = Format::of(archive).ok_or_else(|| io::Error::other("zip・rar ではありません"))?;
    if from == to {
        return Err(io::Error::other(format!("既に {} です", to.label())));
    }
    let parent = parent_of(archive)?;
    let name = file_name(archive)?;
    let dest = parent.join(
        TaggedName::parse(&name, false)
            .map_or_else(|| format!("{name}{}", to.ext()), |t| t.with_ext(to.ext())),
    );
    ensure_free(&dest)?;
    let report = ctl.report;
    let first = |x: f32| report(0.5 * x);
    let tmp = extract_to_temp(
        archive,
        from,
        &parent,
        Ctl {
            cancel: ctl.cancel,
            report: &first,
        },
    )?;
    let second = |x: f32| report(0.5 + 0.5 * x);
    let ctl = Ctl {
        cancel: ctl.cancel,
        report: &second,
    };
    let result = (|| {
        let entries = top_entries(&tmp)?;
        match to {
            // フォルダを --keepParent なしで渡すと、中身だけが入る
            Format::Zip => run_tracked(
                Command::new("/usr/bin/ditto")
                    .args(["-V", "-c", "-k", "--sequesterRsrc"])
                    .arg(&tmp)
                    .arg(&dest),
                Meter::bytes(tree_size(&tmp)),
                Some(&dest),
                ctl,
            ),
            Format::Rar => run_tracked(
                Command::new(tool("rar")?)
                    .args(["a", "-ep1", "-r", "-idc", "--"])
                    .arg(&dest)
                    .args(&entries),
                Meter::Percent(0),
                None,
                ctl,
            ),
        }
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    finish(result, &dest)
}

/// 隠しの作業フォルダに展開する。作業フォルダは `.` で始まるので一覧や検索には出ない。
fn extract_to_temp(archive: &Path, format: Format, parent: &Path, ctl: Ctl) -> io::Result<PathBuf> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let tmp = parent.join(format!(
        ".fc-extract-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&tmp)?;
    let result = match format {
        Format::Zip => run_tracked(
            Command::new("/usr/bin/ditto")
                .args(["-V", "-x", "-k"])
                .arg(archive)
                .arg(&tmp),
            Meter::bytes(zip_uncompressed_size(archive).unwrap_or(0)),
            Some(&tmp),
            ctl,
        ),
        // -o-: 上書きしない、-p-: パスワードを尋ねない（暗号化されていれば失敗する）
        Format::Rar => {
            let mut dest = tmp.clone().into_os_string();
            dest.push("/");
            tool("unrar").and_then(|u| {
                run_tracked(
                    Command::new(u)
                        .args(["x", "-o-", "-p-", "-idc", "--"])
                        .arg(archive)
                        .arg(dest),
                    Meter::Percent(0),
                    None,
                    ctl,
                )
            })
        }
    };
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // macOS 以外で作った zip に含まれる付属情報のフォルダは要らない
    let _ = std::fs::remove_dir_all(tmp.join("__MACOSX"));
    Ok(tmp)
}

fn place_extracted(tmp: &Path, archive: &Path, parent: &Path) -> io::Result<PathBuf> {
    let entries = top_entries(tmp)?;
    if let [only] = entries.as_slice()
        && let Some(name) = only.file_name()
    {
        let dest = parent.join(name);
        if dest.symlink_metadata().is_err() {
            std::fs::rename(only, &dest)?;
            return Ok(dest);
        }
    }
    let name = file_name(archive)?;
    let dest = free_folder_name(parent, &name)
        .ok_or_else(|| io::Error::other("空いている名前が見つかりません"))?;
    std::fs::rename(tmp, &dest)?;
    Ok(dest)
}

/// アーカイブ名から拡張子を除いたフォルダ名。使われていれば Finder と同じく「名前 2」「名前 3」…とする
/// （番号はタグの前に入れる）。
fn free_folder_name(parent: &Path, archive_name: &str) -> Option<PathBuf> {
    let parsed = TaggedName::parse(archive_name, false);
    (1..100).find_map(|n| {
        let name = match (&parsed, n) {
            (Some(t), 1) => t.with_ext(""),
            (Some(t), n) => fc_core::filename::format_name(&format!("{} {n}", t.base), &t.tags, ""),
            (None, 1) => archive_name.to_owned(),
            (None, n) => format!("{archive_name} {n}"),
        };
        let p = parent.join(name);
        p.symlink_metadata().is_err().then_some(p)
    })
}

/// 作業フォルダの直下の項目（名前順）。
fn top_entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort();
    if v.is_empty() {
        return Err(io::Error::other("アーカイブが空です"));
    }
    Ok(v)
}

/// 外部コマンドの場所。Finder から起動したアプリは PATH が最小なので、Homebrew の場所も探す。
fn tool(name: &str) -> io::Result<PathBuf> {
    let from_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
    from_path
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            io::Error::other(format!(
                "{name} コマンドが見つかりません（Homebrew 等で入れてください）"
            ))
        })
}

/// 外部コマンドの出力から進み具合を読む方法。
enum Meter {
    /// `ditto -V` が1項目ごとに出す「N bytes for 名前」を足し、全体の大きさで割る。
    Bytes { total: u64, done: u64 },
    /// rar・unrar が出す全体の百分率（「 45%」）。
    Percent(u32),
}

impl Meter {
    fn bytes(total: u64) -> Self {
        Self::Bytes { total, done: 0 }
    }

    /// 出力の1区切り（改行・復帰・後退で区切る）を読む。進み具合の行なら `true`。
    fn feed(&mut self, token: &str) -> bool {
        let t = token.trim();
        match self {
            Self::Bytes { done, .. } => {
                if let Some((n, _)) = t.split_once(" bytes for ")
                    && let Ok(n) = n.trim().parse::<u64>()
                {
                    *done += n;
                    return true;
                }
                t.starts_with(">>> ") || t.starts_with("copying file")
            }
            Self::Percent(p) => match t.strip_suffix('%').map(|n| n.trim().parse::<u32>()) {
                Some(Ok(n)) => {
                    *p = (*p).max(n.min(100));
                    true
                }
                _ => false,
            },
        }
    }

    /// 出来上がった出力の大きさ（`written`）も手掛かりにした進み具合。ditto は1項目を終えるまで何も
    /// 出さないので、大きなファイルの途中は出力の大きさで見積もる（圧縮済みの中身なら、ほぼ正確）。
    fn estimate(&self, written: u64) -> f32 {
        match *self {
            Self::Bytes { total, .. } if total > 0 => self
                .fraction()
                .max((written as f64 / total as f64).min(0.99) as f32),
            _ => self.fraction(),
        }
    }

    fn fraction(&self) -> f32 {
        match *self {
            // 付属情報（._ の項目）の分だけ合計を超えることがあるので、終わるまでは 99% で止める
            Self::Bytes { total: 0, .. } => 0.0,
            Self::Bytes { total, done } => (done as f64 / total as f64).min(0.99) as f32,
            Self::Percent(p) => (p as f32 / 100.0).min(0.99),
        }
    }
}

/// 外部コマンドを動かし、出力から進み具合を知らせる。`watch` は出来ていく出力（アーカイブか展開先）で、
/// その大きさも進み具合の見積もりに使う。止める旗が立てば、コマンドを終わらせて
/// `Interrupted` を返す（作りかけは呼び出し側が消す）。
fn run_tracked(cmd: &mut Command, meter: Meter, watch: Option<&Path>, ctl: Ctl) -> io::Result<()> {
    if ctl.cancelled() {
        return Err(cancelled_error());
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let meter = Mutex::new(meter);
    let last_error = Mutex::new(String::new());
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let status = std::thread::scope(|s| {
        let read = |pipe: Option<Box<dyn Read + Send>>, is_err: bool| {
            let (meter, last_error) = (&meter, &last_error);
            move || {
                let Some(mut pipe) = pipe else { return };
                let mut buf = [0u8; 4096];
                let mut pending = Vec::new();
                let handle = |token: &[u8]| {
                    let text = String::from_utf8_lossy(token);
                    let progress = meter.lock().map(|mut m| m.feed(&text)).unwrap_or(false);
                    if is_err
                        && !progress
                        && !text.trim().is_empty()
                        && let Ok(mut e) = last_error.lock()
                    {
                        *e = text.trim().to_owned();
                    }
                };
                while let Ok(n) = pipe.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    for &b in &buf[..n] {
                        if matches!(b, b'\n' | b'\r' | 8) {
                            handle(&pending);
                            pending.clear();
                        } else {
                            pending.push(b);
                        }
                    }
                }
                handle(&pending);
            }
        };
        s.spawn(read(
            stdout.map(|p| Box::new(p) as Box<dyn Read + Send>),
            false,
        ));
        s.spawn(read(
            stderr.map(|p| Box::new(p) as Box<dyn Read + Send>),
            true,
        ));
        let mut written = 0;
        for tick in 0u32.. {
            if let Some(status) = child.try_wait()? {
                return Ok(Some(status));
            }
            if ctl.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
            // 出力の大きさは数えるのに手間が掛かることがあるので、0.25 秒ごとに見る
            if let Some(w) = watch
                && tick % 5 == 0
            {
                written = tree_size(w);
            }
            if let Ok(m) = meter.lock() {
                (ctl.report)(m.estimate(written));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        unreachable!()
    });
    let status: Option<std::process::ExitStatus> = match status {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    let Some(status) = status else {
        return Err(cancelled_error());
    };
    if status.success() {
        (ctl.report)(1.0);
        Ok(())
    } else {
        let msg = last_error.into_inner().unwrap_or_default();
        Err(io::Error::other(if msg.is_empty() {
            format!("失敗しました（{status}）")
        } else {
            msg
        }))
    }
}

/// フォルダの中身（またはファイル）の大きさの合計。シンボリックリンクはたどらない。
fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// zip の中身を展開したときの大きさ（`zipinfo -t` の「N bytes uncompressed」）。
fn zip_uncompressed_size(archive: &Path) -> Option<u64> {
    let out = Command::new("/usr/bin/zipinfo")
        .arg("-t")
        .arg(archive)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (head, _) = text.split_once(" bytes uncompressed")?;
    head.rsplit(", ").next()?.trim().parse().ok()
}

/// 失敗したら作りかけの出力を消す。
fn finish(result: io::Result<()>, dest: &Path) -> io::Result<PathBuf> {
    match result {
        Ok(()) if dest.exists() => Ok(dest.to_owned()),
        Ok(()) => Err(io::Error::other("出力が作られませんでした")),
        Err(e) => {
            let _ = std::fs::remove_file(dest);
            Err(e)
        }
    }
}

fn ensure_free(dest: &Path) -> io::Result<()> {
    if dest.symlink_metadata().is_ok() {
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} が既にあります",
                dest.file_name()
                    .map(OsStr::to_string_lossy)
                    .unwrap_or_default()
            ),
        ))
    } else {
        Ok(())
    }
}

fn parent_of(path: &Path) -> io::Result<PathBuf> {
    path.parent()
        .map(Path::to_owned)
        .ok_or_else(|| io::Error::other("親フォルダがありません"))
}

fn file_name(path: &Path) -> io::Result<String> {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| io::Error::other("名前がありません"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs;

    fn workdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fc-archive-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn zip_round_trip_folder_and_file() {
        let d = workdir("zip");
        fs::create_dir_all(d.join("資料{pj}/sub")).unwrap();
        fs::write(d.join("資料{pj}/sub/a.txt"), "a").unwrap();
        fs::write(d.join("報告書{iv}.pdf"), "pdf").unwrap();

        let z = compress(&d.join("資料{pj}"), Format::Zip).unwrap();
        assert_eq!(z, d.join("資料{pj}.zip"));
        let f = compress(&d.join("報告書{iv}.pdf"), Format::Zip).unwrap();
        assert_eq!(f, d.join("報告書{iv}.zip"));
        // 同名があれば作らない
        assert!(compress(&d.join("報告書{iv}.pdf"), Format::Zip).is_err());

        // 元を消してから解凍すると、元と同じ名前で戻る
        fs::remove_dir_all(d.join("資料{pj}")).unwrap();
        fs::remove_file(d.join("報告書{iv}.pdf")).unwrap();
        assert_eq!(extract(&z).unwrap(), d.join("資料{pj}"));
        assert_eq!(
            fs::read_to_string(d.join("資料{pj}/sub/a.txt")).unwrap(),
            "a"
        );
        assert_eq!(extract(&f).unwrap(), d.join("報告書{iv}.pdf"));
        // 中身と同じ名前が既にあれば、アーカイブ名のフォルダにまとめる。それも使われていれば番号を付ける
        assert_eq!(extract(&z).unwrap(), d.join("資料 2{pj}"));
        assert!(d.join("資料 2{pj}/資料{pj}/sub/a.txt").is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn single_item_name_taken_goes_into_folder() {
        let d = workdir("taken");
        fs::write(d.join("a.txt"), "1").unwrap();
        let z = compress(&d.join("a.txt"), Format::Zip).unwrap();
        // a.txt は残したまま解凍 → 「a」フォルダの中に置く
        assert_eq!(extract(&z).unwrap(), d.join("a"));
        assert_eq!(fs::read_to_string(d.join("a/a.txt")).unwrap(), "1");
        // 作業フォルダは残らない
        assert!(
            fs::read_dir(&d)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(".fc-extract"))
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn progress_and_cancel() {
        let d = workdir("ctl");
        fs::create_dir_all(d.join("束")).unwrap();
        fs::write(d.join("束/a.bin"), vec![7u8; 2_000_000]).unwrap();
        fs::write(d.join("束/b.txt"), "b").unwrap();
        // 進み具合は 0〜1 で増えていき、最後は 1
        let seen = Mutex::new(Vec::new());
        let report = |f: f32| seen.lock().unwrap().push(f);
        let flag = AtomicBool::new(false);
        let ctl = Ctl {
            cancel: &flag,
            report: &report,
        };
        let z = compress_with(&d.join("束"), Format::Zip, ctl).unwrap();
        let v = seen.lock().unwrap().clone();
        assert_eq!(v.last(), Some(&1.0));
        assert!(v.windows(2).all(|w| w[0] <= w[1]) && v.iter().all(|f| (0.0..=1.0).contains(f)));
        fs::remove_dir_all(d.join("束")).unwrap();
        // 止めると Interrupted になり、作りかけも作業フォルダも残らない
        flag.store(true, Ordering::Relaxed);
        let e = extract_with(&z, ctl).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        fs::write(d.join("c.txt"), "c").unwrap();
        let e = compress_with(&d.join("c.txt"), Format::Zip, ctl).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        fs::remove_file(d.join("c.txt")).unwrap();
        let names: Vec<String> = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["束.zip"]);
        // zip の展開後の大きさを読める
        assert!(zip_uncompressed_size(&z).unwrap() >= 2_000_001);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn meter_reads_tool_output() {
        let mut m = Meter::bytes(200);
        assert!(m.feed("100 bytes for ./a/b.txt"));
        assert!(m.feed(">>> Copying a"));
        assert!(!m.feed("ditto: error"));
        assert!((m.fraction() - 0.5).abs() < 1e-6);
        assert!((m.estimate(150) - 0.75).abs() < 1e-6);
        assert!((m.estimate(10) - 0.5).abs() < 1e-6);
        let mut p = Meter::Percent(0);
        assert!(p.feed(" 45%"));
        assert!(p.feed("  6%")); // 戻っても下げない
        assert!(!p.feed("Adding    a.bin"));
        assert!((p.fraction() - 0.45).abs() < 1e-6);
    }

    #[test]
    fn rar_convert_round_trip() {
        if tool("rar").is_err() || tool("unrar").is_err() {
            eprintln!("rar・unrar が無いので省略");
            return;
        }
        let d = workdir("rar");
        fs::create_dir_all(d.join("束{x}")).unwrap();
        fs::write(d.join("束{x}/中身.txt"), "z").unwrap();
        let z = compress(&d.join("束{x}"), Format::Zip).unwrap();
        let r = convert(&z, Format::Rar).unwrap();
        assert_eq!(r, d.join("束{x}.rar"));
        fs::remove_dir_all(d.join("束{x}")).unwrap();
        fs::remove_file(&z).unwrap();
        let back = convert(&r, Format::Zip).unwrap();
        assert_eq!(back, d.join("束{x}.zip"));
        assert_eq!(extract(&r).unwrap(), d.join("束{x}"));
        assert_eq!(fs::read_to_string(d.join("束{x}/中身.txt")).unwrap(), "z");
        assert!(extract(&d.join("nope.rar")).is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}
