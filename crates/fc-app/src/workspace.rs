//! メインウィンドウ: ツールバー、左ペイン（場所）、右ペイン（フォルダツリー）、ステータスバー。
//!
//! 無操作時に CPU を使わないよう、再描画（`cx.notify()`）は状態が変わったときだけ呼ぶ。
//! ファイル監視も持たない（nohrs で起きたフィードバックループの教訓。PLAN.md §1.3）。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use fc_core::listing::{Entry, format_size, list_dir};
use fc_core::vocab::Vocabulary;
use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, actions, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::theme::{Theme, tag_color};
use crate::tree::Tree;

actions!(
    fc,
    [
        MoveUp,
        MoveDown,
        ExtendUp,
        ExtendDown,
        Expand,
        Collapse,
        OpenSelected,
        GoBack,
        GoForward,
        GoParent,
        SelectAll,
        Refresh
    ]
);

/// キー操作の文脈名（main.rs のキー割り当てと対応）。
pub const CONTEXT: &str = "Workspace";

const ROW_HEIGHT: f32 = 24.0;
const INDENT: f32 = 16.0;
const TAGS_WIDTH: f32 = 220.0;
const SIZE_WIDTH: f32 = 90.0;
const DATE_WIDTH: f32 = 130.0;
const SIDEBAR_WIDTH: f32 = 200.0;

pub struct Workspace {
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    vocab: Vocabulary,
    /// 右ペインに表示しているフォルダ。
    current: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    tree: Tree,
    /// 読み込みの世代。古い読み込み結果を捨てるために使う。
    generation: u64,
    loading: bool,
    error: Option<String>,
    places: Vec<(SharedString, PathBuf)>,
}

impl Workspace {
    pub fn new(
        start: PathBuf,
        vocab: Vocabulary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut this = Self {
            focus,
            scroll: UniformListScrollHandle::new(),
            vocab,
            current: start.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            tree: Tree::default(),
            generation: 0,
            loading: false,
            error: None,
            places: places(),
        };
        this.load(start, cx);
        this
    }

    // ---- 読み込みと移動 ----

