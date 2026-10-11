//! 右ペインの右クリックメニュー（R-006）。
//!
//! Finder の標準的なコマンド（開く、このアプリケーションで開く、コピー、ゴミ箱に入れる）と、
//! finder_extension の機能（名前をコピー、パスをコピー、名前で検索）を、選択中の複数項目に実行する。
//! フォルダを選んでいるときは、自動タグのオン・オフと付け直しも出す（R-010）。

use std::path::PathBuf;

use fc_mac::AppInfo;
use fc_mac::finder_ext;
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    prelude::FluentBuilder, px,
};

use crate::theme::Theme;
use crate::workspace::{StartRename, Trash, Workspace};

pub(crate) struct ContextMenu {
    /// 開いた位置（ウィンドウ座標）。
    pub position: Point<Pixels>,
    pub page: MenuPage,
}

pub(crate) enum MenuPage {
    Main,
    /// 「このアプリケーションで開く」のアプリ一覧。
    OpenWith(Vec<AppInfo>),
}

impl Workspace {
    /// 行を右クリックしたとき。選択外の行なら、その行だけを選択してから開く（Finder と同じ）。
    pub(crate) fn open_context_menu(
        &mut self,
        ix: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        window.focus(&self.focus);
        if !self.tree.is_selected(ix) {
            self.tree.click(ix, false, false);
        }
        self.context_menu = Some(ContextMenu {
            position,
            page: MenuPage::Main,
        });
        cx.notify();
    }

    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    /// 選択中の項目をクリップボードへコピーする（Finder で貼り付けると複製される）。
    pub(crate) fn copy_files(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if fc_mac::copy_files_to_clipboard(&paths) {
            self.set_message(
                format!(
                    "{} 項目をコピーしました（Finder で貼り付けられます）",
                    paths.len()
                ),
                false,
                cx,
            );
        } else {
            self.set_message("クリップボードにコピーできませんでした", true, cx);
        }
    }

    fn copy_text(&mut self, text: String, what: &str, cx: &mut Context<Self>) {
        if fc_mac::copy_text_to_clipboard(&text) {
            self.set_message(format!("{what}をコピーしました"), false, cx);
        } else {
            self.set_message("クリップボードにコピーできませんでした", true, cx);
        }
    }

    /// 選択中の項目ごとに、タグと拡張子を除いた名前で Google 検索する（1件ごとにタブを開く）。
    fn search_names(&mut self, cx: &mut Context<Self>) {
        for entry in self.tree.selection() {
            let term = finder_ext::search_term(&entry.path, entry.is_dir());
            if let Err(e) = fc_mac::open_url(&finder_ext::google_search_url(&term)) {
                return self.set_message(format!("ブラウザを開けません: {e}"), true, cx);
            }
        }
    }

    fn show_open_with(&mut self, cx: &mut Context<Self>) {
        // 先頭のファイルを開けるアプリを候補にする
        let Some(first) = self.tree.selection().into_iter().find(|e| !e.is_dir()) else {
            return;
        };
        let apps = fc_mac::apps_for(&first.path);
        if let Some(menu) = &mut self.context_menu {
            menu.page = MenuPage::OpenWith(apps);
            cx.notify();
        }
    }

