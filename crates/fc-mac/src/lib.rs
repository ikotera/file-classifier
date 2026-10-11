//! macOS 固有の処理（ゴミ箱、既定アプリで開く、クリップボード等）を置く（PLAN.md §9.1）。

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
}
