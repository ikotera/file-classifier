//! 名前の変更画面（R-005・R-062〜R-064）。
//!
//! - 上段: 元の名前。中段: 名前をブロックに分けた入力欄（前後に空の欄）。下段: 変更後の名前のプレビュー。
//! - ブロックは編集でき、左端のつまみをドラッグして並べ替える。区切り記号（アンダーバー・空白）は名前全体で
//!   切り替える（既定はアンダーバー。R-075）。
//! - ブロックはクリックで選ぶ（⌘クリックで追加・外す、⇧クリックで範囲。R-072）。ブロックの下の括弧の
//!   ボタンは選んだブロックに当て（R-073）、「選んだブロックで検索」は選んだブロックの文字で検索する（R-074）。
//! - 長いブロックは行の幅いっぱいまで広がり、それでも収まらなければ入力欄の中で横に送る（R-071）。
//! - 複数の項目を選んでいるときは、同じ位置のブロックの違う部分をワイルドカード（＊）で表す
//!   （`fc_core::blocks`）。
//! - 「置き換え」でプレビューの名前を新しいブロックに分け直し、続けて編集できる。「書き換え」（Enter）で実行。
//! - 画面は題名の部分をドラッグして動かせる。タグと拡張子は変えない。
//! - ブロックを画面の外へドラッグすると消える。⌃Z（⌘Z）で戻す（R-068）。
//! - プレビューの名前は、左の虫眼鏡で検索できる（右クリックメニューの「名前で検索」と同じ既定の検索エンジン。
//!   R-067・R-069）。

use std::collections::HashSet;
use std::path::PathBuf;

use fc_core::blocks::{self, Block, Bracket, BracketChoice, Column, Edit, Separator};
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{StartRename, Workspace};

/// 名前の変更画面の状態。
pub(crate) struct RenameEditor {
    targets: Vec<Target>,
    /// 編集中の名前（「置き換え」のたびに更新する）。最後に元の項目をこの名前へ変える。
    current: Vec<String>,
    names: Vec<Vec<Block>>,
    cols: Vec<Column>,
    boxes: Vec<BlockBox>,
    sep: Separator,
    /// 画面を動かした量（中央からのずれ。ピクセル）。
    pub offset: (f32, f32),
    /// ⇧クリックで範囲を選ぶときの起点（最後にクリックしたブロック）。
    anchor: Option<usize>,
    /// 外へドラッグして消したブロックと、その位置（新しい順に戻す）。
    removed: Vec<(usize, BlockBox)>,
}

struct Target {
    path: PathBuf,
    /// 元の名前全体（表示用）。
    original: String,
    /// タグのブロックと拡張子（変えない部分）。
    suffix: String,
}

struct BlockBox {
    input: Entity<TextInput>,
    /// 元の列（前後に足した欄なら `None`）。
    source: Option<usize>,
    bracket: BracketChoice,
    /// 選んでいるか（R-072）。
    selected: bool,
}

/// ドラッグ中のブロック（並べ替え用）。
#[derive(Clone)]
pub(crate) struct BlockDrag {
    pub ix: usize,
    label: SharedString,
}

impl Render for BlockDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        div()
            .px_3()
            .py_1()
            .rounded_full()
            .border_1()
            .border_color(theme.selection)
            .bg(theme.popover_bg)
            .shadow_md()
            .text_sm()
            .text_color(theme.fg)
            .child(self.label.clone())
    }
}

impl RenameEditor {
    /// 変更後の名前（タグと拡張子を除いた部分）。
    fn results(&self, cx: &gpui::App) -> Vec<String> {
        let edits: Vec<Edit> = self
            .boxes
            .iter()
            .map(|b| Edit {
                source: b.source,
                pattern: b.input.read(cx).content().to_owned(),
                bracket: b.bracket,
            })
            .collect();
        blocks::apply(&self.names, &self.cols, &edits, self.sep)
    }

