//! 名前の変更画面（R-005・R-062〜R-064・R-071〜R-075・R-083〜R-085）。大きさを変えられる別のウィンドウに出す。
//!
//! - 上段: 元の名前（タグと拡張子を除いた部分を直接編集できる。編集するとブロックとプレビューに反映し、
//!   ファイルの名前は「書き換え」まで変えない。R-083）。中段: 名前をブロックに分けた入力欄（前後に空の欄）。
//!   下段: 変更後の名前のプレビュー。上段と下段は7行まで高さが伸び、それ以上は中を巻き取る（R-085）。
//! - ブロックは編集でき、左端のつまみをドラッグして並べ替える。区切り記号（アンダーバー・空白）は名前全体で
//!   切り替える（既定はアンダーバー。R-075）。
//! - ブロックはクリックで選ぶ（⌘クリックで追加・外す、⇧クリックで範囲。R-072）。ブロックの下の括弧の
//!   ボタンは選んだブロックに当て（R-073）、「選んだブロックで検索」は選んだブロックの文字で検索する（R-074）。
//! - 長いブロックは行の幅いっぱいまで広がり、それでも収まらなければ入力欄の中で横に送る（R-071）。
//! - 複数の項目を選んでいるときは、同じ位置のブロックの違う部分をワイルドカード（＊）で表す
//!   （`fc_core::blocks`）。
//! - 「置き換え」でプレビューの名前を新しいブロックに分け直し、続けて編集できる。「書き換え」（Enter）で実行。
//! - ブロックを並びの外へドラッグすると消える。⌃Z（⌘Z）で戻す（R-068）。
//! - プレビューの名前は、左の虫眼鏡で検索できる（右クリックメニューの「名前で検索」と同じ既定の検索エンジン。
//!   R-067・R-069）。
//! - 実行は元のウィンドウ（[`Workspace`]）に頼む。タグと拡張子は変えない。

use std::collections::HashSet;
use std::path::PathBuf;

use fc_core::blocks::{self, Block, Bracket, BracketChoice, Column, Edit, Separator};
use gpui::{
    AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::FluentBuilder, px, size,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{Confirm, DIALOG_CONTEXT, Dismiss, RestoreBlock, StartRename, Workspace};

/// 名前の変更ウィンドウ。
pub(crate) struct RenameEditor {
    /// 実行を頼む元のウィンドウ。
    workspace: WindowHandle<Workspace>,
    focus: FocusHandle,
    targets: Vec<Target>,
    /// 編集中の名前（元の名前の欄の内容。「置き換え」のたびに更新する）。最後に元の項目をこの名前へ変える。
    current: Vec<String>,
    /// 元の名前の欄（項目ごと。R-083）。
    originals: Vec<Entity<TextInput>>,
    names: Vec<Vec<Block>>,
    cols: Vec<Column>,
    boxes: Vec<BlockBox>,
    sep: Separator,
    /// ⇧クリックで範囲を選ぶときの起点（最後にクリックしたブロック）。
    anchor: Option<usize>,
    /// 並びの外へドラッグして消したブロックと、その位置（新しい順に戻す）。
    removed: Vec<(usize, BlockBox)>,
    /// 既定の検索エンジンの名前と URL の型（開いたときのもの）。
    engine: String,
    engine_url: String,
    /// 画面の下に出す注意（書き換えられない理由など）。
    message: Option<String>,
    /// 新しく作ったフォルダの名前を付けているか（R-099）。元の名前の欄は空で始まり、空のまま閉じたときは
    /// 「名称未設定フォルダ」のまま残す。
    new_folder: bool,
    /// ドラッグ中のブロックを落としたときの動き（落とす先のブロック・融合か移動か・動かすブロック。R-129）。
    drop_hint: Option<(usize, DropAction, usize)>,
}

/// ブロックを別のブロックの上に落としたときの動き（R-129）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DropAction {
    /// 2つのブロックを1つにする（隣のブロックの近い側に軽く重ねたとき）。
    Fuse,
    /// その位置へ動かす（隣のブロックの遠い側まで動かしたときは入れ替え）。
    Move,
}

