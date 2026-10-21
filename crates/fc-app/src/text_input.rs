//! 1行のテキスト入力欄。日本語入力（IME の変換中の文字）に対応する。
//!
//! GPUI のサンプル `examples/input.rs`（gpui 0.2.2、Apache License 2.0、Copyright Zed Industries）
//! を元に、配色の指定、Enter・Esc のイベント、内容の設定・取得を加えた。

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle,
    Window, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
        Up,
        Down,
        NextField,
        PrevField
    ]
);

const CONTEXT: &str = "TextInput";
/// 行のように扱う欄（[`TextInput::vertical_nav`]）に足す文脈名。
const VERTICAL_CONTEXT: &str = "VerticalTextInput";

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("cmd-x", Cut, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("enter", Submit, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        // Tab・⇧Tab で次・前の入力欄へ（R-108）
        KeyBinding::new("tab", NextField, ctx),
        KeyBinding::new("shift-tab", PrevField, ctx),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, ctx),
        // ↑↓は行のように扱う欄だけで受ける（検索欄などでは一覧の移動に使う。R-097）
        KeyBinding::new("up", Up, Some(VERTICAL_CONTEXT)),
        KeyBinding::new("down", Down, Some(VERTICAL_CONTEXT)),
    ]);
}

/// 入力欄から親へ知らせる出来事。
pub enum TextInputEvent {
    Submit,
    Cancel,
    /// 確定した内容が変わった（変換中の文字の変化では送らない）。
    Changed,
    /// 上下の欄へ移る（[`TextInput::vertical_nav`] のときだけ。R-097）。`column` は移った先のカーソルの
    /// 位置（文字数）。←で先頭から前の欄の末尾へ移るときは `usize::MAX`、→で末尾から次の欄の先頭へは 0。
    Vertical {
        down: bool,
        column: usize,
    },
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// 横に送った量。内容が欄より長いとき、カーソルが見えるように左へずらす（R-071）。
    scroll_x: Pixels,
    is_selecting: bool,
    /// 文字色・プレースホルダー色・カーソル色・選択範囲の色。
    pub colors: (Hsla, Hsla, Hsla, Hsla),
    /// 複数の欄をテキストエディタの行のように扱うか（↑↓と、行頭・行末での←→で隣の欄へ移る。R-097）。
    /// オフなら↑↓は親へ渡す。
    pub vertical_nav: bool,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            // Tab で移る先に入れる（R-108）
            focus_handle: cx.focus_handle().tab_stop(true),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            vertical_nav: false,
            colors: (
                gpui::black(),
                gpui::opaque_grey(0.5, 1.0),
                gpui::blue(),
                gpui::hsla(0.6, 0.8, 0.5, 0.3),
            ),
        }
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    /// 内容を差し替え、`selection` の範囲を選択した状態にする（名前変更で元の名前を全選択する等）。
    pub fn set_content(&mut self, text: &str, selection: Range<usize>, cx: &mut Context<Self>) {
        self.content = text.to_owned().into();
        self.selected_range = selection.start.min(text.len())..selection.end.min(text.len());
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        // 変換中の Enter は IME が確定に使うため、ここには届かない
        cx.emit(TextInputEvent::Submit);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    /// Tab: 画面の中の次の入力欄へ移る（描いた順。R-108）。
    fn next_field(&mut self, _: &NextField, window: &mut Window, _: &mut Context<Self>) {
        window.focus_next();
    }

    fn prev_field(&mut self, _: &PrevField, window: &mut Window, _: &mut Context<Self>) {
        window.focus_prev();
    }

    /// Tab で移る先に入れるか（ツールバーの検索欄のように、ダイアログの欄から移ってほしくない欄は外す）。
    pub fn set_tab_stop(&mut self, tab_stop: bool) {
        self.focus_handle = self.focus_handle.clone().tab_stop(tab_stop);
    }

    /// 今のカーソルの位置（先頭からの文字数）。
    fn cursor_column(&self) -> usize {
        self.content[..self.cursor_offset()].chars().count()
    }

    /// カーソルを `column` 文字目（超えていれば末尾）へ移す（上下の欄から移ってきたとき。R-097）。
    pub fn set_cursor_column(&mut self, column: usize, cx: &mut Context<Self>) {
        let offset = self
            .content
            .char_indices()
            .nth(column)
            .map_or(self.content.len(), |(i, _)| i);
        self.move_to(offset, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if !self.vertical_nav {
            return cx.propagate();
        }
        let column = self.cursor_column();
        cx.emit(TextInputEvent::Vertical {
            down: false,
            column,
        });
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if !self.vertical_nav {
            return cx.propagate();
        }
        let column = self.cursor_column();
        cx.emit(TextInputEvent::Vertical { down: true, column });
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.vertical_nav && self.selected_range == (0..0) {
            return cx.emit(TextInputEvent::Vertical {
                down: false,
                column: usize::MAX,
            });
        }
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.content.len();
        if self.vertical_nav && self.selected_range == (end..end) {
            return cx.emit(TextInputEvent::Vertical {
                down: true,
                column: 0,
            });
        }
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace('\n', " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[safe_range(&self.content, self.selected_range.clone())].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[safe_range(&self.content, self.selected_range.clone())].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        line.closest_index_for_x(position.x - bounds.left() + self.scroll_x)
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

/// 範囲を文字列の長さと文字の境界に収める。IME から壊れた範囲が来ても、文字列の切り出しでパニックしない
/// ようにするため（パニックは macOS からの呼び出しの中では捕まえられず、アプリが強制終了する）。
fn safe_range(s: &str, r: Range<usize>) -> Range<usize> {
    let floor = |mut i: usize| {
        i = i.min(s.len());
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (a, b) = (floor(r.start), floor(r.end));
    a.min(b)..a.max(b)
}

/// 変換中の文字を差し込んだ後の選択範囲。IME が渡す選択範囲は「差し込む文字列の中での UTF-16 位置」なので、
/// 差し込む文字列を基準に UTF-8 位置へ直してから、差し込み位置を足す。
/// （元のサンプルは入力欄全体を基準に換算していたため、前に日本語があると文字の途中を指し、強制終了の原因になった）
fn marked_selection(
    start: usize,
    new_text: &str,
    selected_utf16: Option<Range<usize>>,
) -> Range<usize> {
    let to_utf8 = |utf16: usize| {
        let mut count = 0;
        for (i, ch) in new_text.char_indices() {
            if count >= utf16 {
                return i;
            }
            count += ch.len_utf16();
        }
        new_text.len()
    };
    match selected_utf16 {
        Some(r) => start + to_utf8(r.start)..start + to_utf8(r.end),
        None => start + new_text.len()..start + new_text.len(),
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = safe_range(
            &self.content,
            range_utf16
                .as_ref()
                .map(|range_utf16| self.range_from_utf16(range_utf16))
                .or(self.marked_range.clone())
                .unwrap_or(self.selected_range.clone()),
        );
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.marked_range.take();
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = safe_range(
            &self.content,
            range_utf16
                .as_ref()
                .map(|range_utf16| self.range_from_utf16(range_utf16))
                .or(self.marked_range.clone())
                .unwrap_or(self.selected_range.clone()),
        );
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        self.selected_range = marked_selection(range.start, new_text, new_selected_range_utf16);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let left = bounds.left() - self.scroll_x;
        Some(Bounds::from_corners(
            point(left + last_layout.x_for_index(range.start), bounds.top()),
            point(left + last_layout.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        let utf8_index = last_layout.index_for_x(line_point.x + self.scroll_x)?;
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    /// 横に送る量（[`TextInput::scroll_x`]）。
    scroll: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let (text_color, placeholder_color, cursor_color, selection_color) = input.colors;
        let style = window.text_style();

        let (display_text, color) = if content.is_empty() {
            (input.placeholder.clone(), placeholder_color)
        } else {
            (content, text_color)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);
        let cursor_pos = line.x_for_index(cursor);
        let scroll = scroll_for(input.scroll_x, cursor_pos, line.width, bounds.size.width);
        let left = bounds.left() - scroll;
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(left + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    cursor_color,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(left + line.x_for_index(selected_range.start), bounds.top()),
                        point(left + line.x_for_index(selected_range.end), bounds.bottom()),
                    ),
                    selection_color,
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            scroll,
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let Some(line) = prepaint.line.take() else {
            return;
        };
        let scroll = prepaint.scroll;
        // 横に送ったとき、欄の外にはみ出した文字は描かない
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            // 描画の失敗は表示が欠けるだけなので無視する
            let origin = point(bounds.left() - scroll, bounds.top());
            let _ = line.paint(origin, window.line_height(), window, cx);
            if focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w_full()
            .key_context(if self.vertical_nav {
                concat!("TextInput", " ", "VerticalTextInput")
            } else {
                CONTEXT
            })
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::next_field))
            .on_action(cx.listener(Self::prev_field))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

/// 横に送る量。内容が欄に収まれば 0。収まらなければ、前の量からなるべく動かさずに、カーソルが欄の中に
/// 見えるようにする（右端には カーソルの幅の分だけ余白を取る）。
fn scroll_for(previous: Pixels, cursor: Pixels, line_width: Pixels, width: Pixels) -> Pixels {
    let margin = px(2.);
    if line_width + margin <= width {
        return px(0.);
    }
    let mut scroll = previous;
    if cursor - scroll > width - margin {
        scroll = cursor - width + margin;
    }
    if cursor < scroll {
        scroll = cursor;
    }
    scroll.min(line_width + margin - width).max(px(0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_to_keep_cursor_visible() {
        // 収まるなら送らない
        assert_eq!(scroll_for(px(30.), px(50.), px(80.), px(100.)), px(0.));
        // 右端を越えたカーソルが見えるだけ送る
        assert_eq!(scroll_for(px(0.), px(250.), px(300.), px(100.)), px(152.));
        // 見えている間は動かさない
        assert_eq!(scroll_for(px(152.), px(200.), px(300.), px(100.)), px(152.));
        // 左端より前に戻ったら、カーソルの位置まで戻す
        assert_eq!(scroll_for(px(152.), px(40.), px(300.), px(100.)), px(40.));
        // 末尾より先には送らない（文字を消して短くなったとき）
        assert_eq!(scroll_for(px(250.), px(120.), px(150.), px(100.)), px(52.));
    }

    #[test]
    fn marked_selection_is_relative_to_inserted_text() {
        // 「abあ」の後ろに変換中の「いう」を差し込み、IME が「い」の後ろ（UTF-16 で 1）を選択位置として渡す
        let content = "abあいう";
        let start = "abあ".len(); // 5
        let sel = marked_selection(start, "いう", Some(1..1));
        assert_eq!(sel, start + 3..start + 3);
        assert!(content.is_char_boundary(sel.start));
        assert_eq!(marked_selection(start, "いう", None), start + 6..start + 6);
        // 範囲が文字列より長くても末尾に収まる
        assert_eq!(marked_selection(0, "a", Some(0..9)), 0..1);
    }

    #[test]
    fn safe_range_clamps_to_char_boundaries() {
        let s = "abあい"; // あ: 2..5、い: 5..8
        assert_eq!(safe_range(s, 3..6), 2..5);
        assert_eq!(safe_range(s, 6..100), 5..8);
        // 逆向きの範囲（IME から来うる）も正しい向きにする
        assert_eq!(safe_range(s, Range { start: 7, end: 1 }), 1..5);
        assert_eq!(safe_range("", 3..4), 0..0);
    }
}
