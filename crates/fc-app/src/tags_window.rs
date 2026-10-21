//! タグとエイリアスの管理のウィンドウ（R-089・R-090・R-110）。
//!
//! 左ペインの Tags の区分の代わりに、別のウィンドウ（メニューの「タグの管理…」・⌘⇧T）で管理する。
//!
//! - 各行: つまみ（ドラッグで並べ替え）、付与のショートカット（クリックして次に押したキーを割り当てる）、
//!   タグ名、エイリアス、「一覧」（そのタグの項目をメインウィンドウに一覧）、「削除」（登録から外す）。
//! - タグ名・エイリアスの変更は「保存」（入力欄で Enter）で反映する。並べ替え・ショートカット・削除・追加は
//!   すぐ反映する。タグ名を変えても、ファイル名のタグは変わらない（登録だけが変わる）。
//! - 「選んだフォルダのタグを追加」: メインウィンドウで選んだフォルダ（無ければ表示中のフォルダ）のタグを
//!   登録し、フォルダ名（タグを除いた部分）をエイリアスにする。タグが複数あれば、どのタグに紐付けるかを
//!   このウィンドウで尋ねる。
//! - 登録の正本はメインウィンドウ（[`Workspace`]）の `registry`。変わったら行を作り直す。

use std::path::PathBuf;

use fc_core::tag::TagName;
use gpui::{
    AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder, px, size,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{KeySlot, Workspace, shortcut_label};

pub(crate) struct TagsWindow {
    workspace: WeakEntity<Workspace>,
    focus: FocusHandle,
    rows: Vec<Row>,
    new_tag: Entity<TextInput>,
    new_alias: Entity<TextInput>,
    /// ショートカットの入力待ちの行。
    capturing: Option<usize>,
    /// エイリアスを紐付けるタグの問い合わせ（タグが複数のフォルダ。先頭を尋ねている）。
    queue: Vec<(String, Vec<TagName>)>,
    message: Option<(String, bool)>,
    /// 行を作ったときの登録。変わったら作り直す。
    snapshot: Vec<TagData>,
}

/// 1つのタグの登録（タグ名・エイリアス・付与のキー）と、今の表示名（エイリアスが無いときのフォルダ名など）。
/// メインウィンドウの更新中に開くことがあるので、ウィンドウを作る前・描画の前にまとめて読んでおく
/// （更新中の Workspace を読むと GPUI が止まる）。
type TagData = (TagName, Option<String>, Option<String>, Option<String>);

struct Row {
    name: TagName,
    alias: Option<String>,
    key: Option<String>,
    /// 今の表示名（エイリアスが無いとき）。
    shown: Option<String>,
    tag_input: Entity<TextInput>,
    alias_input: Entity<TextInput>,
}

/// ドラッグ中の行（並べ替え）。
#[derive(Clone)]
struct TagDrag {
    ix: usize,
    label: SharedString,
}

impl Render for TagDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(theme.popover_bg)
            .border_1()
            .border_color(theme.selection)
            .shadow_md()
            .text_sm()
            .text_color(theme.fg)
            .child(self.label.clone())
    }
}

