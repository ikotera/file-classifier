//! Quick Look ペイン（R-007）とフォルダサイズの列（R-018）。
//!
//! - ペインは右ペインの右側に出し、カーソル行をプレビューする。Space かツールバーの ◨ で切り替える。
//!   画像はそのまま、テキストは先頭を、それ以外（PDF・動画・Office 文書・大きな画像など）は
//!   Quick Look のサムネイルを表示する。フォルダは項目数と合計サイズを表示する。
//! - フォルダサイズは表示中のフォルダ行を1つずつバックグラウンドで数え、終わった物から表示する。
//!   結果は覚えておき、アプリ内の操作と再読み込み（⌘R）で捨てる。

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fc_core::listing::{Entry, format_size};
use fc_core::preview::{self, PreviewKind};
use gpui::{
    Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, prelude::FluentBuilder, px,
};

use crate::theme::Theme;
use crate::workspace::{TogglePreview, Workspace, tag_chip};

/// サムネイルの大きさ（ピクセル）。Retina でも粗くならないよう表示幅の2倍強にする。
const THUMBNAIL_PX: u32 = 720;
/// カーソルが止まってからプレビューを作るまでの時間（キーを押し続けたときに無駄に作らないため）。
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(120);

pub(crate) struct PreviewState {
    pub entry: Rc<Entry>,
    pub content: PreviewContent,
}

pub(crate) enum PreviewContent {
    Loading,
    Image(PathBuf),
    Text {
        text: SharedString,
        truncated: bool,
    },
    /// フォルダの合計サイズと項目数。数え終わるまで `None`。
    Folder(Option<(u64, u64)>),
    Error(String),
}

impl Workspace {
    pub(crate) fn toggle_preview(
        &mut self,
        _: &TogglePreview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_preview = !self.show_preview;
        if !self.show_preview {
            self.release_preview_image();
            self.preview = None;
        }
        self.update_preview(cx);
        cx.notify();
    }

