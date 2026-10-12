//! アイコン表示（R-020）。一覧表示（⌘1）とアイコン表示（⌘2）を切り替える。
//!
//! - 画像・動画・PDF は Quick Look のサムネイルを表示する。表示中のセルの分だけを、まとめて作る。
//! - それ以外とフォルダ、サムネイルが作れない物は Finder と同じアイコンを表示する（R-036）。
//! - 選択・右クリックメニュー・ショートカットなどの操作は一覧表示と同じ。↑↓ は1行（列数ぶん）、←→ は1つ動く。

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img,
    prelude::FluentBuilder,
};

use crate::theme::Theme;
use crate::workspace::Workspace;

/// セルの大きさ（rem。文字の基準の大きさに比例する。R-026）。
const CELL_WIDTH_REMS: f32 = 7.75;
const CELL_HEIGHT_REMS: f32 = 9.375;
const THUMB_REMS: f32 = 6.0;
/// サムネイルの大きさ（ピクセル）。Retina で粗くならないよう表示の2倍強。
const THUMB_PX: u32 = 256;
/// 1回にまとめて作るサムネイルの数。
const THUMB_BATCH: usize = 40;

/// サムネイル（中身の縮小画像）で表示する拡張子（画像・動画・PDF。R-020）。それ以外は Finder のアイコン。
const THUMBNAIL_EXTS: [&str; 23] = [
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "tif", "tiff", "bmp", "svg", "dng", "cr2",
    "cr3", "nef", "arw", "raf", "pdf", "mov", "mp4", "m4v", "avi", "mkv",
];

fn has_thumbnail(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| {
        THUMBNAIL_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ViewMode {
    #[default]
    List,
    Icons,
}

pub(crate) enum Thumb {
    Pending,
    Ready(PathBuf),
    Missing,
}

/// アイコン表示のサムネイルの状態。
#[derive(Default)]
pub(crate) struct Thumbs {
    map: HashMap<PathBuf, Thumb>,
    queue: Vec<PathBuf>,
    running: bool,
}

impl Workspace {
    /// 右ペインの幅から、アイコン表示の列数を決める。
    pub(crate) fn icon_columns(&self, window: &Window) -> usize {
        let mut width = f32::from(window.viewport_size().width) - self.ui.sidebar_width;
        if self.show_preview {
            width -= self.ui.preview_width;
        }
        let cell = CELL_WIDTH_REMS * f32::from(window.rem_size());
        ((width / cell).floor() as usize).max(1)
    }

    pub(crate) fn render_icon_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::for_appearance(window.appearance());
        let focused = self.focus.is_focused(window);
        let cols = self.icon_cols.max(1);
        let mut wanted = Vec::new();
        let rows = range
            .map(|r| {
                let mut row = div().flex().w_full().h(gpui::rems(CELL_HEIGHT_REMS)).px_2();
                for ix in r * cols..((r + 1) * cols).min(self.tree.len()) {
                    let entry = self.tree.rows[ix].entry.clone();
                    if !entry.is_dir()
                        && has_thumbnail(&entry.path)
                        && !self.thumbs.map.contains_key(&entry.path)
                    {
                        wanted.push(entry.path.clone());
                    }
                    let selected = self.tree.is_selected(ix);
                    let picture = match (entry.is_dir(), self.thumbs.map.get(&entry.path)) {
                        // 白地のサムネイル（PDF・テキスト）が背景に溶けないよう、薄い枠を付ける
                        (false, Some(Thumb::Ready(png))) => div()
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                img(png.clone())
                                    .max_w(gpui::rems(THUMB_REMS))
                                    .max_h(gpui::rems(THUMB_REMS))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .into_any_element(),
                        // フォルダと、サムネイルが無い物は Finder と同じアイコン（R-036）。
                        // 自動タグのフォルダはタグ名入りの札を重ねる（R-037）
                        _ => crate::file_icons::icon_element(
                            self.file_icon(&entry, crate::file_icons::LARGE_ICON_PX, cx),
                            gpui::rems(THUMB_REMS),
                            self.auto_tag_badge(&entry, true),
                        ),
                    };
                    let mut tags = div().flex().justify_center().gap_0p5().overflow_hidden();
                    for (k, t) in entry.tags.iter().take(2).enumerate() {
                        tags = tags.child(self.tag_chip_with_menu(ix, k, t, &theme, cx));
                    }
                    row = row.child(
                        div()
                            .id(("cell", ix))
                            .w(gpui::rems(CELL_WIDTH_REMS))
                            .h(gpui::rems(CELL_HEIGHT_REMS - 0.375))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .p_1()
                            .rounded_md()
                            .when(selected, |d| {
                                d.bg(if focused {
                                    theme.selection
                                } else {
                                    theme.selection_unfocused
                                })
                            })
                            .child(
                                div()
                                    .size(gpui::rems(THUMB_REMS))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(picture),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .text_center()
                                    .truncate()
                                    .text_color(if selected && focused {
                                        theme.selection_fg
                                    } else {
                                        theme.fg
                                    })
                                    .child(SharedString::from(entry.display_name.clone())),
                            )
                            .child(tags)
                            .on_click(cx.listener(move |this, event, window, cx| {
                                this.on_row_click(ix, event, window, cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    this.open_context_menu(ix, event.position, window, cx)
                                }),
                            ),
                    );
                }
                row.into_any_element()
            })
            .collect();
        if !wanted.is_empty() {
            self.request_thumbnails(wanted, cx);
        }
        rows
    }

    /// サムネイルを作る順番待ちに加え、まとめて作る。
    fn request_thumbnails(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for p in paths {
            self.thumbs.map.insert(p.clone(), Thumb::Pending);
            self.thumbs.queue.push(p);
        }
        if self.thumbs.running {
            return;
        }
        self.thumbs.running = true;
        let cache = fc_mac::thumbnail_cache_dir();
        cx.spawn(async move |this, cx| {
            loop {
                // 描画中に続けて届く要求をまとめるため、少し待つ
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                let Ok(batch) = this.update(cx, |this, _| {
                    let n = this.thumbs.queue.len().min(THUMB_BATCH);
                    this.thumbs.queue.drain(..n).collect::<Vec<_>>()
                }) else {
                    return;
                };
                if batch.is_empty() {
                    this.update(cx, |this, _| this.thumbs.running = false).ok();
                    return;
                }
                let cache = cache.clone();
                let paths = batch.clone();
                let made = cx
                    .background_executor()
                    .spawn(async move { fc_mac::quicklook_thumbnails(&paths, THUMB_PX, &cache) })
                    .await;
                let alive = this
                    .update(cx, |this, cx| {
                        for (path, png) in batch.into_iter().zip(made) {
                            this.thumbs
                                .map
                                .insert(path, png.map_or(Thumb::Missing, Thumb::Ready));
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

    /// 表示を切り替える。アイコン表示ではリスト表示で開いていたサブフォルダを持ち込まず、
    /// 表示中のフォルダの直下だけを並べる。リスト表示に戻したら開き直す（R-042）。
    pub(crate) fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.view_mode != mode {
            self.view_mode = mode;
            match mode {
                ViewMode::Icons => {
                    // 後ろから閉じる（前から閉じると後ろの行の位置がずれる）。開閉の記憶は変えない
                    for ix in (0..self.tree.len()).rev() {
                        if self.tree.rows[ix].expanded {
                            self.tree.collapse(ix);
                        }
                    }
                }
                ViewMode::List => self.auto_expand(cx),
            }
            if let Some(c) = self.tree.cursor {
                self.scroll_to_cursor(c);
            }
            cx.notify();
        }
    }
}
