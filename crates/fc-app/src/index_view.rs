//! タグの索引の組み込み（R-033、S13）。
//!
//! - 起動時に索引を読み込み、前回の走査から時間が経った起点（ホーム・iCloud Drive・Locations に追加した
//!   場所）を裏で走査し直す。
//! - 表示したフォルダと、アプリ内の操作の結果は、その場で索引に反映する。
//! - 左ペインのタグのクリックで、索引からそのタグの項目を一覧する（ネットワーク共有も含めて即座に）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fc_core::index::{self, ScanProgress, TagIndex};
use fc_core::journal::now_secs;
use fc_core::listing::Entry;
use fc_core::tag::TagName;
use gpui::{Context, ScrollStrategy};

use crate::workspace::{SEARCH_LIMIT, SearchState, Workspace};

/// これより前に走査した起点は、起動時に走査し直す（秒）。
const STALE_SECS: u64 = 6 * 3600;
/// 索引の変更をまとめて保存するまでの待ち時間。
const SAVE_DELAY: Duration = Duration::from_secs(3);

/// 索引とその状態。
#[derive(Default)]
pub(crate) struct IndexState {
    pub index: TagIndex,
    pub scanning: bool,
    save_scheduled: bool,
    /// ステータスバーの右側に出す状態（走査中など）。
    pub status: Option<String>,
    /// 索引を変えるたびに増やす（タグの管理のウィンドウが、索引から求める警告を作り直す目安。R-120）。
    pub revision: u64,
}

impl Workspace {
    /// 起動時: 索引を読み込み、古い起点を走査し直す。
    pub(crate) fn start_index(&mut self, cx: &mut Context<Self>) {
        let path = self.data.index_file();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { TagIndex::load(&path) })
                .await;
            this.update(cx, |this, cx| {
                this.idx.index = loaded;
                this.idx.revision += 1;
                this.refresh_aliases(cx);
                this.scan_index(false, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 索引の起点を走査する。`force` なら全て、そうでなければ古い物だけ。
    pub(crate) fn scan_index(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.idx.scanning {
            return;
        }
        // Locations の場所も走査する（Macintosh HD（/）は大きすぎるので除く。R-123）
        let mut extra: Vec<std::path::PathBuf> = self
            .registry
            .places
            .iter()
            .filter(|p| p.as_path() != std::path::Path::new("/"))
            .cloned()
            .collect();
        // 浅い物から並べ、中の場所を重ねて走査しない
        extra.sort_by_key(|p| p.components().count());
        let (roots, skip) = index::default_roots(&extra);
        let now = now_secs();
        let todo: Vec<PathBuf> = roots
            .into_iter()
            .filter(|r| {
                force
                    || self
                        .idx
                        .index
                        .scanned_at(r)
                        .is_none_or(|t| now.saturating_sub(t) > STALE_SECS)
            })
            .collect();
        if todo.is_empty() {
            return;
        }
        self.idx.scanning = true;
        self.idx.status = Some("タグ索引を更新中…".into());
        cx.notify();
        let (config, data_dir) = (self.config.clone(), self.data.path().to_owned());
        cx.spawn(async move |this, cx| {
            for root in todo {
                let (r, s, c, d) = (root.clone(), skip.clone(), config.clone(), data_dir.clone());
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        let mut ex = fc_core::exclude::Exclusions::new(c.exclude.clone(), d);
                        index::scan(
                            &r,
                            &mut ex,
                            &s,
                            &AtomicBool::new(false),
                            &ScanProgress::default(),
                        )
                    })
                    .await;
                let alive = this
                    .update(cx, |this, cx| {
                        if let Some(found) = found {
                            this.idx.index.replace_root(&root, found, now_secs());
                            this.idx.revision += 1;
                            this.save_index_later(cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.idx.scanning = false;
                this.idx.status = None;
                this.refresh_aliases(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 表示したフォルダの中身を索引に反映する。
    pub(crate) fn index_listing(&mut self, dir: &Path, entries: &[Entry], cx: &mut Context<Self>) {
        self.idx.index.update_dir(dir, entries);
        self.idx.revision += 1;
        self.save_index_later(cx);
    }

    /// アプリ内の操作の結果を索引に反映する。
    pub(crate) fn index_renames(&mut self, renames: &[(PathBuf, PathBuf)], cx: &mut Context<Self>) {
        if renames.is_empty() {
            return;
        }
        self.idx.index.apply_renames(renames);
        self.idx.revision += 1;
        self.save_index_later(cx);
        self.refresh_aliases(cx);
    }

    /// 少し待ってから、まとめて保存する（フォルダを開くたびに書き込まないため）。
    fn save_index_later(&mut self, cx: &mut Context<Self>) {
        if self.idx.save_scheduled {
            return;
        }
        self.idx.save_scheduled = true;
        let path = self.data.index_file();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok(snapshot) = this.update(cx, |this, _| {
                this.idx.save_scheduled = false;
                this.idx.index.clone()
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move { snapshot.save(&path) })
                .await
                .ok();
        })
        .detach();
    }

    /// 別名（自動タグのフォルダ名）を、索引と表示中のフォルダから集め直す。
    pub(crate) fn refresh_aliases(&mut self, cx: &mut Context<Self>) {
        // ゴミ箱の中の物は、タグの別名（と、その食い違いの警告）に入れない（R-126）
        let trash = self.config.network_trash.clone();
        self.aliases = self
            .idx
            .index
            .aliases_except(|p| fc_core::index::in_trash(p, &trash));
        self.note_aliases(cx);
    }

    /// タグの付いた項目を索引から一覧する（R-033）。`keep` は選択したままにする項目。
    pub(crate) fn show_tag(
        &mut self,
        tag: TagName,
        keep: Option<HashSet<PathBuf>>,
        cx: &mut Context<Self>,
    ) {
        let hits: Vec<PathBuf> = self
            .idx
            .index
            .find(&tag, &[])
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        let truncated = hits.len() > SEARCH_LIMIT;
        if let Some(old) = &self.search {
            old.cancel_search();
        }
        self.search = Some(SearchState::for_tag(tag.clone(), truncated));
        self.set_search_text(&format!("#{tag}"), cx);
        self.message = None;
        self.generation += 1;
        let generation = self.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (entries, missing) = cx
                .background_executor()
                .spawn(async move {
                    let mut entries = Vec::new();
                    let mut missing = Vec::new();
                    for p in hits.into_iter().take(SEARCH_LIMIT) {
                        match fc_core::listing::entry_for(&p) {
                            Some(e) => entries.push(e),
                            None => missing.push(p),
                        }
                    }
                    (entries, missing)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                // 消えていた項目は索引から外す
                if !missing.is_empty() {
                    this.idx.index.forget(&missing);
                    this.idx.revision += 1;
                    this.save_index_later(cx);
                }
                if let Some(s) = &mut this.search {
                    s.running = false;
                }
                this.tree
                    .restore(entries, Vec::new(), keep.unwrap_or_default(), None);
                this.apply_sort();
                this.schedule_sizes(cx);
                this.update_preview(cx);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 索引を作り直す（メニュー・CLI から）。
    pub(crate) fn rebuild_index(&mut self, cx: &mut Context<Self>) {
        self.scan_index(true, cx);
    }
}

impl SearchState {
    pub(crate) fn cancel_search(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// タグの一覧の状態。範囲は索引の全体（場所の表示はホームからの相対）。
    pub(crate) fn for_tag(tag: TagName, truncated: bool) -> Self {
        Self {
            root: PathBuf::from("/"),
            query: format!("#{tag}"),
            running: true,
            truncated,
            content: false,
            tag: Some(tag),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}