    /// 変更後の名前の問題（項目ごと）。空の名前と、同じフォルダで重なる名前。
    fn problems(&self, results: &[String]) -> Vec<Option<&'static str>> {
        let mut seen = HashSet::new();
        let mut dup = HashSet::new();
        for (t, r) in self.targets.iter().zip(results) {
            let key = (
                t.path.parent().map(PathBuf::from),
                format!("{r}{}", t.suffix).to_lowercase(),
            );
            if !seen.insert(key.clone()) {
                dup.insert(key);
            }
        }
        self.targets
            .iter()
            .zip(results)
            .map(|(t, r)| {
                let key = (
                    t.path.parent().map(PathBuf::from),
                    format!("{r}{}", t.suffix).to_lowercase(),
                );
                if r.trim().is_empty() {
                    Some("名前が空になります")
                } else if dup.contains(&key) {
                    Some("同じ名前が重なります")
                } else {
                    None
                }
            })
            .collect()
    }
}

impl Workspace {
    /// 選択中の項目（複数可）の名前の変更を始める。
    pub(crate) fn start_rename(
        &mut self,
        _: &StartRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let selection = self.tree.selection();
        if selection.is_empty() {
            return self.set_message("名前を変更する項目を選択してください", true, cx);
        }
        let mut targets = Vec::new();
        let mut current = Vec::new();
        for entry in &selection {
            let Some(parsed) = fc_core::TaggedName::parse(&entry.name, entry.is_dir()) else {
                return self.set_message(
                    format!("{} の名前は変更できません（隠し項目等）", entry.name),
                    true,
                    cx,
                );
            };
            current.push(parsed.base.to_owned());
            targets.push(Target {
                path: entry.path.clone(),
                original: entry.name.clone(),
                suffix: entry.name[parsed.base.len()..].to_owned(),
            });
        }
        // 区切りは、元の名前に関わらずアンダーバーを既定にする（R-075）
        let sep = Separator::Underscore;
        let mut editor = RenameEditor {
            targets,
            current,
            names: Vec::new(),
            cols: Vec::new(),
            boxes: Vec::new(),
            sep,
            offset: (0.0, 0.0),
            anchor: None,
            removed: Vec::new(),
        };
        self.rebuild_blocks(&mut editor, window, cx);
        self.dialog = Some(crate::workspace::Dialog::Rename(Box::new(editor)));
        cx.notify();
    }

    /// 編集中の名前をブロックに分け直し、入力欄を作り直す（前後に空の欄を足す）。
    fn rebuild_blocks(
        &mut self,
        editor: &mut RenameEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        editor.names = editor.current.iter().map(|n| blocks::split(n)).collect();
        editor.cols = blocks::columns(&editor.names);
        editor.anchor = None;
        editor.removed.clear();
        let mut boxes = vec![self.new_block_box(None, "", BracketChoice::Set(None), window, cx)];
        for (i, c) in editor.cols.clone().iter().enumerate() {
            boxes.push(self.new_block_box(Some(i), &c.pattern(), c.bracket, window, cx));
        }
        boxes.push(self.new_block_box(None, "", BracketChoice::Set(None), window, cx));
        // 最初のブロックに入力を移す
        if let Some(first) = boxes.get(1).or(boxes.first()) {
            window.focus(&first.input.read(cx).focus_handle(cx));
        }
        editor.boxes = boxes;
    }

