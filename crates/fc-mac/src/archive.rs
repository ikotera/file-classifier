//! zip・rar の圧縮、解凍、相互変換（R-019）。
//!
//! - zip は macOS 標準の `ditto`（Finder の「圧縮」と同じ形式。日本語の名前も崩れない）を使う。
//! - rar の作成は `rar`、解凍は `unrar`（どちらも Homebrew 等で別途入れる。rar の作成は有償のライセンス）。
//! - 出力は元と同じフォルダに、タグを保った同じ名前で作る（`報告書{inv}.pdf` → `報告書{inv}.zip`）。
//! - 元のファイルは消さない。消す（ゴミ箱へ移す）かどうかは呼び出し側が決める。
//! - 途中で失敗したら作りかけを消す。解凍は隠しフォルダに展開してから移すので、中途半端な状態が残らない。
//! - 解凍先の名前が使われていれば、Finder と同じく「名前 2」のように番号を付ける。

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// `path` を `format` で圧縮し、作ったアーカイブのパスを返す。
pub fn compress(path: &Path, format: Format) -> io::Result<PathBuf> {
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
            cmd.args(["-c", "-k", "--sequesterRsrc"]);
            if is_dir {
                cmd.arg("--keepParent");
            }
            run(cmd.arg(path).arg(&dest))
        }
        // -ep1: 親フォルダまでのパスを含めない、-r: フォルダの中も入れる
        Format::Rar => run(Command::new(tool("rar")?)
            .args(["a", "-ep1", "-r", "-idq", "--"])
            .arg(&dest)
            .arg(path)),
    };
    finish(result, &dest)
}

/// アーカイブを同じフォルダに解凍し、出来た項目のパスを返す。
/// 中身が1項目でその名前が空いていれば、その項目をそのまま置く。
/// そうでなければ、アーカイブと同じ名前（拡張子を除く）のフォルダにまとめる。
pub fn extract(archive: &Path) -> io::Result<PathBuf> {
    let format = Format::of(archive).ok_or_else(|| io::Error::other("zip・rar ではありません"))?;
    let parent = parent_of(archive)?;
    let tmp = extract_to_temp(archive, format, &parent)?;
    let result = place_extracted(&tmp, archive, &parent);
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result
}

/// zip ↔ rar を変換し、作ったアーカイブのパスを返す。中身の構成はそのまま。
pub fn convert(archive: &Path, to: Format) -> io::Result<PathBuf> {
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
    let tmp = extract_to_temp(archive, from, &parent)?;
    let result = (|| {
        let entries = top_entries(&tmp)?;
        match to {
            // フォルダを --keepParent なしで渡すと、中身だけが入る
            Format::Zip => run(Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--sequesterRsrc"])
                .arg(&tmp)
                .arg(&dest)),
            Format::Rar => run(Command::new(tool("rar")?)
                .args(["a", "-ep1", "-r", "-idq", "--"])
                .arg(&dest)
                .args(&entries)),
        }
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    finish(result, &dest)
}

/// 隠しの作業フォルダに展開する。作業フォルダは `.` で始まるので一覧や検索には出ない。
fn extract_to_temp(archive: &Path, format: Format, parent: &Path) -> io::Result<PathBuf> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let tmp = parent.join(format!(
        ".fc-extract-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&tmp)?;
    let result = match format {
        Format::Zip => run(Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive)
            .arg(&tmp)),
        // -o-: 上書きしない、-p-: パスワードを尋ねない（暗号化されていれば失敗する）
        Format::Rar => {
            let mut dest = tmp.clone().into_os_string();
            dest.push("/");
            tool("unrar").and_then(|u| {
                run(Command::new(u)
                    .args(["x", "-o-", "-p-", "-idq", "--"])
                    .arg(archive)
                    .arg(dest))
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

fn run(cmd: &mut Command) -> io::Result<()> {
    let out = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr)
            .trim()
            .lines()
            .last()
            .unwrap_or("")
            .to_owned();
        Err(io::Error::other(if msg.is_empty() {
            format!("失敗しました（{}）", out.status)
        } else {
            msg
        }))
    }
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
        fs::write(d.join("報告書{inv}.pdf"), "pdf").unwrap();

        let z = compress(&d.join("資料{pj}"), Format::Zip).unwrap();
        assert_eq!(z, d.join("資料{pj}.zip"));
        let f = compress(&d.join("報告書{inv}.pdf"), Format::Zip).unwrap();
        assert_eq!(f, d.join("報告書{inv}.zip"));
        // 同名があれば作らない
        assert!(compress(&d.join("報告書{inv}.pdf"), Format::Zip).is_err());

        // 元を消してから解凍すると、元と同じ名前で戻る
        fs::remove_dir_all(d.join("資料{pj}")).unwrap();
        fs::remove_file(d.join("報告書{inv}.pdf")).unwrap();
        assert_eq!(extract(&z).unwrap(), d.join("資料{pj}"));
        assert_eq!(
            fs::read_to_string(d.join("資料{pj}/sub/a.txt")).unwrap(),
            "a"
        );
        assert_eq!(extract(&f).unwrap(), d.join("報告書{inv}.pdf"));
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