    /// カーソル行が変わったら呼ぶ。ペインを出していて、プレビュー中の物と違えば作り直す。
    pub(crate) fn update_preview(&mut self, cx: &mut Context<Self>) {
        if !self.show_preview {
            return;
        }
        let Some(entry) = self
            .tree
            .cursor
            .and_then(|c| self.tree.rows.get(c))
            .map(|r| r.entry.clone())
        else {
            self.release_preview_image();
            self.preview = None;
            cx.notify();
            return;
        };
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.entry.path == entry.path && p.entry.modified == entry.modified)
        {
            return;
        }
        self.preview_generation += 1;
        let generation = self.preview_generation;
        // 前のプレビューの画像はメモリから外す（大きな画像をそのまま読むため）
        self.release_preview_image();
        self.preview = Some(PreviewState {
            entry: entry.clone(),
            content: PreviewContent::Loading,
        });
        cx.notify();
        let cache_dir = fc_mac::thumbnail_cache_dir();
        let cancel = Arc::new(AtomicBool::new(false));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DEBOUNCE).await;
            let still_current = this
                .update(cx, |this, _| this.preview_generation == generation)
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let path = entry.path.clone();
            let is_dir = entry.is_dir();
            let content = cx
                .background_executor()
                .spawn(async move {
                    if is_dir {
                        return PreviewContent::Folder(preview::dir_size(&path, &cancel));
                    }
                    match preview::classify(&path) {
                        Ok(PreviewKind::Image) => PreviewContent::Image(path),
                        Ok(PreviewKind::Text { text, truncated }) => PreviewContent::Text {
                            text: text.into(),
                            truncated,
                        },
                        Ok(PreviewKind::Thumbnail) => {
                            match fc_mac::quicklook_thumbnail(&path, THUMBNAIL_PX, &cache_dir) {
                                Ok(png) => PreviewContent::Image(png),
                                Err(e) => PreviewContent::Error(e.to_string()),
                            }
                        }
                        Err(e) => PreviewContent::Error(e.to_string()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.preview_generation != generation {
                    return;
                }
                if let (PreviewContent::Folder(Some((size, _))), Some(p)) =
                    (&content, &this.preview)
                {
                    this.sizes.insert(p.entry.path.clone(), *size);
                }
                if let Some(p) = &mut this.preview {
                    p.content = content;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 表示中のフォルダ行のうち、まだ数えていない物のサイズを1つずつ数える（R-018）。
    pub(crate) fn schedule_sizes(&mut self, cx: &mut Context<Self>) {
        if !self.config.folder_sizes {
            return;
        }
        self.size_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.size_cancel = cancel.clone();
        let dirs: Vec<PathBuf> = self
            .tree
            .rows
            .iter()
            .filter(|r| r.entry.is_dir() && !self.sizes.contains_key(&r.entry.path))
            .map(|r| r.entry.path.clone())
            .collect();
        if dirs.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for dir in dirs {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let flag = cancel.clone();
                let path = dir.clone();
                let size = cx
                    .background_executor()
                    .spawn(async move { preview::dir_size(&path, &flag) })
                    .await;
                let Some((size, _)) = size else { return };
                let alive = this
                    .update(cx, |this, cx| {
                        this.sizes.insert(dir, size);
                        // サイズで並べているときは、数え終わったフォルダの位置を直す（R-040）
                        if this.ui.sort.col == crate::ui_state::Col::Size {
                            this.apply_sort();
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        })
        .detach();
    }

    /// 覚えているフォルダサイズを捨てる（中身が変わった可能性があるとき）。
    pub(crate) fn clear_sizes(&mut self) {
        self.size_cancel.store(true, Ordering::Relaxed);
        self.sizes.clear();
        self.release_preview_image();
        self.preview = None;
    }

    /// プレビュー中の画像を、次の描画で GPUI のキャッシュから外す。
    fn release_preview_image(&mut self) {
        if let Some(PreviewState {
            content: PreviewContent::Image(path),
            ..
        }) = &self.preview
        {
            self.released_images.push(path.clone());
        }
    }

    /// サイズ列の表示。フォルダは数え終わった物だけ表示する。
    pub(crate) fn size_text(&self, entry: &Entry) -> String {
        match (entry.size, self.sizes.get(&entry.path)) {
            (Some(bytes), _) | (None, Some(&bytes)) => format_size(bytes),
            (None, None) if self.config.folder_sizes && entry.is_dir() => "…".to_owned(),
            _ => "--".to_owned(),
        }
    }

    pub(crate) fn render_preview_pane(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        if !self.show_preview {
            return None;
        }
        let pane = div()
            .id("preview-pane")
            .w(px(self.ui.preview_width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .overflow_y_scroll();
        let Some(state) = &self.preview else {
            return Some(
                pane.child(
                    div()
                        .text_sm()
                        .text_color(theme.fg_muted)
                        .child("項目を選ぶとプレビューを表示します"),
                ),
            );
        };
        let entry = &state.entry;
        let body = match &state.content {
            PreviewContent::Loading => div()
                .text_sm()
                .text_color(theme.fg_muted)
                .child("読み込み中…")
                .into_any_element(),
            PreviewContent::Image(path) => div()
                .w_full()
                .h(px(self.ui.preview_width - 24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                .into_any_element(),
            PreviewContent::Text { text, truncated } => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(theme.bg)
                        .border_1()
                        .border_color(theme.border)
                        .font_family("Menlo")
                        .text_xs()
                        .child(text.clone()),
                )
                .when(*truncated, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.fg_muted)
                            .child("（先頭だけを表示しています）"),
                    )
                })
                .into_any_element(),
            PreviewContent::Folder(info) => div()
                .text_sm()
                .child(match info {
                    Some((size, count)) => format!("{count} 項目、{}", format_size(*size)),
                    None => "数えています…".to_owned(),
                })
                .into_any_element(),
            PreviewContent::Error(e) => div()
                .text_sm()
                .text_color(theme.fg_muted)
                .child(e.clone())
                .into_any_element(),
        };
        let info_row = |label: &'static str, value: String| {
            div()
                .flex()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .w(px(56.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted)
                        .child(label),
                )
                .child(div().min_w_0().child(value))
        };
        let mut tags = div().flex().flex_wrap().gap_1();
        for t in &entry.tags {
            tags = tags.child(tag_chip(t, &self.vocab, theme));
        }
        Some(
            pane.child(
                div()
                    .text_base()
                    .child(SharedString::from(entry.display_name.clone())),
            )
            .when(!entry.tags.is_empty(), |d| d.child(tags))
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(info_row("サイズ", self.size_text(entry)))
                    .child(info_row(
                        "変更日",
                        entry
                            .modified
                            .map(|t| {
                                chrono::DateTime::<chrono::Local>::from(t)
                                    .format("%Y/%m/%d %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default(),
                    ))
                    .child(info_row(
                        "場所",
                        entry
                            .path
                            .parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    )),
            ),
        )
    }
}
