//! 左ペイン: Targets（移動先フォルダ）・Locations（R-001〜R-003、R-031〜R-033）。タグの一覧と管理は
//! 別のウィンドウ（[`crate::tags_window`]。R-110）。
//!
//! - フォルダアイコンのクリック: そのフォルダを右ペインに表示する（R-003）。
//! - フォルダ名のクリック: 右ペインの選択項目をそのフォルダへ移動する（R-002）。
//! - ショートカットの表示（アイコンの左。R-049）のクリック: 入力モードになり、次に押したキーを割り当てる（R-004）。
//!   タグを外すショートカットは表示しない（R-049。割り当て済みのキーは引き続き使える）。
//! - Targets・Locations の項目は、ドラッグして同じ区分の中で並べ替えられる（R-080・R-109）。

use std::path::Path;

use fc_core::TaggedName;
use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::theme::Theme;
use crate::workspace::{ROW_REMS, Workspace};

/// 左ペインの区分（並べ替えは同じ区分の中だけ。R-080）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Locations,
}

/// ドラッグ中の左ペインの項目（R-080）。
#[derive(Clone)]
pub(crate) struct SidebarDrag {
    section: Section,
    ix: usize,
    label: SharedString,
}

impl Render for SidebarDrag {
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
    /// 左ペインの項目を、同じ区分の中で並べ替える（R-080）。
    fn reorder_sidebar(
        &mut self,
        section: Section,
        from: usize,
        to: usize,
        cx: &mut Context<Self>,
    ) {
        let moved = match section {
            Section::Locations => {
                fc_core::registry::Registry::move_item(&mut self.registry.places, from, to)
            }
        };
        if moved {
            // ショートカットの入力待ちは行の番号で覚えているので、並べ替えたら取り消す
            self.capturing = None;
            self.save_registry(cx);
            cx.notify();
        }
    }

