//! file-classifier のコア。GUI と OS に依存しない処理を置く（PLAN.md §9.1）。

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod filename;
pub mod tag;
pub mod validate;

pub use filename::TaggedName;
pub use tag::{KindResolver, TagKind, TagName};