    fn open_with(&mut self, app: PathBuf, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = self
            .tree
            .selection()
            .iter()
            .filter(|e| !e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if let Err(e) = fc_mac::open_with_app(&app, &files) {
            self.set_message(format!("開けません: {e}"), true, cx);
        }
    }

    pub(crate) fn render_context_menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let selection = self.tree.selection();
        let has_files = selection.iter().any(|e| !e.is_dir());
        let count = selection.len();
        let dirs: Vec<_> = selection.iter().filter(|e| e.is_dir()).collect();
        let all_auto = !dirs.is_empty() && dirs.iter().all(|e| e.auto_tag);
        let any_auto = dirs.iter().any(|e| e.auto_tag);

        let item = |id: ElementId, label: String, shortcut: &'static str, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .px_3()
                .h(px(24.0))
                .rounded_sm()
                .text_sm()
                .text_color(if enabled { theme.fg } else { theme.fg_muted })
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(theme.selection).text_color(theme.selection_fg))
                })
                .child(label)
                .child(div().text_xs().text_color(theme.fg_muted).child(shortcut))
        };
        let separator = || div().my_1().h(px(1.0)).bg(theme.border);
        // 項目の処理を実行してメニューを閉じる
        macro_rules! act {
            ($body:expr) => {
                cx.listener(
                    move |this: &mut Workspace,
                          _,
                          window: &mut Window,
                          cx: &mut Context<Workspace>| {
                        this.close_context_menu(cx);
                        #[allow(clippy::redundant_closure_call)]
                        ($body)(this, window, cx);
                    },
                )
            };
        }

        let mut panel = div()
            .id("context-menu")
            .occlude()
            .min_w(px(240.0))
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar_bg)
            .shadow_lg()
            .max_h(px(440.0))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        match &menu.page {
            MenuPage::Main => {
                let n = if count > 1 {
                    format!("（{count} 項目）")
                } else {
                    String::new()
                };
                panel = panel
                    .child(
                        item("open".into(), format!("開く{n}"), "⌘↓", count > 0).on_click(act!(
                            |this: &mut Workspace, _w: &mut Window, cx: &mut Context<Workspace>| {
                                let sel = this.tree.selection();
                                this.open_entries(sel, cx);
                            }
                        )),
                    )
                    .child(
                        item(
                            "open-with".into(),
                            "このアプリケーションで開く ▸".into(),
                            "",
                            has_files,
                        )
                        .when(has_files, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.show_open_with(cx);
                            }))
                        }),
                    )
                    .child(separator())
                    .child(
                        item("copy".into(), format!("コピー{n}"), "⌘C", count > 0).on_click(act!(
                            |this: &mut Workspace, _w: &mut Window, cx: &mut Context<Workspace>| {
                                this.copy_files(cx)
                            }
                        )),
                    )
                    .child(
                        item(
                            "trash".into(),
                            format!("ゴミ箱に入れる{n}"),
                            "⌘⌫",
                            count > 0,
                        )
                        .on_click(act!(
                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                this.trash(&Trash, w, cx)
                            }
                        )),
                    )
                    .child(separator())
                    .child(
                        item("rename".into(), "名前を変更".into(), "↩", count == 1).on_click(act!(
                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                this.start_rename(&StartRename, w, cx)
                            }
                        )),
                    )
                    .when(!dirs.is_empty(), |panel| {
                        let (label, enable) = if all_auto {
                            ("自動タグをオフにする", false)
                        } else {
                            ("自動タグをオンにする", true)
                        };
                        panel
                            .child(separator())
                            .child(item("auto-toggle".into(), label.into(), "", true).on_click(act!(
                                move |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                    if enable {
                                        this.enable_auto_tag(w, cx)
                                    } else {
                                        this.disable_auto_tag(cx)
                                    }
                                }
                            )))
                            .child(
                                item("auto-apply".into(), "自動タグを付け直す".into(), "", any_auto)
                                    .when(any_auto, |d| {
                                        d.on_click(act!(
                                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                                this.reapply_auto_tag(w, cx)
                                            }
                                        ))
                                    }),
                            )
                    })
                    .child(separator())
                    .child(
                        item("copy-name".into(), "名前をコピー".into(), "", count > 0).on_click(
                            act!(|this: &mut Workspace,
                                  _w: &mut Window,
                                  cx: &mut Context<Workspace>| {
                                let text = finder_ext::names_text(&this.selected_paths());
                                this.copy_text(text, "名前", cx);
                            }),
                        ),
                    )
                    .child(
                        item("copy-path".into(), "パスをコピー".into(), "", count > 0).on_click(
                            act!(|this: &mut Workspace,
                                  _w: &mut Window,
                                  cx: &mut Context<Workspace>| {
                                let text = finder_ext::paths_text(&this.selected_paths());
                                this.copy_text(text, "パス", cx);
                            }),
                        ),
                    )
                    .child(
                        item("search-name".into(), "名前で検索".into(), "", count > 0).on_click(
                            act!(|this: &mut Workspace,
                                  _w: &mut Window,
                                  cx: &mut Context<Workspace>| {
                                this.search_names(cx)
                            }),
                        ),
                    );
            }
            MenuPage::OpenWith(apps) => {
                panel = panel.child(item("back".into(), "‹ 戻る".into(), "", true).on_click(
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(menu) = &mut this.context_menu {
                            menu.page = MenuPage::Main;
                            cx.notify();
                        }
                    }),
                ));
                panel = panel.child(separator());
                if apps.is_empty() {
                    panel = panel.child(item(
                        "no-app".into(),
                        "開けるアプリがありません".into(),
                        "",
                        false,
                    ));
                }
                for (ix, app) in apps.iter().enumerate() {
                    let path = app.path.clone();
                    let label = if app.is_default {
                        format!("{}（デフォルト）", app.name)
                    } else {
                        app.name.clone()
                    };
                    panel = panel.child(item(("app", ix).into(), label, "", true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.close_context_menu(cx);
                            this.open_with(path.clone(), cx);
                        }),
                    ));
                }
            }
        }

        Some(
            div()
                .absolute()
                .inset_0()
                // メニューの外をクリックしたら閉じる
                .child(
                    div()
                        .id("context-menu-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| this.close_context_menu(cx)),
                        ),
                )
                .child(
                    deferred(
                        anchored()
                            .position(menu.position)
                            .snap_to_window()
                            .child(panel),
                    )
                    .with_priority(1),
                )
                .into_any_element(),
        )
    }
}