impl Workspace {
    /// タグの管理のウィンドウを開く（開いていれば前に出す。R-110）。
    pub(crate) fn open_tags_window(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.tags_window
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let workspace = cx.entity().downgrade();
        let folder = self.current_folder_base();
        let initial = self.tag_rows_data();
        let bounds = Bounds::centered(None, size(px(720.0), px(560.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("タグの管理".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(520.0), px(360.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let new_tag = new_input("新しいタグ（例: wk）", "", window, cx);
                    // エイリアスの既定は表示中のフォルダの名前（R-107）
                    let new_alias = new_input("エイリアス（例: 仕事）", &folder, window, cx);
                    let mut this = TagsWindow {
                        workspace: workspace.clone(),
                        focus: cx.focus_handle(),
                        rows: Vec::new(),
                        new_tag,
                        new_alias,
                        capturing: None,
                        queue: Vec::new(),
                        message: None,
                        snapshot: Vec::new(),
                    };
                    if let Some(ws) = workspace.upgrade() {
                        cx.observe_in(&ws, window, |this, _, window, cx| this.sync(window, cx))
                            .detach();
                    }
                    this.apply(initial, window, cx);
                    window.focus(&this.new_tag.read(cx).focus_handle(cx));
                    this
                })
            },
        );
        match opened {
            Ok(handle) => self.tags_window = Some(handle),
            Err(e) => self.set_message(format!("タグの管理の画面を開けません: {e}"), true, cx),
        }
    }
}

/// このウィンドウの入力欄。Enter で保存、Esc でウィンドウを閉じる。
fn new_input(
    placeholder: &'static str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<TagsWindow>,
) -> Entity<TextInput> {
    let theme = Theme::for_appearance(window.appearance());
    let input = cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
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
        |this, input, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Submit => {
                // 新しいタグの欄の Enter は追加、それ以外は保存
                if *input == this.new_tag || *input == this.new_alias {
                    this.add_new(window, cx);
                } else {
                    this.save(window, cx);
                }
            }
            TextInputEvent::Cancel => window.remove_window(),
            TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
        },
    )
    .detach();
    input
}

