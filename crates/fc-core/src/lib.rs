//! file-classifier のコア。GUI と OS に依存しない処理を置く（PLAN.md §9.1）。

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod autotag;
pub mod backup;
pub mod blocks;
pub mod config;
pub mod errlog;
pub mod exclude;
pub mod exec;
pub mod external_drop;
pub mod filename;
pub mod git_sync;
pub mod index;
pub mod journal;
pub mod listing;
pub mod mounts;
pub mod nfc;
pub mod plan;
pub mod preview;
pub mod registry;
pub mod search;
pub mod tag;
pub mod transfer;
pub mod validate;
pub mod vocab;

pub use filename::TaggedName;
pub use tag::{TagKind, TagName};

#[cfg(test)]
mod test_util {
    /// 名前が `.` で始まらない一時フォルダ。tempfile の既定（`.tmpXXXX`）は隠し項目として
    /// 対象外になるため使わない。
    pub fn tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("fc-test-")
            .tempdir()
            .unwrap()
    }
}
