//! 名前で検索するときの検索エンジン（R-069）。
//!
//! 設定画面で、検索エンジン（名前と URL の型。`%s` に検索語が入る）を登録・変更・削除し、既定のものを選ぶ。
//! 右クリックの「名前で検索」と、名前の変更画面のプレビューの虫眼鏡（R-067）は、既定の検索エンジンを使う。
//! 登録は `ui-state.toml` に保存する（[`crate::ui_state::SearchEngines`]）。

use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{Dialog, Workspace};

/// 設定画面の状態。
pub(crate) struct SettingsState {
    /// システムに入っているフォントファミリー。
    pub fonts: Vec<SharedString>,
    /// 検索エンジンの登録欄（名前と URL の型）。
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    /// 登録できなかった理由。
    error: Option<String>,
    /// 表示中のタブ（R-113）。
    pub tab: SettingsTab,
    /// バックアップの追加欄（R-114）。
    pub backup: crate::backup_view::BackupForm,
    /// エラーの記録（「エラー」のタブを開いたときに読む。R-112）。
    pub errors: Vec<fc_core::errlog::LogEntry>,
}

/// 設定画面のタブ（R-113）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Appearance,
    Operation,
    Backup,
    Errors,
}

impl SettingsTab {
    pub const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Operation,
        Self::Backup,
        Self::Errors,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外見",
            Self::Operation => "操作",
            Self::Backup => "バックアップ",
            Self::Errors => "エラー",
        }
    }
}

impl Workspace {
    pub(crate) fn new_settings_state(
        &mut self,
        fonts: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingsState {
        let name = self.engine_input("名前（例: Bing）", window, cx);
        let url = self.engine_input("URL（例: https://www.bing.com/search?q=%s）", window, cx);
        let backup = self.new_backup_form(window, cx);
        SettingsState {
            fonts,
            name,
            url,
            error: None,
            tab: SettingsTab::Appearance,
            backup,
            errors: Vec::new(),
        }
    }

    fn engine_input(
        &mut self,
        placeholder: &'static str,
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
            input
        });
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.add_engine(cx),
                TextInputEvent::Cancel => this.close_dialog(window, cx),
                TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
            },
        )
        .detach();
        input
    }

    pub(crate) fn settings_state_mut(&mut self) -> Option<&mut SettingsState> {
        match &mut self.dialog {
            Some(Dialog::Settings(s)) => Some(s),
            _ => None,
        }
    }

    /// 設定画面のタブを切り替える（R-113）。「エラー」を開いたら記録を読み直す。
    pub(crate) fn set_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if let Some(state) = self.settings_state_mut() {
            state.tab = tab;
            cx.notify();
        }
        if tab == SettingsTab::Errors {
            self.load_errors(cx);
        }
    }

    /// 登録欄の検索エンジンを登録する。同じ名前があれば URL を置き換える。
    fn add_engine(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.settings_state_mut() else {
            return;
        };
        let name = state.name.read(cx).content().trim().to_owned();
        let url = state.url.read(cx).content().trim().to_owned();
        let check = if name.is_empty() {
            Err("名前を入れてください")
        } else {
            fc_mac::finder_ext::check_search_template(&url)
        };
        if let Err(e) = check {
            state.error = Some(e.to_owned());
            return cx.notify();
        }
        state.error = None;
        for input in [state.name.clone(), state.url.clone()] {
            input.update(cx, |i, cx| i.set_content("", 0..0, cx));
        }
        self.ui.search.upsert(&name, &url);
        self.save_ui();
        cx.notify();
    }

    /// 登録済みの検索エンジンを登録欄に写す（URL を直して、同じ名前で登録し直す）。
    fn edit_engine(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.ui.search.engines.get(ix).cloned() else {
            return;
        };
        let Some(state) = self.settings_state_mut() else {
            return;
        };
        state.error = None;
        let (name, url) = (state.name.clone(), state.url.clone());
        name.update(cx, |i, cx| {
            i.set_content(&engine.name, engine.name.len()..engine.name.len(), cx)
        });
        url.update(cx, |i, cx| {
            i.set_content(&engine.url, engine.url.len()..engine.url.len(), cx)
        });
        window.focus(&url.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn remove_engine(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(name) = self.ui.search.engines.get(ix).map(|e| e.name.clone()) {
            self.ui.search.remove(&name);
            self.save_ui();
            cx.notify();
        }
    }

    fn set_default_engine(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(name) = self.ui.search.engines.get(ix).map(|e| e.name.clone()) {
            self.ui.search.default = name;
            self.save_ui();
            cx.notify();
        }
    }

    /// 既定の検索エンジンの名前（メニューや吹き出しに出す）。
    pub(crate) fn search_engine_name(&self) -> String {
        self.ui.search.current().name
    }

    /// 既定の検索エンジンで検索する（ブラウザで開く）。
    pub(crate) fn open_search(&mut self, term: &str, cx: &mut Context<Self>) -> bool {
        let url = fc_mac::finder_ext::search_url(&self.ui.search.current().url, term);
        match fc_mac::open_url(&url) {
            Ok(()) => true,
            Err(e) => {
                self.set_message(format!("ブラウザを開けません: {e}"), true, cx);
                false
            }
        }
    }

    pub(crate) fn render_search_engines(
        &self,
        state: &SettingsState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
        let search = &self.ui.search;
        let current = search.current().name;
        let can_remove = search.engines.len() > 1;
        let small = |id: (&'static str, usize), label: &'static str| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_2()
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
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg);
        for (ix, engine) in search.engines.iter().enumerate() {
            let on = engine.name == current;
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .child(
                        // 既定にする（丸の印）
                        div()
                            .id(("engine-default", ix))
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(14.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if on { theme.selection } else { theme.border })
                                    .when(on, |d| d.border_4()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(110.0))
                                    .truncate()
                                    .when(on, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                    .child(engine.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.fg_muted)
                                    .child(engine.url.clone()),
                            )
                            .tooltip(crate::chrome::Tooltip::text("クリックで既定にする", None))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.set_default_engine(ix, cx)),
                            ),
                    )
                    .child(small(("engine-edit", ix), "編集").on_click(
                        cx.listener(move |this, _, window, cx| this.edit_engine(ix, window, cx)),
                    ))
                    .when(can_remove, |d| {
                        d.child(small(("engine-remove", ix), "削除").on_click(
                            cx.listener(move |this, _, _, cx| this.remove_engine(ix, cx)),
                        ))
                    }),
            );
        }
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
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().text_color(theme.fg_muted).child(
                "検索エンジン（右クリックの「名前で検索」と、名前の変更画面の虫眼鏡で使う）",
            ))
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&state.name, Some(130.0)))
                    .child(field(&state.url, None))
                    .child(
                        div()
                            .id("engine-add")
                            .flex_shrink_0()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .cursor_pointer()
                            .bg(theme.selection)
                            .text_color(theme.selection_fg)
                            .child("登録")
                            .on_click(cx.listener(|this, _, _, cx| this.add_engine(cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(if state.error.is_some() {
                        gpui::red()
                    } else {
                        theme.fg_muted
                    })
                    .child(state.error.clone().unwrap_or_else(|| {
                        "URL の %s の位置に検索語が入ります。同じ名前で登録すると URL を置き換えます（「編集」で登録欄に写せます）".to_owned()
                    })),
            )
    }
}
