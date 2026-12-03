//! ダイアログ: 実行前の確認画面（PLAN.md §6.2）と、タグ名の入力。

use std::path::Path;

use fc_core::plan::{Plan, PlanItem};
use fc_core::validate::Severity;
use gpui::SharedString;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, hsla, prelude::FluentBuilder, px,
};

use crate::theme::Theme;
use crate::workspace::{Confirm, DIALOG_CONTEXT, Dialog, Dismiss, Workspace};

/// 確認画面に並べる件数の上限（多すぎると描画が重くなるため。件数は別に表示する）。
const MAX_PREVIEW_ROWS: usize = 300;

impl Workspace {
    pub(crate) fn render_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = match self.dialog.as_ref()? {
            Dialog::Preview(plan) => self.render_preview(plan, theme, cx).into_any_element(),
            Dialog::Settings(state) => self.render_settings(state, theme, cx).into_any_element(),
            Dialog::NewTag(form) => self.render_new_tag(form, theme, cx).into_any_element(),
        };
        Some(
            div()
                .id("dialog-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0.0, 0.0, 0.0, 0.35))
                .occlude()
                .child(
                    div()
                        .key_context(DIALOG_CONTEXT)
                        .track_focus(&self.dialog_focus)
                        .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                            this.confirm_dialog(window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                            this.close_dialog(window, cx)
                        }))
                        .w(px(680.0))
                        .max_h(gpui::relative(0.8))
                        // 設定画面はタブを替えても大きさを変えない（ボタンの位置が動かないように。R-115）
                        .when(matches!(self.dialog, Some(Dialog::Settings(_))), |d| {
                            d.h(px(600.0)).max_h(gpui::relative(0.9))
                        })
                        .flex()
                        .flex_col()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.sidebar_bg)
                        .shadow_lg()
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn render_preview(
        &self,
        plan: &Plan,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ready = plan.ready_count();
        let skipped = plan.items.len() - ready;
        let mut list = div()
            .id("preview-list")
            .flex()
            .flex_col()
            .gap_0p5()
            .overflow_y_scroll()
            .min_h_0()
            .flex_1();
        for item in plan.items.iter().take(MAX_PREVIEW_ROWS) {
            list = list.child(preview_row(item, theme));
        }
        if plan.items.len() > MAX_PREVIEW_ROWS {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.fg_muted)
                    .child(format!("…他 {} 件", plan.items.len() - MAX_PREVIEW_ROWS)),
            );
        }
        let button = |id: &'static str, label: &'static str, primary: bool, enabled: bool| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .text_sm()
                .when(primary && enabled, |d| {
                    d.bg(theme.selection).text_color(theme.selection_fg)
                })
                .when(!primary || !enabled, |d| {
                    d.border_1().border_color(theme.border)
                })
                .when(!enabled, |d| d.text_color(theme.fg_muted))
                .when(enabled, |d| d.cursor_pointer())
                .child(label)
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .child(div().text_base().child(plan.description.clone()))
            .when_some(self.preview_note.clone(), |d, note| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(gpui::red().opacity(0.5))
                        .text_xs()
                        .text_color(gpui::red())
                        .child(format!("⚠ {note}")),
                )
            })
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt_2()
                    .child(div().text_xs().text_color(theme.fg_muted).child(format!(
                        "実行 {ready} 件、スキップ {skipped} 件、変更不要 {} 件",
                        plan.unchanged
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(button("cancel", "キャンセル（Esc）", false, true).on_click(
                                cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                            ))
                            .child(button("run", "実行（Enter）", true, ready > 0).on_click(
                                cx.listener(|this, _, window, cx| this.confirm_dialog(window, cx)),
                            )),
                    ),
            )
    }

    /// 設定画面（R-026）。変更はすぐ反映し、保存する。
    fn render_settings(
        &self,
        state: &crate::search_engines::SettingsState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let a = &self.ui.appearance;
        let size = a.font_size;
        let small_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .w(px(28.0))
                .flex()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child(label)
        };
        let mut list = div()
            .id("font-list")
            .flex()
            .flex_col()
            .h(px(180.0))
            .flex_none()
            .overflow_y_scroll()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg);
        let current = a.font_family.clone();
        let choices = std::iter::once(None).chain(state.fonts.iter().map(|f| Some(f.to_string())));
        for (ix, choice) in choices.enumerate() {
            let selected = choice == current;
            let label: SharedString = choice
                .clone()
                .map_or_else(|| "システム標準".into(), SharedString::from);
            let family = choice.clone();
            list = list.child(
                div()
                    .id(("font", ix))
                    .px_2()
                    .py_0p5()
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme.selection).text_color(theme.selection_fg)
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
                    // 名前をそのフォントで表示して、見た目を選びやすくする
                    .when_some(choice, |d, f| d.font_family(f))
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_font_family(family.clone(), cx)),
                    ),
            );
        }
        use crate::search_engines::SettingsTab;
        // 外見・操作・バックアップ・エラーのタブ（R-113）。macOS のセグメンテッドコントロールの見た目にする（R-116）
        let mut tabs = div()
            .flex()
            .flex_shrink_0()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(7.0))
            .bg(theme.button_active);
        for (k, tab) in SettingsTab::ALL.into_iter().enumerate() {
            let selected = state.tab == tab;
            tabs = tabs.child(
                div()
                    .id(("settings-tab", k))
                    .min_w(px(84.0))
                    .flex()
                    .justify_center()
                    .px_3()
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .text_sm()
                    .text_color(theme.fg)
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme.popover_bg)
                            .shadow_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(theme.hover)))
                    .child(tab.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.set_settings_tab(tab, cx))),
            );
        }
        let content = match state.tab {
            SettingsTab::Appearance => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_sm().text_color(theme.fg_muted).child("フォント"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child("文字の大きさ")
                        .child(small_button("font-smaller", "−").on_click(cx.listener(
                            move |this, _, window, cx| this.set_font_size(size - 1.0, window, cx),
                        )))
                        .child(
                            div()
                                .w(px(36.0))
                                .flex()
                                .justify_center()
                                .child(format!("{size:.0}")),
                        )
                        .child(small_button("font-larger", "＋").on_click(cx.listener(
                            move |this, _, window, cx| this.set_font_size(size + 1.0, window, cx),
                        )))
                        .child(small_button("font-reset", "↺").on_click(
                            cx.listener(|this, _, window, cx| this.set_font_size(16.0, window, cx)),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.fg_muted)
                                .child("（11〜24、標準 16）"),
                        ),
                )
                .child(div().text_sm().child("ファミリー"))
                .child(list)
                .child(div().text_sm().text_color(theme.fg_muted).child("一覧"))
                .child(
                    checkbox("bold-folders", "フォルダ名を太字にする", a.bold_folders, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_bold_folders(cx))),
                )
                .child(
                    checkbox(
                        "folders-first",
                        "フォルダをファイルより上に並べる",
                        a.folders_first,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_folders_first(cx))),
                )
                .into_any_element(),
            SettingsTab::Operation => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    checkbox(
                        "confirm",
                        "移動・タグの編集などの前に確認画面を出す（スキップや警告があるときは常に出す）",
                        self.confirm_enabled(),
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_confirm(cx))),
                )
                // Git と連携する（R-136）
                .child(
                    checkbox(
                        "git-folders",
                        "Git 管理のフォルダ（.git を含むフォルダの中）も操作する（.git フォルダ自体には立ち入らない）",
                        self.git_folders_enabled(),
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_git_folders(cx))),
                )
                .child(
                    checkbox(
                        "git-sync",
                        "Git 管理のフォルダで変更したら、変えた項目だけを自動で commit し、上流のブランチへ push する",
                        self.git_sync_enabled(),
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_git_sync(cx))),
                )
                .child(self.render_search_engines(state, theme, cx))
                .into_any_element(),
            SettingsTab::Backup => self
                .render_backup_settings(&state.backup, theme, cx)
                .into_any_element(),
            SettingsTab::Errors => self
                .render_error_log(&state.errors, theme, cx)
                .into_any_element(),
        };
        // 画面に収まらないときは中を巻き取る（「閉じる」は巻き取らずに常に出す）
        let body = div()
            .id("settings-body")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(content);
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(div().flex().justify_center().child(tabs))
            .child(div().h(px(1.0)).flex_shrink_0().bg(theme.border))
            .child(body);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(body)
            .child(
                div().flex().justify_end().child(
                    div()
                        .id("settings-close")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .cursor_pointer()
                        .bg(theme.selection)
                        .text_color(theme.selection_fg)
                        .child("閉じる（Esc）")
                        .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
                ),
            )
    }

    /// Enter（入力欄の外）: 確認画面なら実行、新規タグなら追加。
    pub(crate) fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.dialog.take() {
            Some(Dialog::Preview(plan)) => {
                self.close_dialog(window, cx);
                self.execute(plan, window, cx);
            }
            Some(Dialog::NewTag(form)) => {
                self.dialog = Some(Dialog::NewTag(form));
                self.submit_new_tag(window, cx);
            }
            other => {
                self.dialog = other;
                self.close_dialog(window, cx);
            }
        }
    }
}

