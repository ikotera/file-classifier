//! ネットワークドライブの今のマウントの一覧と、再接続（R-133）。記録と判定は `fc_core::mounts`。
//!
//! 再接続は AppleScript の `mount volume "<URL>"`（Standard Additions。Finder などのアプリは操作しないので、
//! オートメーションの許可は要らない）。認証は macOS のキーチェーンに保存した物を使い、無ければ macOS が
//! 接続の画面を出す。どちらも時間がかかりうるので、メインスレッド以外から呼ぶこと。

use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `mount` の出力（`fc_core::mounts::parse_mount_output` で読む）。
pub fn mount_table() -> io::Result<String> {
    let out = Command::new("/sbin/mount").output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `osascript` の引数（URL はスクリプトに埋め込まず、引数で渡す）。
pub(crate) fn mount_args(url: &str) -> Vec<String> {
    [
        "-e",
        "on run argv",
        "-e",
        "mount volume (item 1 of argv)",
        "-e",
        "end run",
        "--",
        url,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// `url`（`smb://user@server/share` 等）をマウントする。`limit` を過ぎたら止めて失敗にする。
pub fn mount_volume(url: &str, limit: Duration) -> io::Result<()> {
    let mut child = Command::new("/usr/bin/osascript")
        .args(mount_args(url))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            return Err(io::Error::other(err.trim().to_owned()));
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} 秒で接続できませんでした", limit.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_is_an_argument() {
        let args = mount_args("smb://u@host/a \"b\"");
        assert_eq!(
            args.last().map(String::as_str),
            Some("smb://u@host/a \"b\"")
        );
        assert_eq!(args[args.len() - 2], "--");
    }

    #[test]
    fn reads_mount_table() {
        let text = mount_table().unwrap_or_default();
        // ルートは必ずマウントされている
        assert!(
            fc_core::mounts::parse_mount_output(&text)
                .iter()
                .any(|m| m.mount_point == std::path::Path::new("/"))
        );
    }
}
