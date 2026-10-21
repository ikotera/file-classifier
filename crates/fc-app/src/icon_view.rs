//! アイコン表示（R-020）。一覧表示（⌘1）とアイコン表示（⌘2）を切り替える。
//!
//! - ファイルは Quick Look のサムネイルを表示する（R-060。画像・PDF に限らず、Quick Look が作れる物は全て）。
//!   表示中のセルの分だけを、まとめて作る。作れなかった拡張子は覚えておき、次からは試さない
//!   （作れない物が混ざると、`qlmanage` の終わりを数秒待つことになるため）。画像・動画・PDF は、
//!   壊れたファイルのせいで種類ごと除外しないよう、常に試す。
//! - フォルダ、中身の空なファイル、サムネイルが作れない物は Finder と同じアイコン（R-036）。
//! - アイコンの大きさはステータスバーのスライダーで連続的に変える（R-058）。タグはアイコンの下側に重ねる（R-059）。
//! - セルの大きさは固定し、はみ出す物は切る（R-057。サムネイルや札が隣のセルに重ならないように）。
//! - 選択・右クリックメニュー・ショートカットなどの操作は一覧表示と同じ。↑↓ は1行（列数ぶん）、←→ は1つ動く。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage,
    Window, div, img, prelude::FluentBuilder, px, rems,
};

use crate::theme::Theme;
use crate::workspace::Workspace;

/// アイコンの大きさの範囲と既定値（rem。文字の基準の大きさに比例する。R-026・R-058）。
pub(crate) const ICON_SIZE_RANGE: (f32, f32) = (2.5, 16.0);
pub(crate) const ICON_SIZE_DEFAULT: f32 = 6.0;
/// 1回にまとめて作るサムネイルの数。
const THUMB_BATCH: usize = 40;
/// サムネイルを作る大きさの段階（ピクセル）。表示の大きさの2倍（Retina）以上で一番小さい物を使う。
const THUMB_STEPS: [u32; 4] = [128, 256, 512, 1024];
/// アイコンに重ねるタグの札1枚ぶんの幅の見積もり（rem。札と間隔）。
const CHIP_REMS: f32 = 2.2;
/// スライダーの幅とつまみの大きさ（ピクセル）。
const SLIDER_WIDTH: f32 = 96.0;
const KNOB: f32 = 14.0;

/// 作れなくても、種類ごと除外はしない拡張子（画像・動画・PDF）。
const ALWAYS_TRY_EXTS: [&str; 23] = [
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "tif", "tiff", "bmp", "svg", "dng", "cr2",
    "cr3", "nef", "arw", "raf", "pdf", "mov", "mp4", "m4v", "avi", "mkv",
];

/// 作れなかった拡張子を覚えておくファイル（サムネイルの置き場所の中）。
const NO_THUMB_FILE: &str = "no-thumbnail-exts.txt";

fn ext_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// 表示の大きさ（ピクセル）に合うサムネイルの段階。
pub(crate) fn thumb_step(display_px: f32) -> u32 {
    let want = (display_px * 2.0).ceil() as u32;
    THUMB_STEPS
        .iter()
        .copied()
        .find(|&s| s >= want)
        .unwrap_or(THUMB_STEPS[THUMB_STEPS.len() - 1])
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
    /// （元のファイル, 大きさの段階）ごとの状態。
    map: HashMap<(PathBuf, u32), Thumb>,
    queue: Vec<(PathBuf, u32)>,
    running: bool,
    /// サムネイルが作れなかった拡張子。`None` ならまだ読み込んでいない。
    no_thumb: Option<HashSet<String>>,
    /// 画面に出した画像（PNG）。フォルダを移るときに GPUI のキャッシュから外す。
    pub(crate) shown: HashSet<PathBuf>,
}

