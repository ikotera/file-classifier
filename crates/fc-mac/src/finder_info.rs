//! Finder の「情報を見る」のウィンドウを開く（R-135）。
//!
//! AppleScript で Finder に `open information window of <alias>` を送る（`osascript`）。パスは
//! スクリプトに埋め込まず、`on run argv` の引数で渡すので、名前の `"` や `\` をエスケープしなくてよい。
//! 初めて使うとき、macOS が「file-classifier が Finder を制御することを許可しますか」（オートメーション）
//! を尋ねる。拒むと失敗する（システム設定 → プライバシーとセキュリティ → オートメーションで許可を直せる）。
//! `osascript` は Finder の応答を待つので、メインスレッド以外から呼ぶこと。

use std::io;
use std::path::Path;
use std::process::Command;

/// `osascript` に渡すスクリプト（行ごと）。パスは引数（argv）で受ける。
/// `POSIX file` は Finder の tell の外で alias にする（中では Finder の file と解釈されることがある）。
pub(crate) const SCRIPT: &[&str] = &[
    "on run argv",
    "set targets to {}",
    "repeat with p in argv",
    "set end of targets to ((POSIX file (contents of p)) as alias)",
    "end repeat",
    "tell application \"Finder\"",
    "activate",
    "repeat with t in targets",
    "open information window of (contents of t)",
    "end repeat",
    "end tell",
    "end run",
];

/// `osascript` の引数（`-e <行>`… `--` パス…）。
pub(crate) fn osascript_args<P: AsRef<Path>>(paths: &[P]) -> Vec<std::ffi::OsString> {
    let mut args = Vec::new();
    for line in SCRIPT {
        args.push("-e".into());
        args.push((*line).into());
    }
    args.push("--".into());
    for p in paths {
        args.push(p.as_ref().as_os_str().to_owned());
    }
    args
}

/// 各項目について Finder の情報ウィンドウを開く。失敗したら `osascript` のエラー出力を返す。
pub fn show_info<P: AsRef<Path>>(paths: &[P]) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let out = Command::new("/usr/bin/osascript")
        .args(osascript_args(paths))
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(io::Error::other(if msg.contains("-1743") {
            format!(
                "Finder の操作が許可されていません（システム設定 → プライバシーとセキュリティ → オートメーション）: {msg}"
            )
        } else {
            msg
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_passed_as_arguments() {
        let args = osascript_args(&["/tmp/a \"b\" \\c.txt", "/tmp/日本語"]);
        let n = SCRIPT.len() * 2;
        assert_eq!(args[n], "--");
        assert_eq!(args[n + 1], "/tmp/a \"b\" \\c.txt");
        assert_eq!(args[n + 2], "/tmp/日本語");
        // スクリプトの行にはパスを埋め込まない
        assert!(SCRIPT.iter().all(|l| !l.contains("/tmp")));
    }
}