/// `from` のブロックを `to` のブロックの上に落としたときの動き。`right_half` はブロックの右半分か。
fn drop_action(from: usize, to: usize, right_half: bool) -> Option<DropAction> {
    if from == to {
        None
    } else if to == from + 1 {
        Some(if right_half {
            DropAction::Move
        } else {
            DropAction::Fuse
        })
    } else if to + 1 == from {
        Some(if right_half {
            DropAction::Fuse
        } else {
            DropAction::Move
        })
    } else {
        Some(DropAction::Move)
    }
}

struct Target {
    path: PathBuf,
    /// タグのブロックと拡張子（変えない部分）。
    suffix: String,
}

struct BlockBox {
    input: Entity<TextInput>,
    /// 元の列（前後に足した欄なら空。融合したブロックは複数。R-129）。
    origins: Vec<usize>,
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

/// 元の名前の欄とプレビューの1行の高さ（ピクセル）と、巻き取らずに見せる行数（R-085）。
const LIST_ROW: f32 = 22.0;
const LIST_ROWS: usize = 7;

impl Workspace {
    /// 選択中の項目（複数可）の名前の変更を、別のウィンドウで始める。
    pub(crate) fn start_rename(
        &mut self,
        _: &StartRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let selection = self.selection_entries();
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
                suffix: entry.name[parsed.base.len()..].to_owned(),
            });
        }
        self.open_rename_window(targets, current, false, window, cx);
    }

    /// 新しく作ったフォルダの名前を付ける画面を開く（R-099）。元の名前の欄は空で始まる。
    pub(crate) fn name_new_folder(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = Target {
            path,
            suffix: String::new(),
        };
        self.open_rename_window(vec![target], vec![String::new()], true, window, cx);
    }

    fn open_rename_window(
        &mut self,
        targets: Vec<Target>,
        current: Vec<String>,
        new_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        let engine = self.ui.search.current();
        // 開いている名前の変更ウィンドウがあれば閉じてから開く（同時に1つ）
        if let Some(old) = self.rename_window.take() {
            let _ = old.update(cx, |_, window, _| window.remove_window());
        }
        let many = targets.len() > 1;
        let bounds = Bounds::centered(None, size(px(880.0), px(640.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(if new_folder {
                        "新規フォルダの名前".into()
                    } else if many {
                        format!("名前の変更（{} 項目）", targets.len()).into()
                    } else {
                        "名前の変更".into()
                    }),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(560.0), px(420.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let mut editor = RenameEditor {
                        workspace,
                        focus: cx.focus_handle(),
                        targets,
                        current,
                        originals: Vec::new(),
                        names: Vec::new(),
                        cols: Vec::new(),
                        boxes: Vec::new(),
                        // 区切りは、元の名前に関わらずアンダーバーを既定にする（R-075）
                        sep: Separator::Underscore,
                        anchor: None,
                        removed: Vec::new(),
                        drop_hint: None,
                        engine: engine.name,
                        engine_url: engine.url,
                        message: None,
                        new_folder,
                    };
                    editor.originals = (0..editor.current.len())
                        .map(|i| editor.new_original_input(i, window, cx))
                        .collect();
                    editor.rebuild_blocks(!new_folder, window, cx);
                    // 新規フォルダは、元の名前の欄に名前を入れてもらう
                    if new_folder && let Some(first) = editor.originals.first() {
                        window.focus(&first.read(cx).focus_handle(cx));
                    }
                    editor
                })
            },
        );
        match opened {
            Ok(handle) => self.rename_window = Some(handle),
            Err(e) => self.set_message(format!("名前の変更の画面を開けません: {e}"), true, cx),
        }
    }
}

