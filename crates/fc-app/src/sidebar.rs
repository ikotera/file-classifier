//! 左ペイン: Targets（移動先フォルダ）・タグ（ショートカット付き）・Locations（R-001〜R-003、R-031〜R-033）。
//!
//! - フォルダアイコンのクリック: そのフォルダを右ペインに表示する（R-003）。
//! - フォルダ名のクリック: 右ペインの選択項目をそのフォルダへ移動する（R-002）。
//! - タグのクリック: そのタグの項目を一覧する（仮想フォルダ）。右クリックで選択項目に付ける。「−」で外す。
//! - ショートカットの表示（アイコンの左。R-049）のクリック: 入力モードになり、次に押したキーを割り当てる（R-004）。
//!   タグを外すショートカットは表示しない（R-049。割り当て済みのキーは引き続き使える）。
//! - Targets・タグ・Locations の項目は、ドラッグして同じ区分の中で並べ替えられる（R-080）。

use std::path::Path;

use fc_core::TaggedName;
use gpui::{
    AppContext, Context, Focusable, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{Dialog, KeySlot, ROW_REMS, Workspace, shortcut_label};

/// 左ペインの区分（並べ替えは同じ区分の中だけ。R-080）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Targets,
    Tags,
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
            Section::Targets => {
                fc_core::registry::Registry::move_item(&mut self.registry.folders, from, to)
            }
            Section::Tags => {
                fc_core::registry::Registry::move_item(&mut self.registry.tags, from, to)
            }
            Section::Locations => {
                let mut order: Vec<std::path::PathBuf> = self
                    .locations_in_order()
                    .into_iter()
                    .map(|(_, p)| p)
                    .collect();
                let moved = fc_core::registry::Registry::move_item(&mut order, from, to);
                self.registry.location_order = order;
                moved
            }
        };
        if moved {
            // ショートカットの入力待ちは行の番号で覚えているので、並べ替えたら取り消す
            self.capturing = None;
            self.save_registry(cx);
            cx.notify();
        }
    }

    /// Locations を表示する並び（既定の場所と追加した場所。並べ替えた順）。
    fn locations_in_order(&self) -> Vec<(SharedString, std::path::PathBuf)> {
        let all: Vec<_> = default_locations()
            .into_iter()
            .chain(
                self.registry
                    .locations
                    .iter()
                    .map(|p| (location_label(p), p.clone())),
            )
            .collect();
        self.registry.ordered_locations(all)
    }

    pub(crate) fn render_sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // Finder と同じく、見出しは小さな太字（説明はマウスを載せるとバルーンで出す）
        let header = |label: &'static str, plus: gpui::Stateful<gpui::Div>| {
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
                        .child(label),
                )
                .child(plus)
        };
        let plus = |id: &'static str| {
            div()
                .id(id)
                .px_1()
                .rounded_sm()
                .text_sm()
                .text_color(theme.fg_muted)
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child("＋")
        };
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

        // Targets（移動先フォルダ。R-032）
        pane = pane.child(header(
            "Targets",
            plus("add-folder")
                .tooltip(tip(
                    "右ペインで選んだフォルダ（無ければ表示中のフォルダ）を登録",
                    None,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.register_selected_folders(cx))),
        ));
        if self.registry.folders.is_empty() {
            pane = pane.child(hint("右ペインでフォルダを選んで ＋", theme));
        }
        for (ix, f) in self.registry.folders.iter().enumerate() {
            let path = f.path.clone();
            let open_path = path.clone();
            let active = path == self.current;
            let missing = !path.is_dir();
            pane = pane.child(
                div()
                    .id(("folder", ix))
                    .map(|d| self.sortable(d, Section::Targets, ix, folder_label(&path), theme, cx))
                    .group("row")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .h(gpui::rems(ROW_REMS))
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.selection_unfocused))
                    .when(!active, |d| d.hover(|s| s.bg(theme.hover)))
                    .tooltip(tip(
                        "クリック: 開く／右クリック: 選択項目をここへ移動",
                        None,
                    ))
                    .child(self.key_badge(KeySlot::Folder(ix), &f.key, theme, cx))
                    .child(crate::file_icons::icon_element(
                        self.icon_for_path(
                            &path,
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
                            .truncate()
                            .text_color(if missing { theme.fg_muted } else { theme.fg })
                            .child(folder_label(&path)),
                    )
                    .child(
                        remove_button(("unregister-folder", ix), theme).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.capturing = None;
                                this.registry.folders.remove(ix);
                                this.save_registry(cx);
                                cx.notify();
                            },
                        )),
                    )
                    // 左クリックでそのフォルダを開き、右クリックで選択項目を移動する（R-032）
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.navigate(open_path.clone(), cx);
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.move_to(path.clone(), window, cx);
                        }),
                    ),
            );
        }

        // タグ
        pane = pane.child(header(
            "タグ",
            plus("add-tag")
                .tooltip(tip("タグを登録", None))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_tag(window, cx))),
        ));
        if self.registry.tags.is_empty() {
            pane = pane.child(hint("＋ でタグを登録", theme));
        }
        for (ix, t) in self.registry.tags.iter().enumerate() {
            let add = t.name.clone();
            let show = t.name.clone();
            let remove = t.name.clone();
            let showing = self.search.as_ref().and_then(|s| s.tag.as_ref()) == Some(&t.name);
            // 表示名: 語彙の label、無ければ自動タグのフォルダ名（R-027）。異なるフォルダ名があれば ⚠
            let conflict = self
                .aliases
                .conflicts()
                .iter()
                .any(|(tag, _)| *tag == t.name);
            // 表示名は、タグに結び付いたフォルダ名（例: work{wk} なら work）。無ければ語彙の label、それも無ければタグ名
            let alias = self
                .aliases
                .label(&t.name)
                .map(str::to_owned)
                .or_else(|| self.vocab.get(&t.name).and_then(|i| i.label.clone()));
            let name = alias.clone().unwrap_or_else(|| t.name.to_string());
            let name = if conflict {
                format!("⚠ {name}")
            } else {
                name
            };
            let drag_label: SharedString = name.clone().into();
            pane = pane.child(
                div()
                    .id(("tag", ix))
                    .map(|d| self.sortable(d, Section::Tags, ix, drag_label, theme, cx))
                    .group("row")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .h(gpui::rems(ROW_REMS))
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(showing, |d| d.bg(theme.selection_unfocused))
                    .when(!showing, |d| d.hover(|s| s.bg(theme.hover)))
                    .tooltip(tip(
                        "クリック: 一覧（仮想フォルダ）／右クリック: 選択項目に付与",
                        None,
                    ))
                    .child(self.key_badge(KeySlot::TagAdd(ix), &t.add_key, theme, cx))
                    // タグは仮想フォルダとして、Finder のスマートフォルダのアイコンで示す（R-039）
                    .child(crate::file_icons::icon_element(
                        self.smart_folder_icon(cx),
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
                            .child(div().truncate().text_color(theme.fg).child(name))
                            // 別名で表示しているときは、どのタグかを小さく添える
                            .when(alias.is_some(), |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme.fg_muted)
                                        .child(t.name.to_string()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id(("tag-remove", ix))
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .px_1()
                            .rounded_sm()
                            .text_xs()
                            .text_color(theme.fg_muted)
                            .hover(|s| s.bg(theme.border))
                            .tooltip(tip("選択項目からこのタグを外す", None))
                            .child("−")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.focus(&this.focus);
                                this.remove_tags(vec![remove.clone()], window, cx);
                            })),
                    )
                    .child(
                        remove_button(("unregister-tag", ix), theme).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.capturing = None;
                                this.registry.tags.remove(ix);
                                this.save_registry(cx);
                                cx.notify();
                            },
                        )),
                    )
                    // 左クリックでそのタグの項目を索引から一覧し、右クリックで選択項目に付与する（R-033）
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.open_tag(show.clone(), cx);
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.add_tags(vec![add.clone()], window, cx);
                        }),
                    ),
            );
        }

        // Locations（既定はホーム・iCloud Drive・Macintosh HD。＋で追加。R-031）
        pane = pane.child(header(
            "Locations",
            plus("add-location")
                .tooltip(tip(
                    "右ペインで選んだフォルダ（無ければ表示中のフォルダ）を追加",
                    None,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.register_location(cx))),
        ));
        let defaults: Vec<std::path::PathBuf> =
            default_locations().into_iter().map(|(_, p)| p).collect();
        for (ix, (label, path)) in self.locations_in_order().into_iter().enumerate() {
            let active = path == self.current;
            let removable = !defaults.contains(&path);
            let remove_path = path.clone();
            pane = pane.child(
                div()
                    .id(("place", ix))
                    .map(|d| self.sortable(d, Section::Locations, ix, label.clone(), theme, cx))
                    .group("row")
                    .px_1()
                    .h(gpui::rems(ROW_REMS))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.selection_unfocused))
                    .when(!active, |d| d.hover(|s| s.bg(theme.hover)))
                    .child(crate::file_icons::icon_element(
                        self.icon_for_path(
                            &path,
                            fc_core::listing::EntryKind::Dir,
                            crate::file_icons::SMALL_ICON_PX,
                            cx,
                        ),
                        gpui::rems(1.0),
                        None,
                    ))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(removable, |d| {
                        d.child(remove_button(("unregister-location", ix), theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.registry.locations.retain(|p| *p != remove_path);
                                this.save_registry(cx);
                                cx.notify();
                            }),
                        ))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.navigate(path.clone(), cx);
                    })),
            );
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
    }

    /// 行をドラッグで並べ替えられるようにする（同じ区分の行の上に落とすと、その位置へ動く。R-080）。
    fn sortable(
        &self,
        row: gpui::Stateful<gpui::Div>,
        section: Section,
        ix: usize,
        label: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = *theme;
        row.on_drag(SidebarDrag { section, ix, label }, |d, _, _, cx| {
            cx.new(|_| d.clone())
        })
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<SidebarDrag>()
                .is_some_and(|d| d.section == section)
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

    /// ショートカットの表示。クリックすると入力モードになり、次に押したキーを割り当てる（R-004）。
    fn key_badge(
        &self,
        slot: KeySlot,
        key: &Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let capturing = self.capturing == Some(slot);
        let text = if capturing {
            "キー…".to_owned()
        } else {
            key.as_deref()
                .map_or_else(|| "－".to_owned(), shortcut_label)
        };
        let id = match slot {
            KeySlot::Folder(i) => ("key-folder", i),
            KeySlot::TagAdd(i) => ("key-tag-add", i),
            KeySlot::TagRemove(i) => ("key-tag-remove", i),
        };
        div()
            .id(id)
            .px_1()
            .min_w(px(18.0))
            .flex()
            .justify_center()
            .rounded_sm()
            .border_1()
            .text_xs()
            .flex_shrink_0()
            .cursor_pointer()
            .when(capturing, |d| {
                d.border_color(theme.selection)
                    .bg(theme.selection)
                    .text_color(theme.selection_fg)
            })
            .when(!capturing, |d| {
                d.border_color(theme.border)
                    .text_color(theme.fg_muted)
                    .hover(|s| s.bg(theme.border))
            })
            .child(text)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.start_capture(slot, window, cx);
            }))
    }

    /// 右ペインで選択中のフォルダ（無ければ表示中のフォルダ）を Locations に追加する。
    /// 追加した場所はタグの索引の走査対象にもなるので、走査を始める。
    fn register_location(&mut self, cx: &mut Context<Self>) {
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
            .filter(|d| self.registry.add_location(d.clone()))
            .count();
        self.save_registry(cx);
        self.set_message(
            format!("Locations に {added} 件追加しました（タグの索引にも加えます）"),
            false,
            cx,
        );
        self.scan_index(false, cx);
    }

    /// 右ペインで選択中のフォルダを登録する。フォルダを選んでいなければ表示中のフォルダを登録する。
    fn register_selected_folders(&mut self, cx: &mut Context<Self>) {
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
            .filter(|d| self.registry.add_folder(d.clone()))
            .count();
        self.save_registry(cx);
        self.set_message(format!("Targets に {added} 件登録しました"), false, cx);
    }

    fn open_add_tag(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let theme = Theme::for_appearance(window.appearance());
        let input = cx.new(|cx| {
            let mut input = TextInput::new("タグ名（カンマ区切りで複数可）", cx);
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
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    let text = input.read(cx).content().to_owned();
                    this.submit_tags(&text, window, cx);
                }
                TextInputEvent::Cancel => this.close_dialog(window, cx),
                TextInputEvent::Changed => {}
            },
        )
        .detach();
        window.focus(&input.read(cx).focus_handle(cx));
        self.dialog = Some(Dialog::AddTag(input));
        cx.notify();
    }

    /// 入力されたタグ名（語彙の別名も可）を登録する。不正な名前があれば何も登録しない。
    pub(crate) fn submit_tags(
        &mut self,
        text: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let mut tags = Vec::new();
        for word in text
            .split([',', '、', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match self
                .vocab
                .resolve_input(word)
                .or_else(|| self.aliases.tag_for(word))
            {
                Some(tag) => tags.push(tag),
                None => {
                    let reason = fc_core::TagName::new(word)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                    self.set_message(format!("タグ {word:?} は使えません: {reason}"), true, cx);
                    return;
                }
            }
        }
        let added = tags
            .into_iter()
            .filter(|t| self.registry.add_tag(t.clone()))
            .count();
        self.save_registry(cx);
        self.close_dialog(window, cx);
        let msg = format!("タグを {added} 件登録しました");
        self.set_message(msg, false, cx);
    }
}

/// 登録済フォルダの表示名（タグを除いたフォルダ名）。
fn folder_label(path: &Path) -> SharedString {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match TaggedName::parse(&name, true) {
        Some(p) => SharedString::from(p.base.to_owned()),
        None => name.into(),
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

fn location_label(path: &Path) -> SharedString {
    path.file_name()
        .map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
        .into()
}
