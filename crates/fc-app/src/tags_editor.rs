//! タグとエイリアスの管理（R-088〜R-090）。
//!
//! - 左ペインの見出し「Tags」をクリックすると、登録済みのタグとエイリアスの一覧を出し、それぞれ編集・削除し、
//!   新しいタグとエイリアスを足せる。「保存」（Enter）でまとめて反映する（`sidebar.toml`）。タグ名を変えても
//!   ファイル名のタグは変わらない（登録だけが変わる）。
//! - 見出しの「＋」は「右ペインで選んだフォルダのタグを追加」。フォルダのタグを登録し、フォルダ名（タグを
//!   除いた部分）をエイリアスにする。タグが複数あれば、どのタグに紐付けるかを尋ねる。
//! - エイリアスはタグの表示名になり、入力にも使える。表示名は、登録したエイリアス → タグが1つだけの
//!   フォルダの名前 → 語彙の label の順に決める。

use std::path::PathBuf;

use fc_core::tag::TagName;
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{Dialog, Workspace};

/// タグの管理の画面の状態。
pub(crate) struct TagsEditor {
    rows: Vec<TagRow>,
    new_tag: Entity<TextInput>,
    new_alias: Entity<TextInput>,
    error: Option<String>,
}

struct TagRow {
    /// 変更前のタグ名（この画面で足した行なら `None`）。
    before: Option<TagName>,
    tag: Entity<TextInput>,
    alias: Entity<TextInput>,
}

/// 右クリックの「タグを追加 ▸ 新規タグ…」の入力（R-102）。
pub(crate) struct NewTagForm {
    tag: Entity<TextInput>,
    alias: Entity<TextInput>,
    error: Option<String>,
}

/// タグが複数のフォルダのエイリアスを、どのタグに紐付けるかの問い合わせ（R-090）。
pub(crate) struct AliasChoice {
    /// エイリアスにする名前（フォルダ名）と、選べるタグ。
    alias: String,
    tags: Vec<TagName>,
    /// まだ尋ねていないフォルダ。
    queue: Vec<(String, Vec<TagName>)>,
}

impl Workspace {
    /// タグの表示名（エイリアス）。登録したエイリアス → タグが1つだけのフォルダの名前 → 語彙の label。
    pub(crate) fn tag_alias(&self, tag: &TagName) -> Option<String> {
        self.registry
            .alias_of(tag)
            .map(str::to_owned)
            .or_else(|| self.aliases.label(tag).map(str::to_owned))
            .or_else(|| self.vocab.get(tag).and_then(|i| i.label.clone()))
    }

