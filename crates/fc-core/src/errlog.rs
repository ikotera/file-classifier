//! エラーの記録（R-112）。データフォルダの `errors.jsonl` に1行1件で足し、設定画面の「エラー」で見る。
//!
//! 大きくなりすぎないよう、[`MAX_BYTES`] を超えたら新しい半分だけを残す。

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// ファイルの大きさの上限。
const MAX_BYTES: u64 = 1024 * 1024;

/// 1件のエラー。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// 起きた時刻（UNIX 時刻の秒）。
    pub time: u64,
    /// 操作（「タグ付与 [wk]」「バックアップ」など）。
    pub op: String,
    /// 対象のパス（無ければ空）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    pub message: String,
}

impl LogEntry {
    pub fn new(op: impl Into<String>, path: Option<&Path>, message: impl Into<String>) -> Self {
        Self {
            time: crate::journal::now_secs(),
            op: op.into(),
            path: path.map(|p| p.display().to_string()).unwrap_or_default(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ErrorLog {
    path: PathBuf,
}

impl ErrorLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn append(&self, entries: &[LogEntry]) -> io::Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        for entry in entries {
            let line = serde_json::to_string(entry).map_err(io::Error::other)?;
            writeln!(file, "{line}")?;
        }
        drop(file);
        self.shrink()
    }

    /// 新しい順に最大 `limit` 件。
    pub fn recent(&self, limit: usize) -> Vec<LogEntry> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        text.lines()
            .rev()
            .filter_map(|l| serde_json::from_str(l).ok())
            .take(limit)
            .collect()
    }

    pub fn clear(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// 上限を超えていたら、新しい半分の行だけを残す。
    fn shrink(&self) -> io::Result<()> {
        if std::fs::metadata(&self.path)?.len() <= MAX_BYTES {
            return Ok(());
        }
        let text = std::fs::read_to_string(&self.path)?;
        let lines: Vec<&str> = text.lines().collect();
        let keep = &lines[lines.len() / 2..];
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, keep.join("\n") + "\n")?;
        std::fs::rename(tmp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_recent_clear() {
        let dir = crate::test_util::tempdir();
        let log = ErrorLog::new(dir.path().join("errors.jsonl"));
        assert!(log.recent(10).is_empty());
        log.append(&[
            LogEntry::new("移動", Some(Path::new("/a")), "失敗1"),
            LogEntry::new("移動", None, "失敗2"),
        ])
        .unwrap();
        let got = log.recent(10);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].message, "失敗2");
        assert_eq!(got[1].path, "/a");
        assert_eq!(log.recent(1).len(), 1);
        log.clear().unwrap();
        assert!(log.recent(10).is_empty());
        log.clear().unwrap();
    }
}