impl Thumbs {
    fn no_thumb(&mut self) -> &mut HashSet<String> {
        self.no_thumb.get_or_insert_with(|| {
            std::fs::read_to_string(fc_mac::thumbnail_cache_dir().join(NO_THUMB_FILE))
                .map(|t| t.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        })
    }

    /// サムネイルを試す価値があるか。
    fn worth_trying(&mut self, path: &Path, size: Option<u64>) -> bool {
        // 中身が空のファイルは qlmanage が止まることがあり、作れる物も無い
        if size == Some(0) {
            return false;
        }
        let ext = ext_of(path);
        ALWAYS_TRY_EXTS.contains(&ext.as_str()) || !self.no_thumb().contains(&ext)
    }

    /// 作れなかったファイルの拡張子を覚える。
    fn remember_failure(&mut self, path: &Path) {
        let ext = ext_of(path);
        if ALWAYS_TRY_EXTS.contains(&ext.as_str()) || !self.no_thumb().insert(ext) {
            return;
        }
        let mut list: Vec<&String> = self.no_thumb().iter().collect();
        list.sort();
        let text: String = list.iter().map(|e| format!("{e}\n")).collect();
        let _ = std::fs::write(fc_mac::thumbnail_cache_dir().join(NO_THUMB_FILE), text);
    }

    /// 段階 `step` のサムネイルがあればそれ、無ければ他の段階でできている物（大きさを変えた直後のつなぎ）。
    fn best(&self, path: &Path, step: u32) -> Option<&PathBuf> {
        let ready = |s: u32| match self.map.get(&(path.to_owned(), s)) {
            Some(Thumb::Ready(p)) => Some(p),
            _ => None,
        };
        ready(step).or_else(|| THUMB_STEPS.iter().rev().find_map(|&s| ready(s)))
    }
}

impl Workspace {
    /// アイコンの大きさ（rem）。
    pub(crate) fn icon_size(&self) -> f32 {
        let (min, max) = ICON_SIZE_RANGE;
        self.ui.icon_size.clamp(min, max)
    }

    /// セルの幅と高さ（rem）。名前は2行まで。
    fn cell_rems(&self) -> (f32, f32) {
        let s = self.icon_size();
        ((s + 1.5).max(6.0), s + 3.4)
    }