    fn tags_input(
        &mut self,
        placeholder: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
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
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    if matches!(this.dialog, Some(Dialog::NewTag(_))) {
                        this.submit_new_tag(window, cx)
                    } else {
                        this.save_tags(window, cx)
                    }
                }
                TextInputEvent::Cancel => this.close_dialog(window, cx),
                TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
            },
        )
        .detach();
        input
    }

    /// 左ペインの見出し「Tags」のクリック: タグの管理の画面を開く（R-089）。
    pub(crate) fn open_tags_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let entries: Vec<(TagName, String)> = self
            .registry
            .tags
            .iter()
            .map(|t| (t.name.clone(), t.alias.clone().unwrap_or_default()))
            .collect();
        let mut rows = Vec::new();
        for (name, alias) in entries {
            let tag = self.tags_input("タグ名", name.as_str(), window, cx);
            let alias = self.tags_input("エイリアス", &alias, window, cx);
            rows.push(TagRow {
                before: Some(name),
                tag,
                alias,
            });
        }
        let new_tag = self.tags_input("新しいタグ（例: wk）", "", window, cx);
        let new_alias = self.tags_input("エイリアス（例: 仕事）", "", window, cx);
        window.focus(&new_tag.read(cx).focus_handle(cx));
        self.dialog = Some(Dialog::Tags(Box::new(TagsEditor {
            rows,
            new_tag,
            new_alias,
            error: None,
        })));
        cx.notify();
    }

    fn tags_editor_mut(&mut self) -> Option<&mut TagsEditor> {
        match &mut self.dialog {
            Some(Dialog::Tags(e)) => Some(e),
            _ => None,
        }
    }

    /// 新しいタグの欄の内容を一覧の行に足す（保存は「保存」で）。
    fn add_tag_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tags_editor_mut() else {
            return;
        };
        let tag_text = editor.new_tag.read(cx).content().trim().to_owned();
        let alias_text = editor.new_alias.read(cx).content().trim().to_owned();
        if tag_text.is_empty() {
            editor.error = Some("新しいタグの名前を入れてください".into());
            return cx.notify();
        }
        let (new_tag, new_alias) = (editor.new_tag.clone(), editor.new_alias.clone());
        for input in [&new_tag, &new_alias] {
            input.update(cx, |i, cx| i.set_content("", 0..0, cx));
        }
        let tag = self.tags_input("タグ名", &tag_text, window, cx);
        let alias = self.tags_input("エイリアス", &alias_text, window, cx);
        if let Some(editor) = self.tags_editor_mut() {
            editor.rows.push(TagRow {
                before: None,
                tag,
                alias,
            });
            editor.error = None;
        }
        window.focus(&new_tag.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn remove_tag_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.tags_editor_mut()
            && ix < editor.rows.len()
        {
            editor.rows.remove(ix);
            cx.notify();
        }
    }

    /// 入力をタグ名にする（語彙・フォルダ名・エイリアスの別名も可）。
    fn parse_tag_input(&self, text: &str) -> Result<TagName, String> {
        let text = text.trim();
        self.vocab
            .resolve_input(text)
            .or_else(|| self.registry.tag_for_alias(text))
            .or_else(|| self.aliases.tag_for(text))
            .ok_or_else(|| {
                let reason = TagName::new(text).err().map(|e| e.to_string());
                format!("タグ {text:?} は使えません: {}", reason.unwrap_or_default())
            })
    }

    /// 「保存」: 一覧の内容で登録を差し替える（R-089）。新しいタグの欄に入力が残っていれば、それも足す。
    pub(crate) fn save_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Tags(editor)) = &self.dialog else {
            return;
        };
        let read = |e: &Entity<TextInput>| e.read(cx).content().trim().to_owned();
        let mut raw: Vec<(Option<TagName>, String, String)> = editor
            .rows
            .iter()
            .map(|r| (r.before.clone(), read(&r.tag), read(&r.alias)))
            .collect();
        let pending = read(&editor.new_tag);
        if !pending.is_empty() {
            raw.push((None, pending, read(&editor.new_alias)));
        }
        let mut rows = Vec::new();
        for (before, tag, alias) in raw {
            if tag.is_empty() {
                continue;
            }
            match self.parse_tag_input(&tag) {
                Ok(name) => rows.push((before, name, Some(alias))),
                Err(e) => return self.tags_error(e, cx),
            }
        }
        let mut next = self.registry.clone();
        if let Err(e) = next.replace_tags(&rows) {
            return self.tags_error(e, cx);
        }
        self.registry = next;
        // ショートカットの入力待ちは行の番号で覚えているので取り消す
        self.capturing = None;
        self.save_registry(cx);
        self.close_dialog(window, cx);
        self.set_message(
            format!("タグを保存しました（{} 件）", rows.len()),
            false,
            cx,
        );
    }

    fn tags_error(&mut self, e: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.tags_editor_mut() {
            editor.error = Some(e);
            cx.notify();
        }
    }

    pub(crate) fn render_tags_editor(
        &self,
        editor: &TagsEditor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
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
        let small = |id: (&'static str, usize), label: &'static str| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(theme.button_bg)
                .text_xs()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child(label)
        };
        let mut list = div()
            .id("tags-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(320.0))
            .overflow_y_scroll();
        if editor.rows.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child("登録したタグはまだありません"),
            );
        }
        for (ix, row) in editor.rows.iter().enumerate() {
            // エイリアスが空のときは、今の表示名（フォルダ名や語彙の label）を薄く添える
            let shown = row
                .before
                .as_ref()
                .filter(|_| row.alias.read(cx).content().trim().is_empty())
                .and_then(|t| self.tag_alias(t));
            list =
                list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field(&row.tag, Some(110.0)))
                        .child(field(&row.alias, None))
                        .when_some(shown, |d, s| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(140.0))
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.fg_muted)
                                    .child(format!("表示: {s}")),
                            )
                        })
                        .child(small(("tags-remove", ix), "削除").on_click(
                            cx.listener(move |this, _, _, cx| this.remove_tag_row(ix, cx)),
                        )),
                );
        }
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
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_base().child("Tags（タグとエイリアス）"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(header("タグ", Some(126.0)))
                    .child(header("エイリアス（表示名・入力に使える）", None)),
            )
            .child(list)
            .child(div().h(px(1.0)).bg(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&editor.new_tag, Some(110.0)))
                    .child(field(&editor.new_alias, None))
                    .child(
                        small(("tags-add", 0), "追加")
                            .on_click(cx.listener(|this, _, window, cx| this.add_tag_row(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .when_some(editor.error.clone(), |d, e| d.text_color(gpui::red()).child(e))
                    .when(editor.error.is_none(), |d| {
                        d.text_color(theme.fg_muted).child(
                            "タグは英小文字で始まる2文字（日付は y26・r08 のように3文字）。タグ名を変えても、ファイル名のタグは変わりません",
                        )
                    }),
            )
            .child(crate::dialog::dialog_buttons(
                "保存（Enter）",
                &theme,
                cx,
                |this, window, cx| this.save_tags(window, cx),
            ))
    }

    // ---- 右クリックの新規タグ（R-102） ----

    /// 「タグを追加 ▸ 新規タグ…」: タグ名とエイリアスを尋ねる。
    pub(crate) fn open_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.selected_paths().is_empty() {
            return;
        }
        let tag = self.tags_input("新しいタグ（例: wk）", "", window, cx);
        let alias = self.tags_input("エイリアス（例: 仕事。空でもよい）", "", window, cx);
        window.focus(&tag.read(cx).focus_handle(cx));
        self.dialog = Some(Dialog::NewTag(Box::new(NewTagForm {
            tag,
            alias,
            error: None,
        })));
        cx.notify();
    }

    /// 新規タグを登録し（登録済みならそのまま）、選択項目に付ける（確認画面・取り消しはほかのタグの付与と同じ）。
    pub(crate) fn submit_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::NewTag(form)) = &self.dialog else {
            return;
        };
        let tag_text = form.tag.read(cx).content().trim().to_owned();
        let alias = form.alias.read(cx).content().trim().to_owned();
        let set_error = |this: &mut Self, e: String, cx: &mut Context<Self>| {
            if let Some(Dialog::NewTag(form)) = &mut this.dialog {
                form.error = Some(e);
                cx.notify();
            }
        };
        if tag_text.is_empty() {
            return set_error(self, "タグの名前を入れてください".into(), cx);
        }
        let name = match self.parse_tag_input(&tag_text) {
            Ok(name) => name,
            Err(e) => return set_error(self, e, cx),
        };
        if !self.registry.tags.iter().any(|t| t.name == name) {
            let mut rows: Vec<(Option<TagName>, TagName, Option<String>)> = self
                .registry
                .tags
                .iter()
                .map(|t| (Some(t.name.clone()), t.name.clone(), t.alias.clone()))
                .collect();
            rows.push((None, name.clone(), Some(alias)));
            let mut next = self.registry.clone();
            if let Err(e) = next.replace_tags(&rows) {
                return set_error(self, e, cx);
            }
            self.registry = next;
            self.capturing = None;
            self.save_registry(cx);
        }
        self.close_dialog(window, cx);
        self.add_tags(vec![name], window, cx);
    }

    pub(crate) fn render_new_tag(
        &self,
        form: &NewTagForm,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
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
        let count = self.selected_paths().len();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_base().child(format!("新規タグを追加（{count} 項目）")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&form.tag, Some(140.0)))
                    .child(field(&form.alias, None)),
            )
            .child(
                div()
                    .text_xs()
                    .when_some(form.error.clone(), |d, e| d.text_color(gpui::red()).child(e))
                    .when(form.error.is_none(), |d| {
                        d.text_color(theme.fg_muted).child(
                            "タグを Tags に登録してから、選んだ項目に付けます。登録済みのタグやエイリアスを入れると、そのタグを付けます",
                        )
                    }),
            )
            .child(crate::dialog::dialog_buttons(
                "追加（Enter）",
                &theme,
                cx,
                |this, window, cx| this.submit_new_tag(window, cx),
            ))
    }

    // ---- 右ペインで選んだフォルダのタグを追加（R-090） ----

    /// 右ペインで選んだフォルダ（無ければ表示中のフォルダ）のタグを登録し、フォルダ名をエイリアスにする。
    /// タグが複数のフォルダは、どのタグに紐付けるかを順に尋ねる。
    pub(crate) fn add_folder_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let mut dirs: Vec<PathBuf> = self
            .selection_entries()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if dirs.is_empty() {
            dirs.push(self.current.clone());
        }
        let mut added = 0;
        let mut aliased = 0;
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
        let mut text = format!("タグを {added} 件登録し、エイリアスを {aliased} 件付けました");
        if !untagged.is_empty() {
            text += &format!("（タグの無いフォルダ: {}）", untagged.join("、"));
        }
        self.set_message(text, !untagged.is_empty() && added == 0, cx);
        self.ask_next_alias(queue, window, cx);
    }

    /// タグが複数のフォルダのエイリアスを、どのタグに紐付けるか尋ねる（残りが無ければ何もしない）。
    fn ask_next_alias(
        &mut self,
        mut queue: Vec<(String, Vec<TagName>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if queue.is_empty() {
            return;
        }
        let (alias, tags) = queue.remove(0);
        self.dialog = Some(Dialog::AliasChoice(Box::new(AliasChoice {
            alias,
            tags,
            queue,
        })));
        window.focus(&self.dialog_focus);
        cx.notify();
    }

    /// エイリアスを紐付けるタグを選んだとき（`None` なら紐付けない）。
    pub(crate) fn choose_alias(
        &mut self,
        tag: Option<TagName>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Dialog::AliasChoice(choice)) = self.dialog.take() else {
            return;
        };
        if let Some(tag) = tag {
            self.registry.set_alias(&tag, Some(&choice.alias));
            self.save_registry(cx);
            self.set_message(
                format!("「{}」を {tag} のエイリアスにしました", choice.alias),
                false,
                cx,
            );
        }
        self.close_dialog(window, cx);
        self.ask_next_alias(choice.queue, window, cx);
    }

    pub(crate) fn render_alias_choice(
        &self,
        choice: &AliasChoice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
        let mut options = div().flex().flex_col().gap_1();
        for (k, tag) in choice.tags.iter().enumerate() {
            let current = self
                .registry
                .alias_of(tag)
                .map(|a| format!("（今のエイリアス: {a}）"))
                .unwrap_or_default();
            let t = tag.clone();
            options = options.child(
                div()
                    .id(("alias-choice", k))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .text_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tag.to_string()),
                    )
                    .child(div().text_xs().text_color(theme.fg_muted).child(current))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_alias(Some(t.clone()), window, cx)
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_base().child("エイリアスを紐付けるタグ"))
            .child(div().text_sm().child(format!(
                "フォルダ名「{}」には複数のタグがあります。どのタグのエイリアスにしますか。",
                choice.alias
            )))
            .child(options)
            .child(
                div().flex().justify_end().child(
                    div()
                        .id("alias-none")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .text_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .child("紐付けない（Esc）")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.choose_alias(None, window, cx)),
                        ),
                ),
            )
    }
}
