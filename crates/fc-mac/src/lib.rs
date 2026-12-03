//! macOS 固有の処理（ゴミ箱、既定アプリで開く、クリップボード等）を置く（PLAN.md §9.1）。

pub mod archive;
pub mod drag;
pub mod finder_ext;
pub mod finder_info;
pub mod icons;
pub mod mounts;
pub mod trash;
pub mod window;

use std::io;
use std::path::Path;
use std::process::Command;

/// 既定のアプリで開く（Finder のダブルクリックと同じ。R-015）。複数をまとめて渡せる。
/// `open` コマンドの完了は別スレッドで待つ（終了を回収しないとゾンビプロセスが残るため）。
pub fn open_with_default_app<P: AsRef<Path>>(paths: &[P]) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("--");
    for p in paths {
        cmd.arg(p.as_ref());
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// ゴミ箱へ移す（Finder の「ゴミ箱に入れる」と同じ）。成功したら、ゴミ箱の中でのパスを返す。
/// 返したパスへのリネームとしてジャーナルに記録すれば、元の場所へのリネームで取り消せる。
/// ゴミ箱を持たないボリューム（SMB 共有の一部など）ではエラーになる。
#[cfg(target_os = "macos")]
pub fn move_to_trash(path: &Path) -> Result<std::path::PathBuf, String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let mut resulting = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
        .map_err(|e| e.localizedDescription().to_string())?;
    resulting
        .and_then(|u| u.path())
        .map(|p| std::path::PathBuf::from(p.to_string()))
        .ok_or_else(|| "ゴミ箱の中の場所が分かりません".to_owned())
}

/// ファイルを開けるアプリ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    /// 表示名（「テキストエディット」等。`.app` は除く）。
    pub name: String,
    pub path: std::path::PathBuf,
    /// 既定のアプリか。
    pub is_default: bool,
}

/// `path` を開けるアプリの一覧（既定のアプリが先頭、残りは名前順。同名は1つにまとめる）。
#[cfg(target_os = "macos")]
pub fn apps_for(path: &Path) -> Vec<AppInfo> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let workspace = NSWorkspace::sharedWorkspace();
    let default = workspace
        .URLForApplicationToOpenURL(&url)
        .and_then(|u| u.path())
        .map(|p| p.to_string());
    let fm = NSFileManager::defaultManager();
    let mut apps: Vec<AppInfo> = workspace
        .URLsForApplicationsToOpenURL(&url)
        .iter()
        .filter_map(|u| u.path())
        .map(|p| {
            let path = p.to_string();
            let name = fm.displayNameAtPath(&p).to_string();
            AppInfo {
                name: name.strip_suffix(".app").unwrap_or(&name).to_owned(),
                is_default: default.as_deref() == Some(path.as_str()),
                path: path.into(),
            }
        })
        .collect();
    apps.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.cmp(&b.name))
    });
    // 同じアプリの別バージョンが複数入っていると同名が並ぶため、名前で1つにする（既定のアプリを優先）
    let mut seen = std::collections::HashSet::new();
    apps.retain(|a| seen.insert(a.name.clone()));
    apps
}

/// 指定したアプリで開く（Open With）。
pub fn open_with_app<P: AsRef<Path>>(app: &Path, paths: &[P]) -> io::Result<()> {
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-a").arg(app).arg("--");
    for p in paths {
        cmd.arg(p.as_ref());
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// URL を既定のブラウザ等で開く。
pub fn open_url(url: &str) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/open").arg(url).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// ファイルをクリップボードへコピーする（Finder の ⌘C と同じ。Finder で ⌘V すると複製される）。
#[cfg(target_os = "macos")]
pub fn copy_files_to_clipboard<P: AsRef<Path>>(paths: &[P]) -> bool {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSString, NSURL};
    let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = paths
        .iter()
        .map(|p| {
            ProtocolObject::from_retained(NSURL::fileURLWithPath(&NSString::from_str(
                &p.as_ref().to_string_lossy(),
            )))
        })
        .collect();
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    pasteboard.writeObjects(&NSArray::from_retained_slice(&urls))
}

/// クリップボードにあるファイル（Finder やこのアプリでコピーした物）のパス。無ければ空（R-095）。
#[cfg(target_os = "macos")]
pub fn files_from_clipboard() -> Vec<std::path::PathBuf> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSString, NSURL};
    let pasteboard = NSPasteboard::generalPasteboard();
    let Some(items) = pasteboard.pasteboardItems() else {
        return Vec::new();
    };
    // NSPasteboardTypeFileURL の値（定数を読むには unsafe が要るので、値で指定する）
    let file_url = NSString::from_str("public.file-url");
    items
        .iter()
        .filter_map(|item| {
            let url = item.stringForType(&file_url)?;
            let url = NSURL::URLWithString(&url)?;
            url.path().map(|p| std::path::PathBuf::from(p.to_string()))
        })
        .collect()
}

/// 文字列をクリップボードへコピーする。
#[cfg(target_os = "macos")]
pub fn copy_text_to_clipboard(text: &str) -> bool {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSArray, NSString};
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let item = ProtocolObject::from_retained(NSString::from_str(text));
    pasteboard.writeObjects(&NSArray::from_retained_slice(&[item]))
}