impl TagsWindow {
    /// 登録が変わっていたら行を作り直す（同じタグ・エイリアスの行は入力欄をそのまま使う）。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let now = ws.read(cx).tag_rows_data();
        self.apply(now, window, cx);
    }

    fn apply(&mut self, now: Vec<TagData>, window: &mut Window, cx: &mut Context<Self>) {
        if now == self.snapshot {
            return;
        }
        let mut old = std::mem::take(&mut self.rows);
        for (name, alias, key, shown) in &now {
            let reuse = old
                .iter()
                .position(|r| r.name == *name && r.alias == *alias)
                .map(|i| old.remove(i));
            let row = match reuse {
                Some(mut r) => {
                    r.key = key.clone();
                    r.shown = shown.clone();
                    r
                }
                None => Row {
                    name: name.clone(),
                    alias: alias.clone(),
                    key: key.clone(),
                    shown: shown.clone(),
                    tag_input: new_input("タグ名", name.as_str(), window, cx),
                    alias_input: new_input(
                        "エイリアス",
                        alias.as_deref().unwrap_or_default(),
                        window,
                        cx,
                    ),
                },
            };
            self.rows.push(row);
        }
        self.snapshot = now;
        self.capturing = None;
        cx.notify();
    }

    fn set_message(&mut self, text: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.message = Some((text.into(), is_error));
        cx.notify();
    }

    /// 入力欄の内容で登録を差し替える。`extra` は新しく足す行（タグ名・エイリアスの入力）。
    fn commit(&mut self, extra: Option<(String, String)>, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.workspace.upgrade() else {
            return false;
        };
        let read = |e: &Entity<TextInput>| e.read(cx).content().trim().to_owned();
        let mut raw: Vec<(Option<TagName>, String, String)> = self
            .rows
            .iter()
            .map(|r| {
                (
                    Some(r.name.clone()),
                    read(&r.tag_input),
                    read(&r.alias_input),
                )
            })
            .collect();
        if let Some((tag, alias)) = extra {
            raw.push((None, tag, alias));
        }
        let result = ws.update(cx, |ws, cx| {
            let mut rows = Vec::new();
            for (before, tag, alias) in raw {
                if tag.is_empty() {
                    continue;
                }
                let name = ws.parse_tag_input(&tag)?;
                if before.is_none() && ws.registry.tags.iter().any(|t| t.name == name) {
                    return Err(format!("タグ {name} は登録済みです"));
                }
                rows.push((before, name, Some(alias)));
            }
            let mut next = ws.registry.clone();
            next.replace_tags(&rows)?;
            ws.registry = next;
            ws.capturing = None;
            ws.save_registry(cx);
            cx.notify();
            Ok(rows.len())
        });
        match result {
            Ok(n) => {
                self.set_message(format!("タグを保存しました（{n} 件）"), false, cx);
                true
            }
            Err(e) => {
                self.set_message(e, true, cx);
                false
            }
        }
    }

    /// 「保存」: タグ名・エイリアスの変更を反映する。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 自分で変えた行も作り直すため、保存の前の状態は捨てる
        if self.commit(None, cx) {
            self.snapshot.clear();
            self.rows.clear();
            self.sync(window, cx);
        }
    }

    /// 「追加」: 新しいタグの欄の内容を登録する（ほかの行の変更も一緒に保存する）。
    fn add_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tag = self.new_tag.read(cx).content().trim().to_owned();
        let alias = self.new_alias.read(cx).content().trim().to_owned();
        if tag.is_empty() {
            return self.set_message("新しいタグの名前を入れてください", true, cx);
        }
        if self.commit(Some((tag, alias)), cx) {
            for input in [&self.new_tag, &self.new_alias] {
                input.update(cx, |i, cx| i.set_content("", 0..0, cx));
            }
            window.focus(&self.new_tag.read(cx).focus_handle(cx));
            self.snapshot.clear();
            self.rows.clear();
            self.sync(window, cx);
        }
    }

    /// 行を登録から外す（すぐ反映）。
    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if ix < ws.registry.tags.len() {
                    ws.registry.tags.remove(ix);
                    ws.capturing = None;
                    ws.save_registry(cx);
                    cx.notify();
                }
            });
        }
    }

    /// 行を並べ替える（すぐ反映）。
    fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if fc_core::registry::Registry::move_item(&mut ws.registry.tags, from, to) {
                    ws.capturing = None;
                    ws.save_registry(cx);
                    cx.notify();
                }
            });
        }
    }

    /// 「一覧」: そのタグの項目をメインウィンドウに一覧する。
    fn show_tag(&mut self, tag: TagName, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| ws.open_tag(tag, cx));
        }
    }

    fn start_capture(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.capturing = Some(ix);
        window.focus(&self.focus);
        self.set_message(
            "割り当てるキーを押してください（Esc で中止、Delete で解除）",
            false,
            cx,
        );
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.capturing.take() else {
            return;
        };
        cx.stop_propagation();
        let pressed = &event.keystroke;
        let key = match pressed.key.as_str() {
            "escape" => return self.set_message("ショートカットの変更を取り消しました", false, cx),
            "backspace" | "delete" => None,
            _ => Some(pressed.unparse()),
        };
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        match ws.update(cx, |ws, cx| ws.try_assign_key(KeySlot::TagAdd(ix), key, cx)) {
            Ok(text) => self.set_message(text, false, cx),
            Err(text) => self.set_message(text, true, cx),
        }
    }

    /// 「選んだフォルダのタグを追加」（R-090）。
    fn add_folder_tags(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let (text, is_error, queue) = ws.update(cx, |ws, cx| ws.register_folder_tags(cx));
        self.queue.extend(queue);
        self.set_message(text, is_error, cx);
    }

    /// エイリアスを紐付けるタグを選んだとき（`None` なら紐付けない）。
    fn choose_alias(&mut self, tag: Option<TagName>, cx: &mut Context<Self>) {
        if self.queue.is_empty() {
            return;
        }
        let (alias, _) = self.queue.remove(0);
        if let Some(tag) = tag
            && let Some(ws) = self.workspace.upgrade()
        {
            ws.update(cx, |ws, cx| {
                ws.registry.set_alias(&tag, Some(&alias));
                ws.save_registry(cx);
                cx.notify();
            });
            self.set_message(
                format!("「{alias}」を {tag} のエイリアスにしました"),
                false,
                cx,
            );
        }
        cx.notify();
    }
}

impl Workspace {
    /// タグの管理のウィンドウに出す登録の一覧。
    fn tag_rows_data(&self) -> Vec<TagData> {
        self.registry
            .tags
            .iter()
            .map(|t| {
                (
                    t.name.clone(),
                    t.alias.clone(),
                    t.add_key.clone(),
                    self.tag_alias(&t.name),
                )
            })
            .collect()
    }