    /// 右ペインの幅から、アイコン表示の列数を決める。
    pub(crate) fn icon_columns(&self, window: &Window) -> usize {
        let mut width = f32::from(window.viewport_size().width) - self.ui.sidebar_width - 16.0;
        if self.show_preview {
            width -= self.ui.preview_width;
        }
        let cell = self.cell_rems().0 * f32::from(window.rem_size());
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
        let size = self.icon_size();
        let (cell_w, cell_h) = self.cell_rems();
        let display_px = size * f32::from(window.rem_size());
        let step = thumb_step(display_px);
        let icon_px = step.clamp(64, 512);
        let mut wanted = Vec::new();
        let rows = range
            .map(|r| {
                let mut row = div().flex().w_full().h(rems(cell_h)).px_2();
                for ix in r * cols..((r + 1) * cols).min(self.tree.len()) {
                    let entry = self.tree.rows[ix].entry.clone();
                    if !entry.is_dir()
                        && !self.thumbs.map.contains_key(&(entry.path.clone(), step))
                        && self.thumbs.worth_trying(&entry.path, entry.size)
                    {
                        wanted.push(entry.path.clone());
                    }
                    let selected = self.tree.is_selected(ix);
                    let thumb = (!entry.is_dir())
                        .then(|| self.thumbs.best(&entry.path, step).cloned())
                        .flatten();
                    let picture = match thumb {
                        // 白地のサムネイル（PDF・テキスト）が背景に溶けないよう、薄い枠と影を付ける
                        Some(png) => {
                            self.thumbs.shown.insert(png.clone());
                            div()
                                .max_w(rems(size))
                                .max_h(rems(size))
                                .border_1()
                                .border_color(theme.border)
                                .shadow_sm()
                                .child(
                                    img(png)
                                        .max_w(rems(size))
                                        .max_h(rems(size))
                                        .object_fit(ObjectFit::Contain),
                                )
                                .into_any_element()
                        }
                        // フォルダと、サムネイルが無い物は Finder と同じアイコン（R-036）。
                        // 自動タグのフォルダはタグ色の印を重ねる（R-037）
                        None => crate::file_icons::icon_element(
                            self.file_icon(&entry, icon_px, cx),
                            rems(size),
                            self.auto_tag_badge(&entry, false),
                        ),
                    };
                    // タグはアイコンの下側に重ねる（R-059）
                    // アイコンの幅に入る数だけ出し、入らない分は「+n」にまとめる
                    let fit = ((size / CHIP_REMS).floor() as usize).max(1);
                    let (shown, more) = if entry.tags.len() > fit {
                        (
                            fit.saturating_sub(1).max(1),
                            entry.tags.len() - fit.saturating_sub(1).max(1),
                        )
                    } else {
                        (entry.tags.len(), 0)
                    };
                    let tags = (!entry.tags.is_empty()).then(|| {
                        let mut overlay = div()
                            .absolute()
                            .bottom(px(2.0))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .gap_0p5()
                            .overflow_hidden();
                        for (k, t) in entry.tags.iter().take(shown).enumerate() {
                            overlay = overlay.child(self.tag_chip_with_menu(ix, k, t, &theme, cx));
                        }
                        if more > 0 {
                            overlay = overlay.child(crate::workspace::more_chip(more, &theme));
                        }
                        overlay
                    });
                    row = row.child(
                        div()
                            .id(("cell", ix))
                            // ドラッグしてフォルダへ落とすと移動する（R-096）
                            .when_some(self.files_drag(ix), |d, drag| {
                                d.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                            })
                            .when(entry.is_dir(), |d| {
                                self.drop_into(d, entry.path.clone(), &theme, cx)
                            })
                            .w(rems(cell_w))
                            .h(rems(cell_h))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .pt_1()
                            .overflow_hidden()
                            .child(
                                // Finder と同じく、選択中はアイコンの周りを灰色、名前を青で示す
                                div()
                                    .relative()
                                    .size(rems(size + 0.5))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_end()
                                    .justify_center()
                                    .pb(rems(0.25))
                                    .rounded_lg()
                                    .overflow_hidden()
                                    .when(selected, |d| d.bg(theme.selection_unfocused))
                                    .child(picture)
                                    .children(tags),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .px_1()
                                    .rounded_md()
                                    .text_xs()
                                    .text_center()
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .when(selected, |d| {
                                        d.bg(if focused {
                                            theme.selection
                                        } else {
                                            theme.selection_unfocused
                                        })
                                    })
                                    .text_color(if selected && focused {
                                        theme.selection_fg
                                    } else {
                                        theme.fg
                                    })
                                    // NFD の名前は赤の ⚠（R-103・R-104）
                                    .child(if fc_core::nfc::is_non_nfc(&entry.name) {
                                        let mark = "⚠ ";
                                        gpui::StyledText::new(format!(
                                            "{mark}{}",
                                            entry.display_name
                                        ))
                                        .with_highlights([(
                                            0..mark.len(),
                                            gpui::HighlightStyle {
                                                color: Some(gpui::red()),
                                                ..Default::default()
                                            },
                                        )])
                                        .into_any_element()
                                    } else {
                                        SharedString::from(entry.display_name.clone())
                                            .into_any_element()
                                    }),
                            )
                            .on_click(cx.listener(move |this, event, window, cx| {
                                this.on_row_click(ix, event, window, cx)
                            }))
                            // セルの上の押下は、空いている所のクリック（R-081）として扱わない
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_context_menu(ix, event.position, window, cx)
                                }),
                            ),
                    );
                }
                row.into_any_element()
            })
            .collect();
        if !wanted.is_empty() {
            self.request_thumbnails(wanted, step, cx);
        }
        rows
    }

    /// サムネイルを作る順番待ちに加え、まとめて作る。
    fn request_thumbnails(&mut self, paths: Vec<PathBuf>, step: u32, cx: &mut Context<Self>) {
        for p in paths {
            self.thumbs.map.insert((p.clone(), step), Thumb::Pending);
            self.thumbs.queue.push((p, step));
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
                    // 同じ大きさの物だけをまとめる（qlmanage には大きさを1つしか渡せない）
                    let step = this.thumbs.queue.first().map(|(_, s)| *s);
                    let mut batch = Vec::new();
                    this.thumbs.queue.retain(|(p, s)| {
                        if Some(*s) == step && batch.len() < THUMB_BATCH {
                            batch.push((p.clone(), *s));
                            false
                        } else {
                            true
                        }
                    });
                    batch
                }) else {
                    return;
                };
                let Some(step) = batch.first().map(|(_, s)| *s) else {
                    this.update(cx, |this, _| this.thumbs.running = false).ok();
                    return;
                };
                let cache = cache.clone();
                let paths: Vec<PathBuf> = batch.iter().map(|(p, _)| p.clone()).collect();
                let made = cx
                    .background_executor()
                    .spawn(async move { fc_mac::quicklook_thumbnails(&paths, step, &cache) })
                    .await;
                let alive = this
                    .update(cx, |this, cx| {
                        for ((path, step), png) in batch.into_iter().zip(made) {
                            if png.is_none() {
                                this.thumbs.remember_failure(&path);
                            }
                            this.thumbs
                                .map
                                .insert((path, step), png.map_or(Thumb::Missing, Thumb::Ready));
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

    /// ステータスバーのアイコンの大きさのスライダー（R-058。Finder と同じ位置）。つまみをドラッグして変える。
    pub(crate) fn render_icon_slider(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (min, max) = ICON_SIZE_RANGE;
        let frac = (self.icon_size() - min) / (max - min);
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1p5()
            .child(crate::chrome::toolbar_icon_sized(
                "icons/grid.svg",
                theme.fg_muted,
                9.0,
            ))
            .child(
                div()
                    .id("icon-size-slider")
                    .relative()
                    .w(px(SLIDER_WIDTH))
                    .h(px(KNOB))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(div().w_full().h(px(4.0)).rounded_full().bg(theme.border))
                    .child(
                        div()
                            .absolute()
                            .left(px(frac * (SLIDER_WIDTH - KNOB)))
                            .top_0()
                            .size(px(KNOB))
                            .rounded_full()
                            .bg(gpui::white())
                            .border_1()
                            .border_color(theme.border)
                            .shadow_sm(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.start_icon_size_drag(f32::from(e.position.x));
                        }),
                    )
                    .tooltip(crate::chrome::Tooltip::text("アイコンの大きさ", None)),
            )
            .child(crate::chrome::toolbar_icon_sized(
                "icons/grid.svg",
                theme.fg_muted,
                14.0,
            ))
            .into_any_element()
    }

    /// スライダーのつまみ1ピクセルあたりの、アイコンの大きさの変化（rem）。
    pub(crate) fn icon_size_per_px() -> f32 {
        let (min, max) = ICON_SIZE_RANGE;
        (max - min) / (SLIDER_WIDTH - KNOB)
    }

    /// フォルダを移るときなどに、画面に出したサムネイルを GPUI のキャッシュから外す予約をする
    /// （次の描画で外す。一度表示した画像がアプリを終えるまでメモリに残るのを防ぐ）。
    pub(crate) fn release_thumbnails(&mut self) {
        let shown = std::mem::take(&mut self.thumbs.shown);
        self.released_images.extend(shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps() {
        assert_eq!(thumb_step(40.0), 128);
        assert_eq!(thumb_step(96.0), 256);
        assert_eq!(thumb_step(200.0), 512);
        assert_eq!(thumb_step(2000.0), 1024);
    }
}