/// 新しいサムネイルがこの時間出てこなければ、`qlmanage` が止まったとみなす。
const QL_IDLE: std::time::Duration = std::time::Duration::from_secs(3);
/// `qlmanage` の待ち時間の上限。
const QL_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// `qlmanage` を動かし、`expected` の PNG が揃うか、止まったとみなすまで待つ。入力はつなげない。
///
/// `qlmanage` は、Quick Look が扱えないファイル（中身が空・壊れている物など）があると、そこで止まったまま
/// 終了しない。終了を待ち続けるとアプリの処理が止まり、アプリの終了後もプロセスが残り続けるため、
/// 揃った時点、新しい PNG が [`QL_IDLE`] 出てこない時点、または [`QL_MAX`] で強制終了し、作れた分を使う。
fn run_quicklook(cmd: &mut Command, expected: &[std::path::PathBuf]) -> io::Result<()> {
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let started = std::time::Instant::now();
    let mut last_progress = started;
    let mut done = 0;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        let now_done = expected.iter().filter(|p| p.is_file()).count();
        if now_done > done {
            done = now_done;
            last_progress = std::time::Instant::now();
        }
        if done == expected.len() || last_progress.elapsed() > QL_IDLE || started.elapsed() > QL_MAX
        {
            // 書き込み途中の PNG を切らないよう、少しだけ待ってから止める
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

/// Quick Look のサムネイル（PNG）を作り、そのパスを返す（R-007）。`qlmanage -t` を使う。
/// 同じファイル（パス・サイズ・変更日が同じ）なら `cache_dir` に作った物を使い回す。
pub fn quicklook_thumbnail(
    path: &Path,
    max_px: u32,
    cache_dir: &Path,
) -> io::Result<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), max_px).hash(&mut hasher);
    let out_dir = cache_dir.join(format!("{:016x}", hasher.finish()));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("名前がありません"))?;
    let mut png_name = name.to_os_string();
    png_name.push(".png");
    let png = out_dir.join(png_name);
    if png.is_file() {
        return Ok(png);
    }
    std::fs::create_dir_all(&out_dir)?;
    let mut cmd = Command::new("/usr/bin/qlmanage");
    cmd.arg("-t")
        .arg("-s")
        .arg(max_px.to_string())
        .arg("-o")
        .arg(&out_dir)
        .arg(path);
    run_quicklook(&mut cmd, std::slice::from_ref(&png))?;
    // qlmanage は作れなくても終了コード 0 を返すことがあり、作り終えても終了しないこともあるため、
    // ファイルの有無で判断する
    if png.is_file() {
        Ok(png)
    } else {
        Err(io::Error::other("この種類のファイルはプレビューできません"))
    }
}

/// Spotlight でファイルの内容（と名前・メタデータ）を検索する（R-021）。`root` の下だけを探す。
/// Spotlight の索引が無い場所（多くの SMB 共有、除外設定したフォルダ）では何も見つからない。
pub fn spotlight_search(
    root: &Path,
    text: &str,
    limit: usize,
) -> io::Result<Vec<std::path::PathBuf>> {
    use std::io::{BufRead, BufReader};
    let mut child = Command::new("/usr/bin/mdfind")
        .arg("-onlyin")
        .arg(root)
        .arg(text)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("mdfind の出力を読めません"))?;
    let paths: Vec<std::path::PathBuf> = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .take(limit)
        .map(std::path::PathBuf::from)
        .collect();
    // 上限で読むのをやめたら、残りの出力を待たずに終わらせる
    let _ = child.kill();
    let _ = child.wait();
    Ok(paths)
}

/// 複数ファイルの Quick Look のサムネイルをまとめて作る（アイコン表示用。R-020）。
/// `qlmanage` の起動は1回あたり約 0.15 秒かかるため、まとめて渡す（20件で約 0.7 秒）。
/// 結果は入力と同じ順で、作れなかった物は `None`。キャッシュは [`quicklook_thumbnail`] と共通。
pub fn quicklook_thumbnails(
    paths: &[std::path::PathBuf],
    max_px: u32,
    cache_dir: &Path,
) -> Vec<Option<std::path::PathBuf>> {
    use std::collections::HashSet;
    let targets: Vec<Option<std::path::PathBuf>> = paths
        .iter()
        .map(|p| thumbnail_cache_path(p, max_px, cache_dir).ok())
        .collect();
    let mut todo: Vec<usize> = (0..paths.len())
        .filter(|&i| targets[i].as_ref().is_some_and(|t| !t.is_file()))
        .collect();
    // qlmanage は出力先に「元の名前.png」で書くため、同じ名前が重ならない組に分けて実行する
    while !todo.is_empty() {
        let mut names = HashSet::new();
        let (batch, rest): (Vec<usize>, Vec<usize>) = todo
            .iter()
            .partition(|&&i| names.insert(paths[i].file_name().map(|n| n.to_owned())));
        todo = rest;
        let out = cache_dir.join(format!(".batch-{}", std::process::id()));
        if std::fs::create_dir_all(&out).is_err() {
            break;
        }
        let mut cmd = Command::new("/usr/bin/qlmanage");
        cmd.arg("-t")
            .arg("-s")
            .arg(max_px.to_string())
            .arg("-o")
            .arg(&out)
            .args(batch.iter().map(|&i| &paths[i]));
        let expected: Vec<std::path::PathBuf> = batch
            .iter()
            .filter_map(|&i| paths[i].file_name())
            .map(|n| {
                let mut name = n.to_os_string();
                name.push(".png");
                out.join(name)
            })
            .collect();
        let _ = run_quicklook(&mut cmd, &expected);
        for &i in &batch {
            let (Some(name), Some(target)) = (paths[i].file_name(), &targets[i]) else {
                continue;
            };
            let mut png_name = name.to_os_string();
            png_name.push(".png");
            if let Some(dir) = target.parent() {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::rename(out.join(png_name), target);
            }
        }
        let _ = std::fs::remove_dir_all(&out);
    }
    targets
        .into_iter()
        .map(|t| t.filter(|t| t.is_file()))
        .collect()
}