    /// フォルダの中身をバックグラウンドで読み、右ペインに表示する。
    fn load(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.current = dir.clone();
        self.loading = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { list_dir(&dir) })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(entries) => this.tree.set_root(entries),
                    Err(e) => {
                        this.tree.set_root(Vec::new());
                        this.error = Some(format!("読み込めません: {e}"));
                    }
                }
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn navigate(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if dir == self.current {
            return;
        }
        self.back
            .push(std::mem::replace(&mut self.current, dir.clone()));
        self.forward.clear();
        self.load(dir, cx);
    }

    fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.back.pop() {
            self.forward.push(self.current.clone());
            self.load(dir, cx);
        }
    }

    fn go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.forward.pop() {
            self.back.push(self.current.clone());
            self.load(dir, cx);
        }
    }

    fn go_parent(&mut self, _: &GoParent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.current.parent() {
            self.navigate(parent.to_owned(), cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.load(self.current.clone(), cx);
    }

    /// 行を展開し、中身をバックグラウンドで読む。
    fn expand_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.tree.expand(ix) {
            return;
        }
        let dir = self.tree.rows[ix].entry.path.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let path = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move { list_dir(&path) })
                .await;
            this.update(cx, |this, cx| {
                this.tree.insert_children(&dir, result.unwrap_or_default());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.tree.rows.get(ix).is_some_and(|r| r.expanded) {
            self.tree.collapse(ix);
            cx.notify();
        } else {
            self.expand_row(ix, cx);
        }
    }

    /// 開く: フォルダは右ペインで開き、ファイルは既定のアプリで開く（R-015）。
    fn open_entries(&mut self, entries: Vec<Rc<Entry>>, cx: &mut Context<Self>) {
        let (dirs, files): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.is_dir());
        if !files.is_empty() {
            let paths: Vec<&Path> = files.iter().map(|e| e.path.as_path()).collect();
            if let Err(e) = fc_mac::open_with_default_app(&paths) {
                self.error = Some(format!("開けません: {e}"));
                cx.notify();
            }
        }
        if let [dir] = dirs.as_slice() {
            self.navigate(dir.path.clone(), cx);
        }
    }

    // ---- キー操作 ----

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-1, false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(1, false, cx);
    }

    fn extend_up(&mut self, _: &ExtendUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-1, true, cx);
    }

    fn extend_down(&mut self, _: &ExtendDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(1, true, cx);
    }

    fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.tree.move_cursor(delta, extend);
        if let Some(c) = self.tree.cursor {
            self.scroll.scroll_to_item(c, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.tree.cursor {
            self.expand_row(c, cx);
        }
    }

    /// 閉じる。閉じた行なら親の行へ移る（Finder と同じ）。
    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.tree.cursor else { return };
        if self.tree.rows[c].expanded {
            self.tree.collapse(c);
        } else if let Some(parent) = self.tree.parent_of(c) {
            self.tree.click(parent, false, false);
            self.scroll.scroll_to_item(parent, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        let selection = self.tree.selection();
        self.open_entries(selection, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.tree.select_all();
        cx.notify();
    }

    fn on_row_click(
        &mut self,
        ix: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        if event.click_count() >= 2 {
            if let Some(row) = self.tree.rows.get(ix) {
                let entry = row.entry.clone();
                self.open_entries(vec![entry], cx);
            }
            return;
        }
        let m = event.modifiers();
        self.tree.click(ix, m.platform, m.shift);
        cx.notify();
    }

    // ---- 描画 ----

    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let button =
            |id: &'static str, icon: &'static str, shortcut: &'static str, enabled: bool| {
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(26.0))
                    .rounded_md()
                    .text_color(if enabled { theme.fg } else { theme.fg_muted })
                    .when(enabled, |d| d.hover(|s| s.bg(theme.hover)).cursor_pointer())
                    .child(div().text_base().child(icon))
                    .child(div().text_xs().text_color(theme.fg_muted).child(shortcut))
            };
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(38.0))
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.border)
            .child(
                button("back", "‹", "⌘[", !self.back.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
            )
            .child(
                button("forward", "›", "⌘]", !self.forward.is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
            )
            .child(
                button("parent", "↑", "⌘↑", self.current.parent().is_some())
                    .on_click(cx.listener(|this, _, w, cx| this.go_parent(&GoParent, w, cx))),
            )
            .child(
                button("refresh", "↻", "⌘R", true)
                    .on_click(cx.listener(|this, _, w, cx| this.refresh(&Refresh, w, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .ml_2()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .truncate()
                    .child(self.current.display().to_string()),
            )
    }

    fn render_sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .flex()
            .flex_col()
            .w(px(SIDEBAR_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(theme.sidebar_bg)
            .border_r_1()
            .border_color(theme.border)
            .p_2()
            .gap_0p5()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.fg_muted)
                    .child("場所"),
            );
        for (ix, (label, path)) in self.places.iter().enumerate() {
            let active = *path == self.current;
            let path = path.clone();
            list = list.child(
                div()
                    .id(("place", ix))
                    .px_2()
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_sm()
                    .truncate()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.selection_unfocused))
                    .when(!active, |d| d.hover(|s| s.bg(theme.hover)))
                    .text_color(theme.fg)
                    .child(label.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.navigate(path.clone(), cx);
                    })),
            );
        }
        list
    }

    fn render_header(&self, theme: &Theme) -> impl IntoElement {
        let cell = |label: &'static str| div().text_xs().text_color(theme.fg_muted).child(label);
        div()
            .flex()
            .items_center()
            .h(px(22.0))
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(cell("名前").flex_1().pl(px(INDENT)))
            .child(cell("タグ").w(px(TAGS_WIDTH)))
            .child(cell("サイズ").w(px(SIZE_WIDTH)).flex().justify_end())
            .child(cell("変更日").w(px(DATE_WIDTH)).pl_4())
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::for_appearance(window.appearance());
        let focused = self.focus.is_focused(window);
        range
            .filter_map(|ix| {
                let row = self.tree.rows.get(ix)?;
                let entry = &row.entry;
                let selected = self.tree.is_selected(ix);
                let (bg, fg, muted) = match (selected, focused) {
                    (true, true) => (
                        Some(theme.selection),
                        theme.selection_fg,
                        theme.selection_fg,
                    ),
                    (true, false) => (Some(theme.selection_unfocused), theme.fg, theme.fg_muted),
                    (false, _) => (
                        (ix % 2 == 1).then_some(theme.row_alt),
                        theme.fg,
                        theme.fg_muted,
                    ),
                };
                let disclosure = if !entry.is_dir() {
                    ""
                } else if row.expanded {
                    "▾"
                } else {
                    "▸"
                };
                let name = div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .pl(px(row.depth as f32 * INDENT))
                    .child(
                        div()
                            .id(("disclosure", ix))
                            .w(px(INDENT))
                            .flex_shrink_0()
                            .text_color(muted)
                            .child(disclosure)
                            .when(entry.is_dir(), |d| {
                                d.cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_row(ix, cx);
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .child(SharedString::from(entry.display_name.clone())),
                    );
                Some(
                    div()
                        .id(("row", ix))
                        .w_full()
                        .whitespace_nowrap()
                        .flex()
                        .items_center()
                        .h(px(ROW_HEIGHT))
                        .px_2()
                        .text_sm()
                        .text_color(fg)
                        .when_some(bg, |d, bg| d.bg(bg))
                        .child(name)
                        .child(self.render_tags(entry, &theme))
                        .child(
                            div()
                                .w(px(SIZE_WIDTH))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(muted)
                                .child(entry.size.map_or_else(|| "--".to_owned(), format_size)),
                        )
                        .child(
                            div()
                                .w(px(DATE_WIDTH))
                                .flex_shrink_0()
                                .pl_4()
                                .text_color(muted)
                                .child(format_time(entry.modified)),
                        )
                        .on_click(cx.listener(move |this, event, window, cx| {
                            this.on_row_click(ix, event, window, cx)
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_tags(&self, entry: &Entry, theme: &Theme) -> impl IntoElement {
        let mut cell = div()
            .w(px(TAGS_WIDTH))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden();
        for tag in &entry.tags {
            let info = self.vocab.get(tag);
            let color: Hsla = tag_color(info.and_then(|i| i.color.as_deref()));
            cell = cell.child(
                div()
                    .px_1p5()
                    .rounded_sm()
                    .text_xs()
                    .bg(color)
                    .text_color(theme.chip_fg)
                    .flex_shrink_0()
                    .child(SharedString::from(tag.to_string())),
            );
        }
        cell
    }

    fn render_status(&self, theme: &Theme) -> impl IntoElement {
        let selected = self.tree.selected.len();
        let text = if self.loading {
            "読み込み中…".to_owned()
        } else if let Some(err) = &self.error {
            err.clone()
        } else if selected > 0 {
            format!("{} 項目中 {selected} 項目を選択", self.tree.len())
        } else {
            format!("{} 項目", self.tree.len())
        };
        div()
            .h(px(24.0))
            .px_3()
            .flex()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.toolbar_bg)
            .text_xs()
            .text_color(if self.error.is_some() {
                gpui::red()
            } else {
                theme.fg_muted
            })
            .child(text)
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let list = uniform_list(
            "rows",
            self.tree.len(),
            cx.processor(|this, range: Range<usize>, window, cx| {
                this.render_rows(range, window, cx)
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1();
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::extend_up))
            .on_action(cx.listener(Self::extend_down))
            .on_action(cx.listener(Self::expand))
            .on_action(cx.listener(Self::collapse))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::go_parent))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::refresh))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.fg)
            .child(self.render_toolbar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sidebar(&theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.render_header(&theme))
                            .child(list),
                    ),
            )
            .child(self.render_status(&theme))
    }
}

/// 左ペインの「場所」。S4 で登録済フォルダとタグの一覧に置き換える。
fn places() -> Vec<(SharedString, PathBuf)> {
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        v.push(("ホーム".into(), home.clone()));
        for (label, sub) in [
            ("デスクトップ", "Desktop"),
            ("書類", "Documents"),
            ("ダウンロード", "Downloads"),
        ] {
            let p = home.join(sub);
            if p.is_dir() {
                v.push((label.into(), p));
            }
        }
    }
    if let Ok(volumes) = std::fs::read_dir("/Volumes") {
        let mut vols: Vec<PathBuf> = volumes.flatten().map(|e| e.path()).collect();
        vols.sort();
        for p in vols {
            let label = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            v.push((label.into(), p));
        }
    }
    v
}

/// 変更日を `2026/10/12 14:03` の形にする（ローカル時刻）。
fn format_time(time: Option<SystemTime>) -> String {
    time.map_or_else(
        || "--".to_owned(),
        |t| {
            chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y/%m/%d %H:%M")
                .to_string()
        },
    )
}
