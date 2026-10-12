//! 右ペインの右クリックメニュー（R-006）。
//!
//! Finder の標準的なコマンド（開く、このアプリケーションで開く、コピー、ゴミ箱に入れる）と、
//! finder_extension の機能（名前をコピー、パスをコピー、名前で検索）を、選択中の複数項目に実行する。
//! 自動タグのフォルダ（名前{tg}）を選んでいるときは、範囲を選んだタグの継承も出す（R-027・R-043〜R-046）。
//! 選択項目のタグの除去（全て・個別。R-053）と、zip・rar の圧縮、解凍、相互変換も出す（R-019）。
//! 一覧のタグの札を右クリックしたときは、そのタグの除去だけを出す（R-052）。

use std::path::PathBuf;

use fc_core::autotag::InheritScope;
use fc_core::tag::TagName;
use fc_mac::AppInfo;
use fc_mac::archive::{self, Format};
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

/// 圧縮・解凍・変換の種類（R-019）。
#[derive(Clone, Copy)]
pub(crate) enum ArchiveOp {
    Compress(Format),
    Extract,
    Convert(Format),
}

impl ArchiveOp {
    fn label(self) -> String {
        match self {
            Self::Compress(f) => format!("{} に圧縮", f.label()),
            Self::Extract => "解凍".to_owned(),
            Self::Convert(f) => format!("{} に変換", f.label()),
        }
    }
}