/// サムネイルのキャッシュ上の置き場所。[`quicklook_thumbnail`] と同じ決め方（パス・サイズ・変更日・大きさ）。
fn thumbnail_cache_path(
    path: &Path,
    max_px: u32,
    cache_dir: &Path,
) -> io::Result<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok(), max_px).hash(&mut hasher);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("名前がありません"))?;
    let mut png_name = name.to_os_string();
    png_name.push(".png");
    Ok(cache_dir
        .join(format!("{:016x}", hasher.finish()))
        .join(png_name))
}

/// Quick Look のサムネイルの置き場所（`~/Library/Caches/file-classifier/quicklook`）。
pub fn thumbnail_cache_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Library/Caches/file-classifier/quicklook")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn trash_and_restore() {
        let dir = std::env::temp_dir().join(format!("fc-trash-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ゴミ箱テスト.txt");
        std::fs::write(&file, "x").unwrap();
        let in_trash = move_to_trash(&file).unwrap();
        assert!(!file.exists());
        assert!(in_trash.exists());
        // 取り消しはジャーナルの逆リネームで行う
        std::fs::rename(&in_trash, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(move_to_trash(&dir.join("nope")).is_err());
    }

    #[test]
    fn thumbnail_of_text_file() {
        let base = std::env::temp_dir().join(format!("fc-ql-test-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("メモ.txt");
        std::fs::write(&file, "hello").unwrap();
        let png = quicklook_thumbnail(&file, 256, &base.join("cache")).unwrap();
        assert!(png.is_file());
        // 2回目はキャッシュを使う（同じパス）
        assert_eq!(
            quicklook_thumbnail(&file, 256, &base.join("cache")).unwrap(),
            png
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn spotlight_runs() {
        // 索引の状態は環境次第なので、件数ではなく実行できることと上限だけを確かめる
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let found = spotlight_search(&home, "kMDItemFSName == '*.txt'", 3).unwrap();
        assert!(found.len() <= 3);
    }

    #[test]
    fn broken_file_does_not_hang() {
        // 中身が空の PDF では qlmanage が終了しない。止まったとみなして打ち切り、他の物は作る
        let base = std::env::temp_dir().join(format!("fc-qlhang-test-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let files = [base.join("空.pdf"), base.join("ok.txt")];
        std::fs::write(&files[0], "").unwrap();
        std::fs::write(&files[1], "hello").unwrap();
        let started = std::time::Instant::now();
        let thumbs = quicklook_thumbnails(&files, 128, &base.join("cache"));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(thumbs[1].is_some());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn batch_thumbnails() {
        let base = std::env::temp_dir().join(format!("fc-qlb-test-{}", std::process::id()));
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        // 別フォルダの同じ名前も、それぞれ作られる
        let files = [
            base.join("a/同名.txt"),
            base.join("b/同名.txt"),
            base.join("a/x.txt"),
        ];
        for f in &files {
            std::fs::write(f, "x").unwrap();
        }
        let thumbs = quicklook_thumbnails(&files, 128, &base.join("cache"));
        assert_eq!(thumbs.len(), 3);
        assert!(
            thumbs
                .iter()
                .all(|t| t.as_ref().is_some_and(|p| p.is_file()))
        );
        assert_ne!(thumbs[0], thumbs[1]);
        // 単体の関数とキャッシュを共有する
        assert_eq!(
            quicklook_thumbnail(&files[2], 128, &base.join("cache")).ok(),
            thumbs[2]
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn apps_for_text_file() {
        let file = std::env::temp_dir().join(format!("fc-apps-test-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let apps = apps_for(&file);
        std::fs::remove_file(&file).unwrap();
        // テキストファイルを開けるアプリは必ずあり、既定のアプリが先頭に来る
        assert!(!apps.is_empty());
        assert!(apps[0].is_default);
        assert!(apps.iter().all(|a| !a.name.ends_with(".app")));
        let names: std::collections::HashSet<_> = apps.iter().map(|a| &a.name).collect();
        assert_eq!(names.len(), apps.len());
    }
}
