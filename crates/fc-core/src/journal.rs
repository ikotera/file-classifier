//! リネーム記録（ジャーナル。PLAN.md §6.2）。
//!
//! 実行したリネームを1行1件の JSON（JSON Lines）で追記する。書き換えはしない。
//! 1回の操作は `op` 行に続く `rename` 行の並びで、操作単位で取り消しと再試行ができる。

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// ジャーナルの1行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Record {
    /// 操作の開始。
    Op {
        id: String,
        /// UNIX 時刻（秒）。
        time: u64,
        description: String,
        /// 取り消し操作なら、取り消した操作の ID。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        undo_of: Option<String>,
        /// 再試行なら、元の操作の ID。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_of: Option<String>,
    },
    /// 1件のリネーム。`error` があれば失敗。
    Rename {
        op: String,
        from: PathBuf,
        to: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// 操作の一覧表示用の要約。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpSummary {
    pub id: String,
    pub time: u64,
    pub description: String,
    pub undo_of: Option<String>,
    pub retry_of: Option<String>,
    pub succeeded: Vec<(PathBuf, PathBuf)>,
    pub failed: Vec<(PathBuf, PathBuf, String)>,
}

#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 1行追記する。フォルダが無ければ作る。
    pub fn append(&self, record: &Record) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())
    }

    /// 全行を読む。壊れた行（書き込み途中で終了した等）は飛ばす。
    pub fn read(&self) -> io::Result<Vec<Record>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect())
    }

    /// 操作ごとにまとめる（古い順）。
    pub fn ops(&self) -> io::Result<Vec<OpSummary>> {
        let mut ops: Vec<OpSummary> = Vec::new();
        for record in self.read()? {
            match record {
                Record::Op {
                    id,
                    time,
                    description,
                    undo_of,
                    retry_of,
                } => ops.push(OpSummary {
                    id,
                    time,
                    description,
                    undo_of,
                    retry_of,
                    succeeded: Vec::new(),
                    failed: Vec::new(),
                }),
                Record::Rename {
                    op,
                    from,
                    to,
                    error,
                } => {
                    let Some(summary) = ops.iter_mut().rev().find(|s| s.id == op) else {
                        continue;
                    };
                    match error {
                        None => summary.succeeded.push((from, to)),
                        Some(e) => summary.failed.push((from, to, e)),
                    }
                }
            }
        }
        Ok(ops)
    }
}

/// 新しい操作 ID（UNIX 時刻のミリ秒）。既存と重なれば1ずつずらす。
pub fn new_op_id(existing: &[OpSummary]) -> String {
    let mut ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let used: HashSet<&str> = existing.iter().map(|o| o.id.as_str()).collect();
    while used.contains(ms.to_string().as_str()) {
        ms += 1;
    }
    ms.to_string()
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;

    #[test]
    fn append_and_group() {
        let tmp = tempdir();
        let j = Journal::new(tmp.path().join("sub/journal.jsonl"));
        assert!(j.ops().unwrap().is_empty());
        j.append(&Record::Op {
            id: "1".into(),
            time: 0,
            description: "d".into(),
            undo_of: None,
            retry_of: None,
        })
        .unwrap();
        j.append(&Record::Rename {
            op: "1".into(),
            from: "/a".into(),
            to: "/b".into(),
            error: None,
        })
        .unwrap();
        j.append(&Record::Rename {
            op: "1".into(),
            from: "/c".into(),
            to: "/d".into(),
            error: Some("x".into()),
        })
        .unwrap();
        // 壊れた行は飛ばす
        OpenOptions::new()
            .append(true)
            .open(j.path())
            .unwrap()
            .write_all(b"{\"type\":\"op\",")
            .unwrap();
        let ops = j.ops().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(
            ops[0].succeeded,
            [(PathBuf::from("/a"), PathBuf::from("/b"))]
        );
        assert_eq!(ops[0].failed.len(), 1);
        assert_ne!(new_op_id(&ops), "");
    }
}