impl Focusable for RenameEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RenameEditor {
    /// 変更後の名前（タグと拡張子を除いた部分）。
    fn results(&self, cx: &gpui::App) -> Vec<String> {
        let edits: Vec<Edit> = self
            .boxes
            .iter()
            .map(|b| Edit {
                origins: b.origins.clone(),
                pattern: b.input.read(cx).content().to_owned(),
                bracket: b.bracket,
            })
            .collect();
        blocks::apply(&self.names, &self.cols, &edits, self.sep)
    }

    /// 変更後の名前の問題（項目ごと）。空の名前、同じフォルダで重なる名前、使えない記号・長すぎる名前
    /// （元の名前に無かった問題だけ。R-127）。
    fn problems(&self, results: &[String]) -> Vec<Option<String>> {
        let key = |t: &Target, r: &str| {
            (
                t.path.parent().map(PathBuf::from),
                format!("{r}{}", t.suffix).to_lowercase(),
            )
        };
        let mut seen = HashSet::new();
        let mut dup = HashSet::new();
        for (t, r) in self.targets.iter().zip(results) {
            let k = key(t, r);
            if !seen.insert(k.clone()) {
                dup.insert(k);
            }
        }
        self.targets
            .iter()
            .zip(results)
            .map(|(t, r)| {
                if r.trim().is_empty() && self.new_folder {
                    None
                } else if r.trim().is_empty() {
                    Some("名前が空になります".to_owned())
                } else if dup.contains(&key(t, r)) {
                    Some("同じ名前が重なります".to_owned())
                } else {
                    let old = t
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    fc_core::validate::check_rename(&old, &format!("{r}{}", t.suffix))
                        .into_iter()
                        .find(|i| i.severity == fc_core::validate::Severity::Error)
                        .map(|i| i.problem.to_string())
                }
            })
            .collect()
    }

