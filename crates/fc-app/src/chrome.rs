//! Finder と同じ見た目の部品（R-048）: ツールバーのボタン、マウスを載せると出るバルーン、
//! 列名をドラッグしているときの表示（R-050）。

use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, prelude::FluentBuilder, px, svg,
};

use crate::theme::Theme;
use crate::ui_state::Col;

/// マウスを載せたときのバルーン: 機能の名前と、あればショートカット。
pub(crate) struct Tooltip {
    title: SharedString,
    shortcut: Option<SharedString>,
}

impl Tooltip {
    /// `tooltip()` に渡す関数を作る。
    pub(crate) fn text(
        title: impl Into<SharedString>,
        shortcut: Option<&'static str>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let title = title.into();
        move |_, cx| {
            let title = title.clone();
            cx.new(|_| Tooltip {
                title,
                shortcut: shortcut.map(SharedString::from),
            })
            .into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        // バルーンはカーソルの少し下に出す
        div().pt(px(18.0)).pl(px(8.0)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover_bg)
                .shadow_md()
                .text_xs()
                .text_color(theme.fg)
                .child(self.title.clone())
                .when_some(self.shortcut.clone(), |d, k| {
                    d.child(div().text_color(theme.fg_muted).child(k))
                }),
        )
    }
}

/// ドラッグ中の列（R-050）。
#[derive(Clone, Copy)]
pub(crate) struct ColumnDrag(pub Col);

impl Render for ColumnDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        div()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .bg(theme.popover_bg)
            .border_1()
            .border_color(theme.selection)
            .shadow_md()
            .text_xs()
            .text_color(theme.fg)
            .child(self.0.label())
    }
}

/// ツールバーのアイコン（SVG。色は文字色で付ける）。
pub(crate) fn toolbar_icon(path: &'static str, color: gpui::Hsla) -> impl IntoElement {
    svg().path(path).size(px(17.0)).text_color(color)
}

/// 大きさを指定したアイコン（ピクセル）。
pub(crate) fn toolbar_icon_sized(
    path: &'static str,
    color: gpui::Hsla,
    size: f32,
) -> impl IntoElement {
    svg().path(path).size(px(size)).text_color(color)
}