pub(crate) enum MenuPage {
    Main,
    /// 「このアプリケーションで開く」のアプリ一覧。
    OpenWith(Vec<AppInfo>),
    /// 「タグを除去」: 選択項目に付いているタグの一覧（R-053）。
    RemoveTag(Vec<TagName>),
    /// 一覧のタグの札を右クリックしたとき（R-052）。
    Chip(TagName),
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
            self.update_preview(cx);
        }
        self.context_menu = Some(ContextMenu {
            position,
            page: MenuPage::Main,
        });
        cx.notify();
    }

    /// 一覧のタグの札を右クリックしたとき（R-052）。行の右クリックと同じように選択してから、
    /// そのタグの除去だけを出す。
    pub(crate) fn open_chip_menu(
        &mut self,
        ix: usize,
        tag: TagName,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu(ix, position, window, cx);
        if let Some(menu) = &mut self.context_menu {
            menu.page = MenuPage::Chip(tag);
        }
    }

    /// 選択項目に付いているタグ（並び順は名前の規則どおり）。
    fn selection_tags(&self) -> Vec<TagName> {
        let mut tags: Vec<TagName> = self
            .tree
            .selection()
            .iter()
            .flat_map(|e| e.tags.iter().cloned())
            .collect();
        fc_core::tag::normalize(&mut tags);
        tags
    }

    pub(crate) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    /// 選択中の項目を圧縮・解凍・変換する（R-019）。出来上がったら元はゴミ箱へ移し、⌘Z で戻せるよう記録する。
    fn archive_op(&mut self, op: ArchiveOp, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.selected_paths();
        if targets.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.set_message(
            format!("{}中…（{} 件）", op.label(), targets.len()),
            false,
            cx,
        );
        let journal = self.journal.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let results = targets
                        .into_iter()
                        .map(|path| {
                            let made = match op {
                                ArchiveOp::Compress(f) => archive::compress(&path, f),
                                ArchiveOp::Extract => archive::extract(&path),
                                ArchiveOp::Convert(f) => archive::convert(&path, f),
                            };
                            // 出来上がった物があるときだけ、元をゴミ箱へ移す
                            let trashed = made
                                .map_err(|e| e.to_string())
                                .and_then(|_| fc_mac::move_to_trash(&path));
                            (path, trashed)
                        })
                        .collect();
                    let description = format!("{}（元をゴミ箱へ）", op.label());
                    fc_core::exec::record_external(&journal, &description, results)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.finish(result, &format!("{}: ", op.label()), false, window, cx)
            })
            .ok();
        })
        .detach();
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
        let any_auto = dirs.iter().any(|e| e.auto_tag);
        let tags = self.selection_tags();
        // 選択が全てアーカイブなら解凍と変換を出す
        let formats: Vec<Option<Format>> = selection
            .iter()
            .map(|e| {
                if e.is_dir() {
                    None
                } else {
                    Format::of(&e.path)
                }
            })
            .collect();
        let all_archives = count > 0 && formats.iter().all(Option::is_some);
        let all_zip = all_archives && formats.iter().all(|f| *f == Some(Format::Zip));
        let all_rar = all_archives && formats.iter().all(|f| *f == Some(Format::Rar));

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
                    .child(separator())
                    .child(
                        item("remove-all-tags".into(), "すべてのタグを除去".into(), "", !tags.is_empty())
                            .when(!tags.is_empty(), |d| {
                                let all = tags.clone();
                                d.on_click(act!(
                                    |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                        this.remove_tags(all.clone(), w, cx)
                                    }
                                ))
                            }),
                    )
                    .child(
                        item("remove-tag".into(), "タグを除去 ▸".into(), "", !tags.is_empty())
                            .when(!tags.is_empty(), |d| {
                                let list = tags.clone();
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(menu) = &mut this.context_menu {
                                        menu.page = MenuPage::RemoveTag(list.clone());
                                        cx.notify();
                                    }
                                }))
                            }),
                    )
                    .when(any_auto, |mut panel| {
                        panel = panel.child(separator());
                        for (ix, scope) in [
                            InheritScope::Files,
                            InheritScope::Subfolders,
                            InheritScope::AllSubfolders,
                            InheritScope::Everything,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            panel = panel.child(
                                item(("inherit", ix).into(), scope.label().into(), "", true).on_click(act!(
                                    |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                        this.inherit_tag(scope, w, cx)
                                    }
                                )),
                            );
                        }
                        panel
                    })
                    .child(separator())
                    .child(item("zip".into(), "zip に圧縮".into(), "", count > 0).on_click(act!(
                        |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                            this.archive_op(ArchiveOp::Compress(Format::Zip), w, cx)
                        }
                    )))
                    .child(item("rar".into(), "rar に圧縮".into(), "", count > 0).on_click(act!(
                        |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                            this.archive_op(ArchiveOp::Compress(Format::Rar), w, cx)
                        }
                    )))
                    .when(all_archives, |panel| {
                        panel.child(item("extract".into(), "解凍".into(), "", true).on_click(act!(
                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                this.archive_op(ArchiveOp::Extract, w, cx)
                            }
                        )))
                    })
                    .when(all_zip, |panel| {
                        panel.child(item("to-rar".into(), "rar に変換".into(), "", true).on_click(act!(
                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                this.archive_op(ArchiveOp::Convert(Format::Rar), w, cx)
                            }
                        )))
                    })
                    .when(all_rar, |panel| {
                        panel.child(item("to-zip".into(), "zip に変換".into(), "", true).on_click(act!(
                            |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                                this.archive_op(ArchiveOp::Convert(Format::Zip), w, cx)
                            }
                        )))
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
            MenuPage::RemoveTag(tags) => {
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
                for (ix, tag) in tags.iter().enumerate() {
                    let t = tag.clone();
                    panel = panel.child(
                        item(("remove", ix).into(), self.tag_display(tag), "", true).on_click(
                            act!(|this: &mut Workspace,
                                  w: &mut Window,
                                  cx: &mut Context<Workspace>| {
                                this.remove_tags(vec![t.clone()], w, cx)
                            }),
                        ),
                    );
                }
            }
            MenuPage::Chip(tag) => {
                let t = tag.clone();
                let label = if count > 1 {
                    format!("タグ「{}」を除去（{count} 項目）", self.tag_display(tag))
                } else {
                    format!("タグ「{}」を除去", self.tag_display(tag))
                };
                panel = panel.child(item("remove-chip".into(), label, "", true).on_click(act!(
                    |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                        this.remove_tags(vec![t.clone()], w, cx)
                    }
                )));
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