    fn input(
        placeholder: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let theme = Theme::for_appearance(window.appearance());
        cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.colors = (
                theme.fg,
                theme.fg_muted,
                theme.selection,
                theme.selection.opacity(0.35),
            );
            input.set_content(text, text.len()..text.len(), cx);
            input
        })
    }

    /// 元の名前の欄（R-083）。編集すると、その名前を分け直してブロックとプレビューに反映する。
    fn new_original_input(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let placeholder = if self.new_folder {
            "名称未設定フォルダ（新しいフォルダの名前を入れてください）"
        } else {
            ""
        };
        let input = Self::input(placeholder, &self.current[i], window, cx);
        // 元の名前の欄は、テキストエディタの行のように↑↓←→で行き来する（R-097）
        input.update(cx, |input, _| input.vertical_nav = true);
        cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => {
                    let text = input.read(cx).content().to_owned();
                    if let Some(c) = this.current.get_mut(i) {
                        *c = text;
                    }
                    this.rebuild_blocks(false, window, cx);
                    cx.notify();
                }
                TextInputEvent::Submit => this.commit_rename(window, cx),
                TextInputEvent::Cancel => window.remove_window(),
                TextInputEvent::Vertical { down, column } => {
                    let next = if *down {
                        i.checked_add(1)
                    } else {
                        i.checked_sub(1)
                    };
                    if let Some(target) = next.and_then(|n| this.originals.get(n)).cloned() {
                        target.update(cx, |t, cx| t.set_cursor_column(*column, cx));
                        window.focus(&target.read(cx).focus_handle(cx));
                    }
                }
            },
        )
        .detach();
        input
    }

    /// 編集中の名前をブロックに分け直し、入力欄を作り直す（前後に空の欄を足す）。
    fn rebuild_blocks(&mut self, focus_first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.names = self.current.iter().map(|n| blocks::split(n)).collect();
        self.cols = blocks::columns(&self.names);
        self.anchor = None;
        self.removed.clear();
        let mut boxes =
            vec![self.new_block_box(Vec::new(), "", BracketChoice::Set(None), window, cx)];
        for (i, c) in self.cols.clone().iter().enumerate() {
            boxes.push(self.new_block_box(vec![i], &c.pattern(), c.bracket, window, cx));
        }
        boxes.push(self.new_block_box(Vec::new(), "", BracketChoice::Set(None), window, cx));
        // 一番左のブロックを選んでおく（前の空の欄の次。R-128）
        if boxes.len() > 2 {
            boxes[1].selected = true;
            self.anchor = Some(1);
        }
        // 最初のブロックに入力を移す（元の名前の欄を編集しているときは移さない）
        if focus_first && let Some(first) = boxes.get(1).or(boxes.first()) {
            window.focus(&first.input.read(cx).focus_handle(cx));
        }
        self.boxes = boxes;
    }

    fn new_block_box(
        &mut self,
        origins: Vec<usize>,
        text: &str,
        bracket: BracketChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BlockBox {
        let input = Self::input(if origins.is_empty() { "＋" } else { "" }, text, window, cx);
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Vertical { .. } => {}
                TextInputEvent::Submit => this.commit_rename(window, cx),
                TextInputEvent::Cancel => window.remove_window(),
            },
        )
        .detach();
        BlockBox {
            input,
            origins,
            bracket,
            selected: false,
        }
    }

    /// 「置き換え」: プレビューの名前を新しいブロックに分け直す。元の名前の欄も、分け直した名前にする。
    fn replace_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.current = self.results(cx);
        for (input, text) in self.originals.iter().zip(&self.current) {
            input.update(cx, |i, cx| i.set_content(text, text.len()..text.len(), cx));
        }
        self.rebuild_blocks(true, window, cx);
        cx.notify();
    }

    /// 「書き換え」: 元の項目の名前を、プレビューの名前に変える（実行は元のウィンドウに頼む）。
    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.results(cx);
        if self.problems(&results).iter().any(Option::is_some) {
            self.message =
                Some("名前に問題があります（プレビューの赤字を確認してください）".into());
            return cx.notify();
        }
        // 新規フォルダで名前を入れなかったときは「名称未設定フォルダ」のまま残す（R-099）
        if self.new_folder && results.iter().all(|r| r.trim().is_empty()) {
            return window.remove_window();
        }
        let items: Vec<(PathBuf, String)> = self
            .targets
            .iter()
            .map(|t| t.path.clone())
            .zip(results)
            .collect();
        let workspace = self.workspace;
        window.remove_window();
        cx.spawn(async move |_, cx| {
            workspace
                .update(cx, |ws, window, cx| {
                    window.activate_window();
                    ws.request(fc_core::plan::Request::RenameMany { items }, window, cx);
                })
                .ok();
        })
        .detach();
    }

    fn move_block(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from < self.boxes.len() && to < self.boxes.len() && from != to {
            let b = self.boxes.remove(from);
            self.boxes.insert(to, b);
            self.anchor = None;
            cx.notify();
        }
    }

    /// 隣り合う2つのブロック（`left` と `left + 1`）を1つにする（R-129・R-131）。括弧は文字として残す。
    fn fuse_blocks(&mut self, left: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let right = left + 1;
        if right >= self.boxes.len() {
            return false;
        }
        let (l, r) = (&self.boxes[left], &self.boxes[right]);
        let lt = l.input.read(cx).content().to_owned();
        let rt = r.input.read(cx).content().to_owned();
        let Some(pattern) = blocks::fuse((&lt, l.bracket), (&rt, r.bracket)) else {
            self.message = Some(
                "括弧が項目ごとに違うブロック（‹›）は融合できません。先に括弧を選んでください"
                    .into(),
            );
            cx.notify();
            return false;
        };
        let mut origins = l.origins.clone();
        origins.extend(r.origins.iter().copied());
        let mut fused = self.new_block_box(origins, &pattern, BracketChoice::Set(None), window, cx);
        fused.selected = true;
        self.boxes.splice(left..=right, [fused]);
        self.anchor = Some(left);
        self.message = None;
        cx.notify();
        true
    }

    /// 「非ブロック化」: 選んだブロックの括弧を文字のまま残し、区切りとして扱わない（左隣のブロックと
    /// 1つにする。左隣が空の欄なら右隣と。R-131）。
    fn unblock_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected: Vec<usize> = (0..self.boxes.len())
            .filter(|&i| self.boxes[i].selected)
            .collect();
        // 右から処理すれば、左のブロックの位置は変わらない
        for &ix in selected.iter().rev() {
            let empty = |b: &BlockBox, cx: &Context<Self>| b.input.read(cx).content().is_empty();
            let left_ok = ix > 0 && !empty(&self.boxes[ix - 1], cx);
            if left_ok {
                self.fuse_blocks(ix - 1, window, cx);
            } else if ix + 1 < self.boxes.len() && !empty(&self.boxes[ix + 1], cx) {
                self.fuse_blocks(ix, window, cx);
            } else if let BracketChoice::Set(Some(b)) = self.boxes[ix].bracket {
                // 隣が無ければ、括弧を文字にするだけ
                let (open, close) = b.chars();
                let text = format!("{open}{}{close}", self.boxes[ix].input.read(cx).content());
                self.boxes[ix]
                    .input
                    .update(cx, |i, cx| i.set_content(&text, text.len()..text.len(), cx));
                self.boxes[ix].bracket = BracketChoice::Set(None);
            }
        }
        cx.notify();
    }

    /// ブロックを別のブロックの上に落としたとき（R-129）。
    fn drop_block(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let action = match self.drop_hint.take() {
            Some((t, a, _)) if t == to => Some(a),
            _ => drop_action(from, to, false),
        };
        match action {
            Some(DropAction::Fuse) => {
                self.fuse_blocks(from.min(to), window, cx);
            }
            Some(DropAction::Move) => self.move_block(from, to, cx),
            None => cx.notify(),
        }
    }

    /// ドラッグ中、マウスの下のブロックと、その左右どちらの半分かから、落としたときの動きを決める（R-129）。
    fn update_drop_hint(
        &mut self,
        to: usize,
        event: &gpui::DragMoveEvent<BlockDrag>,
        cx: &mut Context<Self>,
    ) {
        let pos = event.event.position;
        let inside = event.bounds.contains(&pos);
        let hint = if inside {
            let from = event.drag(cx).ix;
            let right_half = pos.x > event.bounds.center().x;
            drop_action(from, to, right_half).map(|a| (to, a, from))
        } else {
            None
        };
        if inside {
            if self.drop_hint != hint {
                self.drop_hint = hint;
                cx.notify();
            }
        } else if self.drop_hint.is_some_and(|(t, _, _)| t == to) {
            self.drop_hint = None;
            cx.notify();
        }
    }

    /// ブロックを消す（並びの外へドラッグしたとき）。
    fn remove_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.boxes.len() {
            let b = self.boxes.remove(ix);
            self.removed.push((ix, b));
            self.anchor = None;
            cx.notify();
        }
    }

    /// 最後に消したブロックを元の位置に戻す。
    fn restore_block(&mut self, cx: &mut Context<Self>) {
        if let Some((ix, b)) = self.removed.pop() {
            let ix = ix.min(self.boxes.len());
            self.boxes.insert(ix, b);
            self.anchor = None;
            cx.notify();
        }
    }

    /// ブロックをクリックしたとき（R-072）。そのまま: そのブロックだけを選ぶ。⌘: 選択に足す・外す。
    /// ⇧: 最後にクリックしたブロックからの範囲を選ぶ。
    fn click_block(&mut self, ix: usize, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        if ix >= self.boxes.len() {
            return;
        }
        if modifiers.shift
            && let Some(anchor) = self.anchor.filter(|a| *a < self.boxes.len())
        {
            let (lo, hi) = (anchor.min(ix), anchor.max(ix));
            for (k, b) in self.boxes.iter_mut().enumerate() {
                b.selected = (lo..=hi).contains(&k);
            }
        } else if modifiers.platform {
            self.boxes[ix].selected = !self.boxes[ix].selected;
            self.anchor = Some(ix);
        } else {
            for (k, b) in self.boxes.iter_mut().enumerate() {
                b.selected = k == ix;
            }
            self.anchor = Some(ix);
        }
        cx.notify();
    }

    /// 選んだブロックに括弧を当てる（R-073）。
    fn apply_bracket(&mut self, choice: BracketChoice, cx: &mut Context<Self>) {
        for b in self.boxes.iter_mut().filter(|b| b.selected) {
            b.bracket = choice;
        }
        cx.notify();
    }

    /// 既定の検索エンジンで検索する（R-067・R-069）。
    fn search(&mut self, term: &str, cx: &mut Context<Self>) {
        let term = term.trim();
        if term.is_empty() {
            return;
        }
        let url = fc_mac::finder_ext::search_url(&self.engine_url, term);
        if let Err(e) = fc_mac::open_url(&url) {
            self.message = Some(format!("ブラウザを開けません: {e}"));
            cx.notify();
        }
    }

    /// 選んだブロックの文字（並び順に空白でつなぐ。ワイルドカードは除く）で検索する（R-074）。
    fn search_selected(&mut self, cx: &mut Context<Self>) {
        let term = selected_text(self, cx);
        if term.is_empty() {
            self.message = Some("検索するブロックを選んでください".into());
            return cx.notify();
        }
        self.search(&term, cx);
    }
}