fn preview_row(item: &PlanItem, theme: &Theme) -> impl IntoElement {
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // 同じフォルダ内なら新しい名前だけ、移動なら「…/移動先フォルダ/新しい名前」
    let to = if item.from.parent() == item.to.parent() {
        name(&item.to)
    } else {
        format!(
            "…/{}/{}",
            item.to.parent().map(name).unwrap_or_default(),
            name(&item.to)
        )
    };
    let mut notes: Vec<(String, bool)> = Vec::new();
    if let Some(reason) = &item.skip {
        notes.push((format!("スキップ: {reason}"), true));
    }
    for issue in &item.issues {
        let label = if issue.severity == Severity::Error {
            "エラー"
        } else {
            "警告"
        };
        notes.push((
            format!("{label}: {}", issue.problem),
            issue.severity == Severity::Error,
        ));
    }
    div()
        .flex()
        .flex_col()
        .py_0p5()
        .text_sm()
        .child(
            div()
                .flex()
                .gap_2()
                .when(!item.is_ready(), |d| d.text_color(theme.fg_muted))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(280.0))
                        .truncate()
                        .child(name(&item.from)),
                )
                .child(div().flex_shrink_0().text_color(theme.fg_muted).child("→"))
                .child(div().min_w_0().truncate().child(to)),
        )
        .children(notes.into_iter().map(|(text, bad)| {
            div()
                .pl_4()
                .text_xs()
                .text_color(if bad { gpui::red() } else { gpui::yellow() })
                .child(text)
        }))
}

/// 入力画面の下の「キャンセル（Esc）」と実行のボタン（R-023）。
pub(crate) fn dialog_buttons(
    ok_label: &'static str,
    theme: &Theme,
    cx: &mut Context<Workspace>,
    on_ok: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> impl IntoElement {
    let button = |id: &'static str, label: &'static str, primary: bool| {
        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .when(primary, |d| {
                d.bg(theme.selection).text_color(theme.selection_fg)
            })
            .when(!primary, |d| d.border_1().border_color(theme.border))
            .child(label)
    };
    div()
        .flex()
        .justify_end()
        .gap_2()
        .pt_1()
        .child(
            button("dialog-cancel", "キャンセル（Esc）", false)
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))),
        )
        .child(
            button("dialog-ok", ok_label, true)
                .on_click(cx.listener(move |this, _, window, cx| on_ok(this, window, cx))),
        )
}

/// 設定画面のチェックボックス。
pub(crate) fn checkbox(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .cursor_pointer()
        .child(
            div()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(theme.border)
                .when(on, |d| d.bg(theme.selection).text_color(theme.selection_fg))
                .text_xs()
                .child(if on { "✓" } else { "" }),
        )
        .child(label.into())
}