    fn new_block_box(
        &mut self,
        source: Option<usize>,
        text: &str,
        bracket: BracketChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BlockBox {
        let theme = Theme::for_appearance(window.appearance());
        let input = cx.new(|cx| {
            let mut input = TextInput::new(if source.is_some() { "" } else { "＋" }, cx);
            input.colors = (
                theme.fg,
                theme.fg_muted,
                theme.selection,
                theme.selection.opacity(0.35),
            );
            input.set_content(text, text.len()..text.len(), cx);
            input
        });
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Submit => this.commit_rename(window, cx),
                TextInputEvent::Cancel => this.close_dialog(window, cx),
            },
        )
        .detach();
        BlockBox {
            input,
            source,
            bracket,
            selected: false,
        }
    }

    fn rename_editor_mut(&mut self) -> Option<&mut RenameEditor> {
        match &mut self.dialog {
            Some(crate::workspace::Dialog::Rename(e)) => Some(e),
            _ => None,
        }
    }

    /// 「置き換え」: プレビューの名前を新しいブロックに分け直す。
    fn replace_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(crate::workspace::Dialog::Rename(mut editor)) = self.dialog.take() else {
            return;
        };
        editor.current = editor.results(cx);
        self.rebuild_blocks(&mut editor, window, cx);
        self.dialog = Some(crate::workspace::Dialog::Rename(editor));
        cx.notify();
    }

    /// 「書き換え」: 元の項目の名前を、プレビューの名前に変える。
    pub(crate) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(crate::workspace::Dialog::Rename(editor)) = &self.dialog else {
            return;
        };
        let results = editor.results(cx);
        if editor.problems(&results).iter().any(Option::is_some) {
            return self.set_message(
                "名前に問題があります（プレビューの赤字を確認してください）",
                true,
                cx,
            );
        }
        let items: Vec<(PathBuf, String)> = editor
            .targets
            .iter()
            .map(|t| t.path.clone())
            .zip(results)
            .collect();
        self.close_dialog(window, cx);
        self.request(fc_core::plan::Request::RenameMany { items }, window, cx);
    }

    fn move_block(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.rename_editor_mut()
            && from < editor.boxes.len()
            && to < editor.boxes.len()
            && from != to
        {
            let b = editor.boxes.remove(from);
            editor.boxes.insert(to, b);
            editor.anchor = None;
            cx.notify();
        }
    }

    /// ブロックを消す（画面の外へドラッグしたとき）。
    pub(crate) fn remove_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.rename_editor_mut()
            && ix < editor.boxes.len()
        {
            let b = editor.boxes.remove(ix);
            editor.removed.push((ix, b));
            editor.anchor = None;
            cx.notify();
        }
    }

    /// 最後に消したブロックを元の位置に戻す。
    pub(crate) fn restore_block(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.rename_editor_mut()
            && let Some((ix, b)) = editor.removed.pop()
        {
            let ix = ix.min(editor.boxes.len());
            editor.boxes.insert(ix, b);
            editor.anchor = None;
            cx.notify();
        }
    }

    /// ブロックをクリックしたとき（R-072）。そのまま: そのブロックだけを選ぶ。⌘: 選択に足す・外す。
    /// ⇧: 最後にクリックしたブロックからの範囲を選ぶ。
    fn click_block(&mut self, ix: usize, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        let Some(editor) = self.rename_editor_mut() else {
            return;
        };
        if ix >= editor.boxes.len() {
            return;
        }
        if modifiers.shift
            && let Some(anchor) = editor.anchor.filter(|a| *a < editor.boxes.len())
        {
            let (lo, hi) = (anchor.min(ix), anchor.max(ix));
            for (k, b) in editor.boxes.iter_mut().enumerate() {
                b.selected = (lo..=hi).contains(&k);
            }
        } else if modifiers.platform {
            editor.boxes[ix].selected = !editor.boxes[ix].selected;
            editor.anchor = Some(ix);
        } else {
            for (k, b) in editor.boxes.iter_mut().enumerate() {
                b.selected = k == ix;
            }
            editor.anchor = Some(ix);
        }
        cx.notify();
    }

    /// 選んだブロックに括弧を当てる（R-073）。
    fn apply_bracket(&mut self, choice: BracketChoice, cx: &mut Context<Self>) {
        if let Some(editor) = self.rename_editor_mut() {
            for b in editor.boxes.iter_mut().filter(|b| b.selected) {
                b.bracket = choice;
            }
            cx.notify();
        }
    }

    /// 選んだブロックの文字（並び順に空白でつなぐ。ワイルドカードは除く）で検索する（R-074）。
    fn search_selected(&mut self, cx: &mut Context<Self>) {
        let Some(crate::workspace::Dialog::Rename(editor)) = &self.dialog else {
            return;
        };
        let term = selected_text(editor, cx);
        if term.is_empty() {
            return self.set_message("検索するブロックを選んでください", true, cx);
        }
        self.open_search(&term, cx);
    }

    /// プレビューの名前（タグと拡張子を除く）を既定の検索エンジンで検索する（R-067・R-069）。
    fn search_preview(&mut self, term: &str, cx: &mut Context<Self>) {
        let term = term.trim();
        if !term.is_empty() {
            self.open_search(term, cx);
        }
    }

    /// 画面の題名をドラッグして動かす。
    pub(crate) fn move_rename_dialog(&mut self, offset: (f32, f32), cx: &mut Context<Self>) {
        if let Some(editor) = self.rename_editor_mut() {
            editor.offset = offset;
            cx.notify();
        }
    }

    pub(crate) fn render_rename_editor(
        &self,
        editor: &RenameEditor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let results = editor.results(cx);
        let problems = editor.problems(&results);
        let can_commit = problems.iter().all(Option::is_none);
        let many = editor.targets.len() > 1;
        let engine = self.search_engine_name();
        let section = |label: &'static str| {
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted)
                .child(label)
        };
        let list_box = || {
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .text_sm()
                .max_h(px(120.0))
                .overflow_hidden()
        };

        // 題名（ドラッグで画面を動かす）
        let title = div()
            .id("rename-title")
            .flex()
            .items_center()
            .justify_between()
            .pb_1()
            .cursor_grab()
            .child(
                div()
                    .text_base()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if many {
                        format!("名前の変更（{} 項目）", editor.targets.len())
                    } else {
                        "名前の変更".to_owned()
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.fg_muted)
                    .child("ここをドラッグして動かせます"),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_dialog_drag(f32::from(e.position.x), f32::from(e.position.y));
                }),
            );

        // 上段: 元の名前
        let mut originals = list_box().id("rename-originals").overflow_y_scroll();
        for t in &editor.targets {
            originals = originals.child(div().truncate().child(t.original.clone()));
        }

        // 中段: ブロック（クリックで選ぶ。R-072）
        let mut row = div().flex().flex_wrap().items_center().gap_1p5();
        for (ix, b) in editor.boxes.iter().enumerate() {
            let text = b.input.read(cx).content().to_owned();
            // 長いブロックは行の幅いっぱいまで広げる。それでも収まらない分は入力欄の中で横に送る（R-071）
            let width = text_width(&text).clamp(48.0, BLOCK_MAX_WIDTH);
            let added = b.source.is_none();
            let label: SharedString = if text.is_empty() {
                "（空）".into()
            } else {
                text.clone().into()
            };
            // 括弧は入力欄の両側に薄く出す。「元のまま」は項目ごとに括弧が違う列
            let (open, close) = match b.bracket {
                BracketChoice::Set(Some(br)) => {
                    let (o, c) = br.chars();
                    (o.to_string(), c.to_string())
                }
                BracketChoice::Keep => ("‹".to_owned(), "›".to_owned()),
                BracketChoice::Set(None) => (String::new(), String::new()),
            };
            let bracket_mark = |t: String| {
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child(t)
            };
            let selected = b.selected;
            let cell = div()
                .id(("block", ix))
                .flex()
                .items_center()
                .gap_0p5()
                .max_w_full()
                .h(px(30.0))
                .pl_1()
                .pr_2()
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    theme.selection
                } else if added {
                    theme.border.opacity(0.6)
                } else {
                    theme.border
                })
                .when(selected, |d| d.border_2())
                .bg(if selected {
                    theme.selection.opacity(0.12)
                } else if added {
                    theme.sidebar_bg
                } else {
                    theme.bg
                })
                .drag_over::<BlockDrag>(move |s, _, _, _| {
                    s.border_color(theme.selection).bg(theme.hover)
                })
                .on_drop(
                    cx.listener(move |this, d: &BlockDrag, _, cx| this.move_block(d.ix, ix, cx)),
                )
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                    this.click_block(ix, e.modifiers(), cx)
                }))
                // 並べ替えのつまみ
                .child(
                    div()
                        .id(("grip", ix))
                        .flex_shrink_0()
                        .px_1()
                        .text_xs()
                        .text_color(theme.fg_muted)
                        .cursor_grab()
                        .child("⋮⋮")
                        .on_drag(BlockDrag { ix, label }, |d, _, _, cx| cx.new(|_| d.clone()))
                        .tooltip(crate::chrome::Tooltip::text(
                            "ドラッグで並べ替え・枠の外へドラッグで削除",
                            None,
                        )),
                )
                .when(!open.is_empty(), |d| d.child(bracket_mark(open)))
                .child(
                    div()
                        .w(px(width))
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .child(b.input.clone()),
                )
                .when(!close.is_empty(), |d| d.child(bracket_mark(close)))
                .when(b.bracket == BracketChoice::Keep, |d| {
                    d.tooltip(crate::chrome::Tooltip::text(
                        "括弧は項目ごとの元のまま",
                        None,
                    ))
                });
            row = row.child(cell);
        }

        // ブロックの下: 選んだブロックへの括弧（R-073）と検索（R-074）
        let chosen: Vec<&BlockBox> = editor.boxes.iter().filter(|b| b.selected).collect();
        let any_selected = !chosen.is_empty();
        let common = chosen
            .first()
            .map(|b| b.bracket)
            .filter(|c| chosen.iter().all(|b| b.bracket == *c));
        let mut choices = vec![("なし".to_owned(), BracketChoice::Set(None))];
        for br in Bracket::ALL {
            choices.push((br.label(), BracketChoice::Set(Some(br))));
        }
        if many {
            choices.push(("元のまま".to_owned(), BracketChoice::Keep));
        }
        let mut bracket_bar = div().flex().flex_wrap().items_center().gap_0p5().child(
            div()
                .text_xs()
                .text_color(theme.fg_muted)
                .mr_1()
                .child("括弧"),
        );
        for (k, (label, choice)) in choices.into_iter().enumerate() {
            let on = common == Some(choice);
            bracket_bar = bracket_bar.child(
                div()
                    .id(("bracket-choice", k))
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .text_sm()
                    .when(on, |d| d.bg(theme.selection).text_color(theme.selection_fg))
                    .when(!on && any_selected, |d| {
                        d.cursor_pointer().hover(|s| s.bg(theme.hover))
                    })
                    .when(!any_selected, |d| d.text_color(theme.fg_muted.opacity(0.5)))
                    .child(label)
                    .when(any_selected, |d| {
                        d.on_click(
                            cx.listener(move |this, _, _, cx| this.apply_bracket(choice, cx)),
                        )
                    }),
            );
        }
        let tools = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(bracket_bar)
            .child(
                div()
                    .id("search-selected")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .py_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.button_bg)
                    .text_sm()
                    .when(!any_selected, |d| d.text_color(theme.fg_muted.opacity(0.5)))
                    .when(any_selected, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(theme.hover))
                            .on_click(cx.listener(|this, _, _, cx| this.search_selected(cx)))
                    })
                    .child(crate::chrome::toolbar_icon_sized(
                        "icons/search.svg",
                        theme.fg_muted,
                        13.0,
                    ))
                    .child("選んだブロックで検索")
                    .tooltip(crate::chrome::Tooltip::text(
                        format!("選んだブロックの文字を {engine} で検索"),
                        None,
                    )),
            );

        // 区切り記号
        let sep_button = |id: &'static str, label: &'static str, sep: Separator| {
            let on = editor.sep == sep;
            div()
                .id(id)
                .px_3()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .cursor_pointer()
                .when(on, |d| d.bg(theme.selection).text_color(theme.selection_fg))
                .when(!on, |d| {
                    d.text_color(theme.fg_muted).hover(|s| s.bg(theme.hover))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(e) = this.rename_editor_mut() {
                        e.sep = sep;
                        cx.notify();
                    }
                }))
        };
        let blocks_header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(section(if many {
                        "置き換え（同じ位置のブロックの違う部分は ＊）"
                    } else {
                        "置き換え"
                    }))
                    .child(div().text_xs().text_color(theme.fg_muted).child(
                        if editor.removed.is_empty() {
                            "クリックで選択（⌘で追加・⇧で範囲）・枠の外へドラッグで削除"
                        } else {
                            "クリックで選択（⌘で追加・⇧で範囲）・枠の外へドラッグで削除・⌃Z で戻す"
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_xs().text_color(theme.fg_muted).child("区切り"))
                    .child(
                        div()
                            .flex()
                            .p(px(2.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border)
                            .child(sep_button(
                                "sep-under",
                                "アンダーバー",
                                Separator::Underscore,
                            ))
                            .child(sep_button("sep-space", "スペース", Separator::Space)),
                    ),
            );

        // 下段: プレビュー
        let mut preview = list_box().id("rename-preview").overflow_y_scroll();
        for (k, ((t, r), problem)) in editor
            .targets
            .iter()
            .zip(&results)
            .zip(&problems)
            .enumerate()
        {
            let term = r.clone();
            preview = preview.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(("preview-search", k))
                            .flex_shrink_0()
                            .p_0p5()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.hover))
                            .child(crate::chrome::toolbar_icon_sized(
                                "icons/search.svg",
                                theme.fg_muted,
                                13.0,
                            ))
                            .tooltip(crate::chrome::Tooltip::text(
                                format!("この名前を {engine} で検索（タグと拡張子を除く）"),
                                None,
                            ))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.search_preview(&term, cx)),
                            ),
                    )
                    .child(div().truncate().child(format!("{r}{}", t.suffix)))
                    .when_some(*problem, |d, p| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(gpui::red())
                                .child(p),
                        )
                    }),
            );
        }

        let button = |id: &'static str, label: &'static str, primary: bool, enabled: bool| {
            div()
                .id(id)
                .px_4()
                .py_1()
                .rounded_full()
                .text_sm()
                .when(primary && enabled, |d| {
                    d.bg(theme.selection).text_color(theme.selection_fg)
                })
                .when(!primary, |d| {
                    d.border_1().border_color(theme.border).bg(theme.button_bg)
                })
                .when(primary && !enabled, |d| {
                    d.bg(theme.button_active).text_color(theme.fg_muted)
                })
                .when(enabled, |d| d.cursor_pointer())
                .child(label)
        };
        let buttons = div()
            .flex()
            .items_center()
            .gap_2()
            .pt_1()
            .child(
                button("rename-replace", "置き換え", false, true)
                    .tooltip(crate::chrome::Tooltip::text(
                        "プレビューの名前をブロックに分け直して、続けて編集する",
                        None,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.replace_step(window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.fg_muted)
                    .child("タグと拡張子はそのまま残ります"),
            )
            .child(
                button("rename-cancel", "キャンセル（Esc）", false, true)
                    .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
            )
            .child(
                button("rename-commit", "書き換え（Enter）", true, can_commit).when(
                    can_commit,
                    |d| {
                        d.on_click(
                            cx.listener(|this, _, window, cx| this.commit_rename(window, cx)),
                        )
                    },
                ),
            );

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(title)
            .child(section("元の名前"))
            .child(originals)
            .child(blocks_header)
            .child(row)
            .child(tools)
            .child(section("プレビュー"))
            .child(preview)
            .child(buttons)
            .into_any_element()
    }
}

/// ブロックの入力欄の幅の上限（ピクセル。名前の変更画面の行の幅に収まる大きさ。R-071）。
const BLOCK_MAX_WIDTH: f32 = 680.0;

/// 選んだブロックの文字を並び順に空白でつないだもの。ワイルドカード（＊・*）と前後の空白は除く。
fn selected_text(editor: &RenameEditor, cx: &gpui::App) -> String {
    editor
        .boxes
        .iter()
        .filter(|b| b.selected)
        .map(|b| {
            b.input
                .read(cx)
                .content()
                .replace([blocks::WILDCARD, '*'], " ")
                .trim()
                .to_owned()
        })
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 入力欄の幅の見積もり（ピクセル）。半角は約 8、全角は約 14。
fn text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { 8.0 } else { 14.0 })
        .sum::<f32>()
        + 12.0
}