    pub(crate) fn render_sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let tip = crate::chrome::Tooltip::text;
        let mut pane = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2();
        // Finder と同じく、見出しは小さな太字（説明はマウスを載せるとバルーンで出す）
        pane = pane.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .pt_3()
                .pb_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted)
                        .child("Locations"),
                )
                .child(
                    div()
                        .id("add-place")
                        .px_1()
                        .rounded_sm()
                        .text_sm()
                        .text_color(theme.fg_muted)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .child("＋")
                        .tooltip(tip(
                            "右ペインで選んだフォルダ（無ければ表示中のフォルダ）を追加",
                            None,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.register_place(cx))),
                ),
        );
        if self.registry.places.is_empty() {
            pane = pane.child(hint("右ペインでフォルダを選んで ＋", theme));
        }
        for (ix, path) in self.registry.places.iter().enumerate() {
            pane = pane.child(self.place_row(path, 0, Some(ix), theme, cx));
            pane = self.place_children(pane, path, 1, theme, cx);
        }
        // 上端は信号機のボタンとツールバーの高さぶん空ける（Finder と同じ配置。R-048）
        div()
            .flex()
            .flex_col()
            .w(px(self.ui.sidebar_width))
            .flex_shrink_0()
            .h_full()
            .bg(theme.sidebar_bg)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("sidebar-titlebar")
                    .h(px(crate::workspace::TOOLBAR_HEIGHT))
                    .flex_shrink_0()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        crate::workspace::titlebar_mouse_down,
                    ),
            )
            .child(pane)
            .child(self.render_sidebar_footer(theme, cx))
    }

    /// 左ペインの下の、設定とタグの管理のボタン（R-117）。
    fn render_sidebar_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme;
        let button =
            |id: &'static str, icon: &'static str, label: &'static str, key: &'static str| {
                div()
                    .id(id)
                    .size(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(crate::chrome::toolbar_icon_sized(
                        icon,
                        theme.fg_muted,
                        16.0,
                    ))
                    .tooltip(crate::chrome::Tooltip::text(label, Some(key)))
            };
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(34.0))
            .border_t_1()
            .border_color(theme.border)
            .child(
                button("sidebar-settings", "icons/gear.svg", "設定", "⌘,")
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
            .child(
                button("sidebar-tags", "icons/tag.svg", "タグの管理", "⌘T")
                    .on_click(cx.listener(|this, _, window, cx| this.open_tags_window(window, cx))),
            )
    }

    /// Locations の1行（R-123）。`ix` は登録の並びの位置（サブフォルダなら `None`）。
    /// クリックで中身を右ペインに表示、⌘クリックで右ペインの選択項目をここへ移動、山形のクリックで
    /// サブフォルダを開閉、右クリックでこのフォルダのメニュー。マウスを載せると絶対パスを出す。
    fn place_row(
        &self,
        path: &Path,
        depth: usize,
        ix: Option<usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (label, tags) = place_label(path);
        let id: gpui::ElementId = match ix {
            Some(ix) => ("place", ix).into(),
            None => SharedString::from(format!("place-sub:{}", path.display())).into(),
        };
        let row = div().id(id);
        // 並べ替え（登録の行だけ。R-080）と、右ペインの項目を落とすとここへ移動（R-096）
        let row = match ix {
            Some(ix) => self.sortable(
                row,
                Section::Locations,
                ix,
                label.clone(),
                Some(path.to_owned()),
                theme,
                cx,
            ),
            None => self.drop_into(row, path.to_owned(), theme, cx),
        };
        let active = path == self.current;
        let missing = !path.is_dir();
        let (toggle, open, menu) = (path.to_owned(), path.to_owned(), path.to_owned());
        row.group("row")
            .flex()
            .items_center()
            .gap_1()
            .pl(px(4.0 + depth as f32 * 14.0))
            .pr_1()
            .h(gpui::rems(ROW_REMS))
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .when(active, |d| d.bg(theme.selection_unfocused))
            .when(!active, |d| d.hover(|s| s.bg(theme.hover)))
            .tooltip(crate::chrome::Tooltip::text(
                path.display().to_string(),
                None,
            ))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "place-toggle:{}",
                        path.display()
                    )))
                    .child(self.target_chevron(path, theme))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_target(&toggle, cx);
                    })),
            )
            .child(crate::file_icons::icon_element(
                self.icon_for_path(
                    path,
                    fc_core::listing::EntryKind::Dir,
                    crate::file_icons::SMALL_ICON_PX,
                    cx,
                ),
                gpui::rems(1.0),
                None,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_color(if missing { theme.fg_muted } else { theme.fg })
                            .child(label),
                    )
                    .when_some(tags, |d, t| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(theme.fg_muted)
                                .child(t),
                        )
                    }),
            )
            .when_some(ix, |d, ix| {
                let remove = path.to_owned();
                d.child(
                    remove_button(("unregister-place", ix), theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.registry.remove_place(&remove);
                            this.save_registry(cx);
                            cx.notify();
                        },
                    )),
                )
            })
            // クリックで右ペインに中身を表示、⌘クリックで選択項目をここへ移動（R-123）
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus);
                    if event.modifiers().platform {
                        this.move_to(open.clone(), window, cx);
                    } else {
                        this.navigate(open.clone(), cx);
                    }
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_place_menu(menu.clone(), event.position, window, cx);
                }),
            )
    }

    /// Targets のフォルダのサブフォルダ（読み込み済みなら）。
    fn target_subdirs(&self, path: &Path) -> Option<&Vec<std::path::PathBuf>> {
        self.target_dirs.get(path)
    }

    /// Targets のツリーの開閉の印（サブフォルダが無ければ同じ幅の空白）。
    fn target_chevron(&self, path: &Path, theme: &Theme) -> impl IntoElement {
        let has = self.target_subdirs(path).is_some_and(|d| !d.is_empty());
        let expanded = self.ui.targets_expanded.contains(path);
        div()
            .w(px(10.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when(has, |d| {
                d.child(
                    gpui::svg()
                        .path(crate::assets::CHEVRON_PATH)
                        .size(px(9.0))
                        .text_color(theme.fg_muted)
                        .when(expanded, |s| {
                            s.with_transformation(gpui::Transformation::rotate(gpui::radians(
                                std::f32::consts::FRAC_PI_2,
                            )))
                        }),
                )
            })
    }

    /// Targets のフォルダを開く・閉じる（サブフォルダがあるときだけ。R-092）。
    fn toggle_target(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.target_subdirs(path).is_none_or(|d| d.is_empty()) {
            return;
        }
        if !self.ui.targets_expanded.remove(path) {
            self.ui.targets_expanded.insert(path.to_owned());
        }
        self.save_ui();
        cx.notify();
    }

    /// 開いているフォルダの中のサブフォルダの行（ファイルは出さない。R-091・R-123）。
    fn place_children(
        &self,
        mut pane: gpui::Stateful<gpui::Div>,
        path: &Path,
        depth: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if !self.ui.targets_expanded.contains(path) || depth > 32 {
            return pane;
        }
        let Some(children) = self.target_subdirs(path).cloned() else {
            return pane;
        };
        for child in children {
            pane = pane.child(self.place_row(&child, depth, None, theme, cx));
            pane = self.place_children(pane, &child, depth + 1, theme, cx);
        }
        pane
    }

    /// 表示する Targets のフォルダのサブフォルダを、まだ読んでいなければバックグラウンドで読む（描画のたびに呼ぶ）。
    pub(crate) fn load_target_dirs(&mut self, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        let mut stack: Vec<std::path::PathBuf> = self.registry.places.clone();
        while let Some(p) = stack.pop() {
            match self.target_dirs.get(&p) {
                Some(children) => {
                    if self.ui.targets_expanded.contains(&p) {
                        stack.extend(children.iter().cloned());
                    }
                }
                None => {
                    if !self.target_loading.contains(&p) {
                        wanted.push(p);
                    }
                }
            }
        }
        if wanted.is_empty() {
            return;
        }
        self.target_loading.extend(wanted.iter().cloned());
        let hidden = self.ui.show_hidden;
        cx.spawn(async move |this, cx| {
            let lists = cx
                .background_executor()
                .spawn(async move {
                    wanted
                        .into_iter()
                        .map(|p| {
                            let subdirs = subdirs_of(&p, hidden);
                            (p, subdirs)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for (p, subdirs) in lists {
                    this.target_loading.remove(&p);
                    this.target_dirs.insert(p, subdirs);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 行をドラッグで並べ替えられるようにする（同じ区分の行の上に落とすと、その位置へ動く。R-080）。
    #[allow(clippy::too_many_arguments)]
    fn sortable(
        &self,
        row: gpui::Stateful<gpui::Div>,
        section: Section,
        ix: usize,
        label: SharedString,
        drop_dest: Option<std::path::PathBuf>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        // 右ペインの項目を落とす先にもなる行は、移動の処理も付け、判定を1つにまとめる
        // （GPUI の can_drop は要素に1つしか持てない。R-109）
        let row = match &drop_dest {
            Some(dest) => self.files_drop_handlers(row, dest.clone(), theme, cx),
            None => row,
        };
        let theme = *theme;
        row.on_drag(SidebarDrag { section, ix, label }, |d, _, _, cx| {
            cx.new(|_| d.clone())
        })
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<SidebarDrag>()
                .is_some_and(|d| d.section == section)
                || drop_dest
                    .as_deref()
                    .is_some_and(|dest| crate::file_ops::can_drop_files(value, dest))
        })
        .drag_over::<SidebarDrag>(move |s, _, _, _| {
            s.bg(theme.hover).border_t_2().border_color(theme.selection)
        })
        .on_drop(cx.listener(move |this, d: &SidebarDrag, _, cx| {
            if d.section == section {
                this.reorder_sidebar(section, d.ix, ix, cx);
            }
        }))
    }

    /// 右ペインで選択中のフォルダ（無ければ表示中のフォルダ）を Locations に追加する（R-123）。
    /// 追加した場所はタグの索引の走査対象にもなるので、走査を始める。
    fn register_place(&mut self, cx: &mut Context<Self>) {
        let mut dirs: Vec<_> = self
            .tree
            .selection()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if dirs.is_empty() {
            dirs.push(self.current.clone());
        }
        let added = dirs
            .into_iter()
            .filter(|d| self.registry.add_place(d.clone()))
            .count();
        self.save_registry(cx);
        self.set_message(
            format!("Locations に {added} 件追加しました（タグの索引にも加えます）"),
            false,
            cx,
        );
        self.scan_index(false, cx);
    }

    /// 従来の Targets と Locations を1つの Locations にする（初回だけ。R-123）。
    pub(crate) fn migrate_places(&mut self, cx: &mut Context<Self>) {
        let defaults: Vec<std::path::PathBuf> =
            default_locations().into_iter().map(|(_, p)| p).collect();
        if self.registry.migrate_places(&defaults) {
            self.save_registry(cx);
        }
    }
}

fn hint(text: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(theme.fg_muted)
        .child(text)
}

/// 行にマウスを載せたときだけ見える「×」（登録の解除）。
fn remove_button(id: (&'static str, usize), theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1()
        .rounded_sm()
        .text_xs()
        .text_color(theme.fg_muted)
        .invisible()
        .group_hover("row", |s| s.visible())
        .hover(|s| s.bg(theme.border))
        .child("×")
}

/// 既定の Locations: ホーム、iCloud Drive（あれば）、Macintosh HD（R-031）。
fn default_locations() -> Vec<(SharedString, std::path::PathBuf)> {
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
        v.push(("ホーム".into(), home));
        if icloud.is_dir() {
            v.push(("iCloud Drive".into(), icloud));
        }
    }
    v.push(("Macintosh HD".into(), std::path::PathBuf::from("/")));
    v
}

/// Locations の表示名と、名前に付いたタグ（あれば小さく添える）。既定の場所は「ホーム」などの名前。
fn place_label(path: &Path) -> (SharedString, Option<SharedString>) {
    if let Some((label, _)) = default_locations().into_iter().find(|(_, p)| p == path) {
        return (label, None);
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match TaggedName::parse(&name, true) {
        Some(p) if !p.tags.is_empty() => {
            let tags: Vec<&str> = p.tags.iter().map(|t| t.as_str()).collect();
            (
                format!("{}{}", p.base, p.ext).into(),
                Some(tags.join(" ").into()),
            )
        }
        _ => (name.into(), None),
    }
}

/// フォルダの直下のサブフォルダ（名前順。シンボリックリンクはたどらない。隠し項目は `hidden` のときだけ）。
fn subdirs_of(dir: &Path, hidden: bool) -> Vec<std::path::PathBuf> {
    let mut v: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| hidden || !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    v.sort_by_cached_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    v
}