impl Render for RenameEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let results = self.results(cx);
        let problems = self.problems(&results);
        let can_commit = problems.iter().all(Option::is_none);
        // ドラッグが終わったら、落とす先の印を消す
        if !cx.has_active_drag() {
            self.drop_hint = None;
        }
        let many = self.targets.len() > 1;
        let engine = self.engine.clone();
        // ブロックの入力欄の幅の上限: ウィンドウの幅いっぱい（R-071）
        let max_width = (f32::from(window.viewport_size().width) - 140.0).max(160.0);
        let section = |label: &'static str| {
            div()
                .flex_shrink_0()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted)
                .child(label)
        };
        // 元の名前とプレビューの枠: 7行までは高さが伸び、それ以上は中を巻き取る（R-085）
        let list_box = |id: &'static str| {
            div()
                .id(id)
                // ウィンドウが低いときは縮める（2行分までは残す）
                .flex_shrink()
                .min_h(px(LIST_ROW * 2.0 + 12.0))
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
                .max_h(px(LIST_ROW * LIST_ROWS as f32
                    + 2.0 * (LIST_ROWS - 1) as f32
                    + 10.0))
                .overflow_y_scroll()
        };

        // 上段: 元の名前（直接編集できる。R-083）
        let mut originals = list_box("rename-originals");
        for (input, t) in self.originals.iter().zip(&self.targets) {
            originals = originals.child(
                div()
                    .flex_none()
                    .h(px(LIST_ROW))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(input.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.fg_muted)
                            .child(t.suffix.clone()),
                    ),
            );
        }

        // 中段: ブロック（クリックで選ぶ。R-072）
        let mut row = div()
            .id("rename-blocks")
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            // ドラッグ中の札（融合・入れ替え）がブロックの上にはみ出しても切れないよう、上を空ける
            .pt(px(10.0))
            // ブロックの並びの中（ブロックの外）に落としたときは何もしない。並びの外に落とすと消える（R-068）
            .on_drop(cx.listener(|_, _: &BlockDrag, _, _| {}));
        for (ix, b) in self.boxes.iter().enumerate() {
            let text = b.input.read(cx).content().to_owned();
            // 長いブロックは行の幅いっぱいまで広げる。それでも収まらない分は入力欄の中で横に送る（R-071）
            let width = text_width(&text).clamp(48.0, max_width);
            let added = b.origins.is_empty();
            let hint = self.drop_hint.filter(|(t, _, _)| *t == ix);
            // 移動のときは、入る側に線を出す（左から来たら右側、右から来たら左側）
            let from_left = hint.is_some_and(|(_, _, from)| from < ix);
            let hint = hint.map(|(_, a, from)| (a, from.abs_diff(ix) == 1));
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
                // 隣のブロックの近い側に重ねると融合、遠い側や離れたブロックへは移動（R-129）
                .relative()
                .on_drag_move::<BlockDrag>(cx.listener(move |this, e, _, cx| {
                    this.update_drop_hint(ix, e, cx)
                }))
                .on_drop(cx.listener(move |this, d: &BlockDrag, window, cx| {
                    this.drop_block(d.ix, ix, window, cx)
                }))
                .map(|d| match hint {
                    // 融合: 緑の地と枠、「融合」の札
                    Some((DropAction::Fuse, _)) => d
                        .border_2()
                        .border_color(gpui::green())
                        .bg(gpui::green().opacity(0.15))
                        .child(drop_badge("＋ 融合", gpui::green())),
                    // 移動: 入る側に太い青の線、「入れ替え」（隣）・「移動」の札
                    Some((DropAction::Move, adjacent)) => {
                        let d = if from_left {
                            d.border_r_4()
                        } else {
                            d.border_l_4()
                        };
                        d.border_color(theme.selection).child(drop_badge(
                            if adjacent { "⇄ 入れ替え" } else { "→ 移動" },
                            theme.selection,
                        ))
                    }
                    None => d,
                })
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
                            "ドラッグ: 隣のブロックの近い側に重ねると融合、遠い側や離れた所へは移動。並びの外へ落とすと削除",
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
        let chosen: Vec<&BlockBox> = self.boxes.iter().filter(|b| b.selected).collect();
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
        // 非ブロック化: 括弧を文字のまま残し、区切りとして扱わない（R-131）
        let bracket_bar = bracket_bar.child(
            div()
                .id("bracket-unblock")
                .ml_1()
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_sm()
                .border_1()
                .border_color(theme.border)
                .when(!any_selected, |d| d.text_color(theme.fg_muted.opacity(0.5)))
                .when(any_selected, |d| {
                    d.cursor_pointer().hover(|s| s.bg(theme.hover)).on_click(
                        cx.listener(|this, _, window, cx| this.unblock_selected(window, cx)),
                    )
                })
                .child("非ブロック化")
                .tooltip(crate::chrome::Tooltip::text(
                    "括弧の文字はそのまま残し、区切りとして扱わない（隣のブロックと1つにする）",
                    None,
                )),
        );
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
            let on = self.sep == sep;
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
                    this.sep = sep;
                    cx.notify();
                }))
        };
        let blocks_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                // 狭いウィンドウでは説明を省略して、区切りの切り替えと重ならないようにする
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(section(if many {
                        "置き換え（同じ位置のブロックの違う部分は ＊）"
                    } else {
                        "置き換え"
                    }))
                    .child(div().min_w_0().truncate().text_xs().text_color(theme.fg_muted).child(
                        if self.removed.is_empty() {
                            "クリックで選択（⌘で追加・⇧で範囲）・並びの外へドラッグで削除"
                        } else {
                            "クリックで選択（⌘で追加・⇧で範囲）・並びの外へドラッグで削除・⌃Z で戻す"
                        },
                    )),
            )
            .child(
                div()
                    .flex_shrink_0()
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
        let mut preview = list_box("rename-preview");
        for (k, ((t, r), problem)) in self.targets.iter().zip(&results).zip(&problems).enumerate() {
            let term = r.clone();
            preview = preview.child(
                div()
                    .flex_none()
                    .h(px(LIST_ROW))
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
                            .on_click(cx.listener(move |this, _, _, cx| this.search(&term, cx))),
                    )
                    .map(|d| {
                        if r.trim().is_empty() && self.new_folder {
                            d.child(
                                div()
                                    .truncate()
                                    .text_color(theme.fg_muted)
                                    .child("名称未設定フォルダ（名前を入れないときはこのまま）"),
                            )
                        } else {
                            d.child(
                                div()
                                    .truncate()
                                    .child(highlight_forbidden(format!("{r}{}", t.suffix))),
                            )
                        }
                    })
                    .when_some(problem.clone(), |d, p| {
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
            .flex_none()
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
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .when_some(
                        // 書き換える前から、名前の問題を出しておく（R-127）
                        self.message.clone().or_else(|| {
                            problems
                                .iter()
                                .flatten()
                                .next()
                                .map(|p| format!("書き換えられません: {p}（プレビューの赤字）"))
                        }),
                        |d, m| d.text_color(gpui::red()).child(m),
                    )
                    .when(self.message.is_none() && can_commit, |d| {
                        d.text_color(theme.fg_muted)
                            .child("タグと拡張子はそのまま残ります。ファイルの名前は「書き換え」で変わります")
                    }),
            )
            .child(
                button("rename-cancel", "キャンセル（Esc）", false, true)
                    .on_click(cx.listener(|_, _, window, _| window.remove_window())),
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
            .key_context(DIALOG_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.commit_rename(window, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &RestoreBlock, _, cx| this.restore_block(cx)))
            // ブロックの並びの外に落とすと消す（R-068）
            .on_drop(cx.listener(|this, d: &BlockDrag, _, cx| this.remove_block(d.ix, cx)))
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(theme.sidebar_bg)
            .text_color(theme.fg)
            .child(section("元の名前（ここで直接編集できます）"))
            .child(originals)
            .child(blocks_header)
            .child(
                div()
                    .id("rename-blocks-scroll")
                    .flex_1()
                    .min_h(px(60.0))
                    .overflow_y_scroll()
                    .child(row),
            )
            .child(tools)
            .child(section("プレビュー"))
            .child(preview)
            .child(buttons)
    }
}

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

/// ドラッグ中のブロックの上に出す札（融合・入れ替え・移動。R-129）。
fn drop_badge(text: &'static str, color: gpui::Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top(px(-10.0))
        .right(px(4.0))
        .px_1p5()
        .rounded_full()
        .bg(color)
        .text_color(gpui::white())
        .text_xs()
        .child(text)
}

/// 使えない記号（Windows で使えない記号と制御文字）を赤字にした名前（R-127）。
fn highlight_forbidden(text: String) -> gpui::StyledText {
    let red = gpui::HighlightStyle {
        color: Some(gpui::red()),
        font_weight: Some(gpui::FontWeight::BOLD),
        ..Default::default()
    };
    let ranges: Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> = text
        .char_indices()
        .filter(|(_, c)| fc_core::validate::is_forbidden_char(*c))
        .map(|(i, c)| (i..i + c.len_utf8(), red))
        .collect();
    gpui::StyledText::new(text).with_highlights(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_actions() {
        // 右隣の左半分（近い側）は融合、右半分（遠い側）は入れ替え（R-129）
        assert_eq!(drop_action(1, 2, false), Some(DropAction::Fuse));
        assert_eq!(drop_action(1, 2, true), Some(DropAction::Move));
        // 左隣は右半分が近い側
        assert_eq!(drop_action(2, 1, true), Some(DropAction::Fuse));
        assert_eq!(drop_action(2, 1, false), Some(DropAction::Move));
        // 離れたブロックへは移動、自分の上では何もしない
        assert_eq!(drop_action(0, 3, false), Some(DropAction::Move));
        assert_eq!(drop_action(2, 2, true), None);
    }
}