    /// 選んだフォルダ（無ければ表示中のフォルダ）のタグを登録し、タグが1つのフォルダは名前をエイリアスにする。
    /// 結果の説明と、タグが複数でエイリアスを紐付けるタグを尋ねるフォルダ（名前・タグ）を返す（R-090）。
    pub(crate) fn register_folder_tags(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (String, bool, Vec<(String, Vec<TagName>)>) {
        let mut dirs: Vec<PathBuf> = self
            .selection_entries()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if dirs.is_empty() {
            dirs.push(self.current.clone());
        }
        let (mut added, mut aliased) = (0, 0);
        let mut untagged = Vec::new();
        let mut queue = Vec::new();
        for dir in dirs {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let Some(parsed) =
                fc_core::TaggedName::parse(&name, true).filter(|p| !p.tags.is_empty())
            else {
                untagged.push(name);
                continue;
            };
            for tag in &parsed.tags {
                if self.registry.add_tag(tag.clone()) {
                    added += 1;
                }
            }
            let alias = parsed.base.trim().to_owned();
            if alias.is_empty() {
                continue;
            }
            match parsed.tags.as_slice() {
                [only] => {
                    self.registry.set_alias(only, Some(&alias));
                    aliased += 1;
                }
                many => queue.push((alias, many.to_vec())),
            }
        }
        self.save_registry(cx);
        cx.notify();
        let mut text = format!("タグを {added} 件登録し、エイリアスを {aliased} 件付けました");
        if !untagged.is_empty() {
            text += &format!("（タグの無いフォルダ: {}）", untagged.join("、"));
        }
        (text, !untagged.is_empty() && added == 0, queue)
    }
}

impl Focusable for TagsWindow {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TagsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let field = |input: &Entity<TextInput>, width: Option<f32>| {
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .text_sm()
                .map(|d| match width {
                    Some(w) => d.w(px(w)).flex_shrink_0(),
                    None => d.flex_1().min_w_0(),
                })
                .child(input.clone())
        };
        let button = |id: (&'static str, usize), label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(primary, |d| {
                    d.bg(theme.selection).text_color(theme.selection_fg)
                })
                .when(!primary, |d| {
                    d.border_1()
                        .border_color(theme.border)
                        .bg(theme.button_bg)
                        .hover(|s| s.bg(theme.hover))
                })
                .child(label)
        };

        let mut list = div()
            .id("tags-list")
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.rows.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child("登録したタグはまだありません"),
            );
        }
        for (ix, row) in self.rows.iter().enumerate() {
            let capturing = self.capturing == Some(ix);
            let key_text = if capturing {
                "キー…".to_owned()
            } else {
                row.key
                    .as_deref()
                    .map_or_else(|| "－".to_owned(), shortcut_label)
            };
            // エイリアスが空のときは、今の表示名（フォルダ名や語彙の label）を薄く添える
            let shown = row.alias.is_none().then(|| row.shown.clone()).flatten();
            let label: SharedString = row
                .alias
                .clone()
                .unwrap_or_else(|| row.name.to_string())
                .into();
            let show = row.name.clone();
            list = list.child(
                div()
                    .id(("tag-row", ix))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .rounded_md()
                    .can_drop(|value, _, _| value.downcast_ref::<TagDrag>().is_some())
                    .drag_over::<TagDrag>(move |s, _, _, _| {
                        s.bg(theme.hover).border_t_2().border_color(theme.selection)
                    })
                    .on_drop(
                        cx.listener(move |this, d: &TagDrag, _, cx| this.reorder(d.ix, ix, cx)),
                    )
                    // つまみ: ドラッグで並べ替え
                    .child(
                        div()
                            .id(("tag-grip", ix))
                            .flex_shrink_0()
                            .px_1()
                            .text_color(theme.fg_muted)
                            .cursor_grab()
                            .child("⋮⋮")
                            .on_drag(TagDrag { ix, label }, |d, _, _, cx| cx.new(|_| d.clone())),
                    )
                    .child(
                        div()
                            .id(("tag-key", ix))
                            .flex_shrink_0()
                            .min_w(px(36.0))
                            .px_1()
                            .flex()
                            .justify_center()
                            .rounded_sm()
                            .border_1()
                            .border_color(if capturing {
                                theme.selection
                            } else {
                                theme.border
                            })
                            .text_xs()
                            .text_color(theme.fg_muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.hover))
                            .child(key_text)
                            .tooltip(crate::chrome::Tooltip::text(
                                "クリック: 付与のショートカットを変更",
                                None,
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_capture(ix, window, cx)
                            })),
                    )
                    .child(field(&row.tag_input, Some(90.0)))
                    .child(field(&row.alias_input, None))
                    .when_some(shown, |d, s| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(120.0))
                                .truncate()
                                .text_xs()
                                .text_color(theme.fg_muted)
                                .child(format!("表示: {s}")),
                        )
                    })
                    .child(button(("tag-show", ix), "一覧", false).on_click(
                        cx.listener(move |this, _, _, cx| this.show_tag(show.clone(), cx)),
                    ))
                    .child(
                        button(("tag-remove", ix), "削除", false)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(ix, cx))),
                    ),
            );
        }

        // タグが複数のフォルダのエイリアスの問い合わせ
        let choice = self.queue.first().map(|(alias, tags)| {
            let mut options = div().flex().flex_wrap().gap_1();
            for (k, tag) in tags.iter().enumerate() {
                let t = tag.clone();
                options = options.child(
                    button(("alias-choice", k), "", false)
                        .child(tag.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_alias(Some(t.clone()), cx)
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.selection)
                .child(div().text_sm().child(format!(
                    "フォルダ名「{alias}」には複数のタグがあります。どのタグのエイリアスにしますか。"
                )))
                .child(
                    options.child(
                        button(("alias-none", 0), "紐付けない", false)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_alias(None, cx))),
                    ),
                )
        });

        let header = |label: &'static str, width: Option<f32>| {
            div()
                .text_xs()
                .text_color(theme.fg_muted)
                .map(|d| match width {
                    Some(w) => d.w(px(w)).flex_shrink_0(),
                    None => d.flex_1(),
                })
                .child(label)
        };
        div()
            .id("tags-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(theme.sidebar_bg)
            .text_color(theme.fg)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pl(px(22.0))
                    .child(header("キー", Some(44.0)))
                    .child(header("タグ", Some(98.0)))
                    .child(header("エイリアス（表示名・入力に使える）", None)),
            )
            .child(list)
            .children(choice)
            .child(div().h(px(1.0)).flex_shrink_0().bg(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&self.new_tag, Some(110.0)))
                    .child(field(&self.new_alias, None))
                    .child(
                        button(("tags-add", 0), "追加", false)
                            .on_click(cx.listener(|this, _, window, cx| this.add_new(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .min_h(px(16.0))
                    .map(|d| match &self.message {
                        Some((text, true)) => d.text_color(gpui::red()).child(text.clone()),
                        Some((text, false)) => d.text_color(theme.fg_muted).child(text.clone()),
                        None => d.text_color(theme.fg_muted).child(
                            "タグは英小文字で始まる2文字（日付は y26・r08 のように3文字）。タグ名を変えても、ファイル名のタグは変わりません",
                        ),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(("tags-folder", 0), "選んだフォルダのタグを追加", false)
                            .tooltip(crate::chrome::Tooltip::text(
                                "メインウィンドウで選んだフォルダ（無ければ表示中のフォルダ）のタグを、フォルダ名をエイリアスにして追加",
                                None,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.add_folder_tags(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        button(("tags-close", 0), "閉じる（Esc）", false)
                            .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    )
                    .child(
                        button(("tags-save", 0), "保存（Enter）", true)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
