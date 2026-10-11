//! macOS 固有の処理（ゴミ箱、既定アプリで開く、クリップボード等）を置く（PLAN.md §9.1）。

pub mod finder_ext;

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
    let status = Command::new("/usr/bin/qlmanage")
        .arg("-t")
        .arg("-s")
        .arg(max_px.to_string())
        .arg("-o")
        .arg(&out_dir)
        .arg(path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    // qlmanage は作れなくても終了コード 0 を返すことがあるため、ファイルの有無で判断する
    if status.success() && png.is_file() {
        Ok(png)
    } else {
        Err(io::Error::other("この種類のファイルはプレビューできません"))
    }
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
