//! タグの表示名（エイリアス）と、右クリックの新規タグの入力（R-089・R-102）。タグとエイリアスの管理は
//! 別のウィンドウ（[`crate::tags_window`]。R-110）。
//!
//! - エイリアスはタグの表示名になり、入力にも使える。表示名は、登録したエイリアス → タグが1つだけの
//!   フォルダの名前 → 語彙の label の順に決める。

use fc_core::tag::TagName;
use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{Dialog, Workspace};

/// 右クリックの「タグを追加 ▸ 新規タグ…」の入力（R-102）。
pub(crate) struct NewTagForm {
    tag: Entity<TextInput>,
    alias: Entity<TextInput>,
    error: Option<String>,
}

impl Workspace {
    /// タグの表示名（エイリアス）。登録したエイリアス → タグが1つだけのフォルダの名前 → 語彙の label。
    pub(crate) fn tag_alias(&self, tag: &TagName) -> Option<String> {
        self.registry
            .alias_of(tag)
            .map(str::to_owned)
            .or_else(|| self.aliases.label(tag).map(str::to_owned))
            .or_else(|| self.vocab.get(tag).and_then(|i| i.label.clone()))
            // バックアップ先の印（R-114）
            .or_else(|| tag.is_backup().then(|| "バックアップ先".to_owned()))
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
                TextInputEvent::Submit => this.submit_new_tag(window, cx),
                TextInputEvent::Cancel => this.close_dialog(window, cx),
                TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
            },
        )
        .detach();
        input
    }

    /// 新規タグのエイリアスの既定（R-107・R-122）: 選んだフォルダの名前（複数なら最も上の階層の物）、
    /// フォルダを選んでいなければ表示中のフォルダの名前。タグは除く。
    pub(crate) fn current_folder_base(&self) -> String {
        let folder = self
            .selection_entries()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .min_by_key(|p| p.components().count())
            .unwrap_or_else(|| self.current.clone());
        let Some(name) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return String::new();
        };
        fc_core::TaggedName::parse(&name, true)
            .map(|t| t.base.to_string())
            .unwrap_or(name)
    }

    /// 入力をタグ名にする（語彙・フォルダ名・エイリアスの別名も可）。
    pub(crate) fn parse_tag_input(&self, text: &str) -> Result<TagName, String> {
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

    // ---- 右クリックの新規タグ（R-102） ----

    /// 「タグを追加 ▸ 新規タグ…」: タグ名とエイリアスを尋ねる。
    pub(crate) fn open_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.selected_paths().is_empty() {
            return;
        }
        let tag = self.tags_input("新しいタグ（例: wk）", "", window, cx);
        // エイリアスの既定は表示中のフォルダの名前（タグを除く。R-107）
        let folder = self.current_folder_base();
        let alias = self.tags_input("エイリアス（例: 仕事。空でもよい）", &folder, window, cx);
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
        // 既存のタグ・エイリアスと矛盾しないか（R-124）
        if let Err(e) = self.check_new_tag(&name, &alias) {
            return set_error(self, e, cx);
        }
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
        // 左ペインのフォルダのメニューから開いたときは、そのフォルダに付ける（R-123）
        let subject = self.menu_subject.take();
        self.close_dialog(window, cx);
        self.menu_subject = subject;
        self.add_tags(vec![name], window, cx);
        self.menu_subject = None;
    }

    /// 新しいタグとエイリアスが、既存のタグ・エイリアスと矛盾しないか（R-124）。
    /// エイリアスがほかのタグの表示名・タグ名と同じ、または登録済みのタグに別のエイリアスを付けようとしているとき。
    pub(crate) fn check_new_tag(&self, name: &TagName, alias: &str) -> Result<(), String> {
        let alias = alias.trim();
        if alias.is_empty() {
            return Ok(());
        }
        for t in self.registry.tags.iter().filter(|t| t.name != *name) {
            if self.tag_alias(&t.name).as_deref() == Some(alias) {
                return Err(format!(
                    "エイリアス「{alias}」は、タグ {} の表示名に使われています",
                    t.name
                ));
            }
            if t.name.as_str() == alias {
                return Err(format!(
                    "エイリアス「{alias}」は、登録済みのタグ名と同じです"
                ));
            }
        }
        if self.registry.tags.iter().any(|t| t.name == *name)
            && let Some(current) = self.tag_alias(name)
            && current != alias
        {
            return Err(format!(
                "タグ {name} は登録済みで、表示名は「{current}」です（変えるときはタグの管理で）"
            ));
        }
        Ok(())
    }

    /// `tag` を `targets` に付けたとき、そのタグの表示名とフォルダ名が食い違うようになるフォルダ（R-124）。
    /// タグの無いフォルダに付けると、そのフォルダの名前がタグの別名の候補になるため。
    pub(crate) fn alias_conflicts(
        &self,
        tag: &TagName,
        targets: &[std::path::PathBuf],
    ) -> Vec<String> {
        let shown = self.tag_alias(tag);
        let mut out = Vec::new();
        for dir in targets.iter().filter(|p| p.is_dir()) {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(parsed) = fc_core::TaggedName::parse(name, true) else {
                continue;
            };
            let inherited = dir
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .and_then(|n| fc_core::TaggedName::parse(n, true))
                .is_some_and(|p| p.tags.contains(tag));
            let base = parsed.base.trim();
            if !parsed.tags.is_empty() || inherited || base.is_empty() || tag.is_backup() {
                continue;
            }
            match &shown {
                Some(a) if a != base => out.push(format!(
                    "フォルダ「{base}」に {tag} を付けると、表示名「{a}」とフォルダ名が食い違います"
                )),
                _ => {}
            }
        }
        out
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
}
