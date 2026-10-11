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
