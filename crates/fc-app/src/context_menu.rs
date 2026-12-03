//! 右ペインの右クリックメニュー（R-006）。
//!
//! Finder の標準的なコマンド（開く、このアプリケーションで開く、コピー、ゴミ箱に入れる）と、
//! finder_extension の機能（名前をコピー、パスをコピー、名前で検索）を、選択中の複数項目に実行する。
//! 自動タグのフォルダ（名前{tg}）を選んでいるときは、範囲を選んだタグの継承も出す（R-027・R-043〜R-046）。
//! 選択項目のタグの除去（全て・個別。R-053）と、zip・rar の圧縮、解凍、相互変換も出す（R-019）。
//! 一覧のタグの札を右クリックしたときは、そのタグの除去だけを出す（R-052）。
//! 見た目は Finder に合わせ、「▸」の付いた項目はマウスを載せると右側にサブメニューを開く（R-056）。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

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
use crate::workspace::{CutFiles, Job, NewFolder, PasteFiles, StartRename, Trash, Workspace};

pub(crate) struct ContextMenu {
    /// 開いた位置（ウィンドウ座標）。
    pub position: Point<Pixels>,
    pub page: MenuPage,
    /// 開いているサブメニュー（R-056）。
    submenu: Option<Submenu>,
}

/// サブメニューの種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SubKind {
    /// 「このアプリケーションで開く」のアプリ一覧。
    OpenWith,
    /// 「タグを除去」: 選択項目に付いているタグの一覧（R-053）。
    RemoveTag,
    /// 「タグを追加」: 先頭に「新規タグ…」（R-102）、続けて登録済みのタグの一覧（R-101）。
    AddTag,
}

struct Submenu {
    kind: SubKind,
    /// 親の項目の上端（メニューの上端から）。
    top: f32,
    items: SubItems,
}

enum SubItems {
    Apps(Vec<AppInfo>),
    Tags(Vec<TagName>),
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
    /// 左ペインのフォルダを右クリックしたとき（R-123）。メニューの対象はそのフォルダで、先頭に右ペインの
    /// 選択項目の「ここに移動」「ここにコピー」を出す。
    Place {
        dest: PathBuf,
        items: Vec<PathBuf>,
    },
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
            submenu: None,
        });
        cx.notify();
    }

    /// 一覧の空いている所を右クリックしたとき（表示中のフォルダ自体を選んだ後。R-081・R-082）。
    pub(crate) fn open_folder_context_menu(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu {
            position,
            page: MenuPage::Main,
            submenu: None,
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
        self.menu_subject = None;
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    /// 左ペインのフォルダを右クリックしたとき（R-123）。右ペインと同じメニューを、そのフォルダを対象に出す。
    pub(crate) fn open_place_menu(
        &mut self,
        dest: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        let Some(entry) = fc_core::listing::entry_for(&dest) else {
            return self.set_message(
                format!("フォルダを読めません: {}", dest.display()),
                true,
                cx,
            );
        };
        window.focus(&self.focus);
        // 「ここに移動」「ここにコピー」の対象は、右ペインで選んでいる項目（行を選んでいるときだけ）
        let items: Vec<PathBuf> = self
            .tree
            .selection()
            .iter()
            .map(|e| e.path.clone())
            .collect();
        self.menu_subject = Some(vec![std::rc::Rc::new(entry)]);
        self.context_menu = Some(ContextMenu {
            position,
            page: MenuPage::Place { dest, items },
            submenu: None,
        });
        cx.notify();
    }

    /// メニューの項目を実行する。左ペインのフォルダのメニューでは、実行の間だけ対象をそのフォルダにする。
    fn run_menu_action(
        &mut self,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subject = self.menu_subject.take();
        self.close_context_menu(cx);
        self.menu_subject = subject;
        f(self, window, cx);
        self.menu_subject = None;
    }

    /// 選択中の項目を圧縮・解凍・変換する（R-019）。全て出来上がったら元はゴミ箱へ移し、⌘Z で戻せるよう記録する。
    /// 進み具合をステータスバーに出し、途中で止めると、それまでに作った物を消して元に戻す（R-065）。
    fn archive_op(&mut self, op: ArchiveOp, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.selected_paths();
        if targets.is_empty() {
            return;
        }
        // ほかの処理と同時に動かせる（R-132）
        let job = Job::new(op.label(), targets.len());
        let (permille, cancel) = (job.permille.clone(), job.cancel.clone());
        let id = self.start_job(job, window, cx);
        let journal = self.journal.clone();
        let trash_folder = self.config.network_trash.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let n = targets.len() as f32;
                    let mut made = Vec::new();
                    for (i, path) in targets.into_iter().enumerate() {
                        let report = |f: f32| {
                            let total = (i as f32 + f.clamp(0.0, 1.0)) / n;
                            permille.store((total * 1000.0) as u32, Ordering::Relaxed);
                        };
                        let ctl = archive::Ctl {
                            cancel: &cancel,
                            report: &report,
                        };
                        let r = match op {
                            ArchiveOp::Compress(f) => archive::compress_with(&path, f, ctl),
                            ArchiveOp::Extract => archive::extract_with(&path, ctl),
                            ArchiveOp::Convert(f) => archive::convert_with(&path, f, ctl),
                        };
                        if cancel.load(Ordering::Relaxed) {
                            // 元に戻す: この操作で作った物を消す（元はまだゴミ箱へ移していない）
                            made.push((path, r.map_err(|e| e.to_string())));
                            for (_, m) in &made {
                                if let Ok(p) = m {
                                    remove_created(p);
                                }
                            }
                            return None;
                        }
                        made.push((path, r.map_err(|e| e.to_string())));
                    }
                    // 作った物は、読み直した後に選ぶ（R-079）
                    let created: Vec<PathBuf> = made
                        .iter()
                        .filter_map(|(_, m)| m.as_ref().ok().cloned())
                        .collect();
                    // 出来上がった物があるときだけ、元をゴミ箱へ移す（ネットワークドライブではゴミ箱フォルダへ。R-077）
                    let results = made
                        .into_iter()
                        .map(|(path, m)| {
                            let trashed =
                                m.and_then(|_| fc_mac::trash::trash(&path, &trash_folder));
                            (path, trashed)
                        })
                        .collect();
                    let description = format!("{}（元をゴミ箱へ）", op.label());
                    Some((
                        fc_core::exec::record_external(&journal, &description, results),
                        created,
                    ))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.end_job(id);
                match result {
                    Some((r, created)) => {
                        // 作った物も Git の commit に加える（R-136）
                        this.git_extra = created.clone();
                        this.select_after_reload = Some(created);
                        this.finish(r, &format!("{}: ", op.label()), false, window, cx)
                    }
                    None => {
                        this.set_message(
                            format!("{}をキャンセルし、元に戻しました", op.label()),
                            false,
                            cx,
                        );
                        this.reload(Vec::new(), cx);
                    }
                }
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
            let n = paths.len();
            // ⌘V で複製できるよう覚えておく（R-095）
            self.clip = Some(crate::file_ops::Clip { paths, cut: false });
            self.set_message(
                format!("{n} 項目をコピーしました（⌘V で複製。Finder でも貼り付けられます）"),
                false,
                cx,
            );
        } else {
            self.set_message("クリップボードにコピーできませんでした", true, cx);
        }
    }

    /// 選んでいるフォルダ（無ければ表示中のフォルダ）の中の名前を、サーバーで下の階層まで NFC に直す
    /// convmv のコマンドをクリップボードへ書き出す（R-103・R-105）。/Volumes の下のパスは設定 `server_root` の
    /// 下に置き換える（`/Volumes/resources/…` → `/srv/samba/SG16TB/resources/…`）。
    fn copy_nfc_commands(&mut self, cx: &mut Context<Self>) {
        let mut folders: Vec<PathBuf> = self
            .selection_entries()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if folders.is_empty() {
            folders.push(self.current.clone());
        }
        let local_root = Path::new("/Volumes");
        let local_root = folders
            .iter()
            .all(|f| f.starts_with(local_root))
            .then_some(local_root);
        let text = fc_core::nfc::convmv_commands(&folders, local_root, &self.config.server_root);
        let what = match folders.as_slice() {
            [one] => format!(
                "「{}」",
                one.file_name().map_or_else(
                    || one.display().to_string(),
                    |n| n.to_string_lossy().into_owned()
                )
            ),
            many => format!("{} フォルダ", many.len()),
        };
        if fc_mac::copy_text_to_clipboard(&text) {
            self.set_message(
                format!("{what}を NFC に直す convmv のコマンドをコピーしました（サーバーで実行）"),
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

    /// 選択中の項目ごとに、タグと拡張子を除いた名前を既定の検索エンジンで検索する（1件ごとにタブを開く。R-069）。
    fn search_names(&mut self, cx: &mut Context<Self>) {
        for entry in self.selection_entries() {
            let term = finder_ext::search_term(&entry.path, entry.is_dir());
            if !self.open_search(&term, cx) {
                return;
            }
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

    /// サブメニューを開く（項目にマウスを載せたとき・クリックしたとき）。`top` は項目の上端（メニュー内）。
    fn open_submenu(&mut self, kind: SubKind, top: f32, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.context_menu else {
            return;
        };
        if menu.submenu.as_ref().is_some_and(|s| s.kind == kind) {
            return;
        }
        let items = match kind {
            SubKind::OpenWith => {
                // 先頭のファイルを開けるアプリを候補にする
                let first = self.selection_entries().into_iter().find(|e| !e.is_dir());
                let apps = first.map(|f| fc_mac::apps_for(&f.path)).unwrap_or_default();
                SubItems::Apps(apps)
            }
            SubKind::RemoveTag => SubItems::Tags(self.selection_tags()),
            SubKind::AddTag => {
                SubItems::Tags(self.registry.tags.iter().map(|t| t.name.clone()).collect())
            }
        };
        if let Some(menu) = &mut self.context_menu {
            menu.submenu = Some(Submenu { kind, top, items });
        }
        cx.notify();
    }

    fn close_submenu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.context_menu
            && menu.submenu.take().is_some()
        {
            cx.notify();
        }
    }

    /// メニューの項目の一覧。
    fn menu_entries(&self, page: &MenuPage) -> Vec<MenuEntry> {
        let selection = self.selection_entries();
        let count = selection.len();
        let any = count > 0;
        let n = if count > 1 {
            format!("（{count} 項目）")
        } else {
            String::new()
        };
        let mut v = Vec::new();
        // 左ペインのフォルダ: 右ペインの選択項目をここへ移す・写す（R-123）
        if let MenuPage::Place { dest, items } = page {
            let k = items.len();
            let label = |verb: &str| {
                if k > 0 {
                    format!("{verb}（{k} 項目）")
                } else {
                    format!("{verb}（右ペインで項目を選んでください）")
                }
            };
            let (move_items, move_dest) = (items.clone(), dest.clone());
            v.push(MenuEntry::run(
                label("ここに移動"),
                "⌘クリック",
                k > 0,
                move |this, w, cx| {
                    this.menu_subject = None;
                    this.request(
                        fc_core::plan::Request::Move {
                            targets: move_items.clone(),
                            dest: move_dest.clone(),
                        },
                        w,
                        cx,
                    );
                },
            ));
            let (copy_items, copy_dest) = (items.clone(), dest.clone());
            v.push(MenuEntry::run(
                label("ここにコピー"),
                "",
                k > 0,
                move |this, w, cx| {
                    this.menu_subject = None;
                    this.duplicate(copy_items.clone(), copy_dest.clone(), w, cx);
                },
            ));
            v.push(MenuEntry::Separator);
        }
        if let MenuPage::Chip(tag) = page {
            let label = format!("タグ「{}」を除去{n}", self.tag_display(tag));
            let t = tag.clone();
            v.push(MenuEntry::run(label, "", true, move |this, w, cx| {
                this.remove_tags(vec![t.clone()], w, cx)
            }));
            return v;
        }
        let has_files = selection.iter().any(|e| !e.is_dir());
        let any_auto = selection.iter().any(|e| e.is_dir() && e.auto_tag);
        let tags = self.selection_tags();
        // 選択が全てアーカイブなら解凍と変換を出す
        let formats: Vec<Option<Format>> = selection
            .iter()
            .map(|e| (!e.is_dir()).then(|| Format::of(&e.path)).flatten())
            .collect();
        let all_archives = any && formats.iter().all(Option::is_some);
        let all_zip = all_archives && formats.iter().all(|f| *f == Some(Format::Zip));
        let all_rar = all_archives && formats.iter().all(|f| *f == Some(Format::Rar));

        // 新しいフォルダ: 選んだフォルダ（1つ）の中、または表示中のフォルダの中（R-082）
        v.push(MenuEntry::run(
            "新規フォルダ",
            "⌘B",
            self.search.is_none(),
            |this, w, cx| this.new_folder(&NewFolder, w, cx),
        ));
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::run(
            format!("開く{n}"),
            "⌘↓",
            any,
            |this, _, cx| {
                let sel = this.selection_entries();
                this.open_entries(sel, cx);
            },
        ));
        v.push(MenuEntry::sub(
            "このアプリケーションで開く",
            has_files,
            SubKind::OpenWith,
        ));
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::run(
            format!("コピー{n}"),
            "⌘C",
            any,
            |this, _, cx| this.copy_files(cx),
        ));
        v.push(MenuEntry::run(
            format!("カット{n}"),
            "⌘X",
            any,
            |this, w, cx| this.cut_files(&CutFiles, w, cx),
        ));
        // 貼り付け: フォルダを1つ選んでいればその中、それ以外は表示中のフォルダ（R-095）
        v.push(MenuEntry::run(
            "ペースト",
            "⌘V",
            self.clip.is_some() || !fc_mac::files_from_clipboard().is_empty(),
            |this, w, cx| this.paste_files(&PasteFiles, w, cx),
        ));
        v.push(MenuEntry::run(
            format!("ゴミ箱に入れる{n}"),
            "⌘⌫",
            any,
            |this, w, cx| this.trash(&Trash, w, cx),
        ));
        // Finder と同じく「ゴミ箱に入れる」の次（R-135）
        v.push(MenuEntry::run(
            format!("情報を見る{n}"),
            "⌘I",
            any,
            |this, _, cx| this.show_info(cx),
        ));
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::run(
            format!("名前を変更{n}"),
            "Space",
            any,
            |this, w, cx| this.start_rename(&StartRename, w, cx),
        ));
        // 選んでいるフォルダをまとめて開く・閉じる（一覧表示のとき。R-100）
        let dir_rows = self.selected_dir_rows();
        if !dir_rows.is_empty() && self.view_mode == crate::icon_view::ViewMode::List {
            let (open, close) = (dir_rows.clone(), dir_rows);
            v.push(MenuEntry::run("展開", "→", true, move |this, _, cx| {
                this.expand_rows(&open, cx)
            }));
            v.push(MenuEntry::run(
                "折りたたむ",
                "←",
                true,
                move |this, _, cx| this.collapse_rows(&close, cx),
            ));
        }
        v.push(MenuEntry::Separator);
        // 登録済みのタグを付ける（R-101）
        v.push(MenuEntry::sub("タグを追加", any, SubKind::AddTag));
        let all = tags.clone();
        v.push(MenuEntry::run(
            "すべてのタグを除去",
            "",
            !tags.is_empty(),
            move |this, w, cx| this.remove_tags(all.clone(), w, cx),
        ));
        v.push(MenuEntry::sub(
            "タグを除去",
            !tags.is_empty(),
            SubKind::RemoveTag,
        ));
        if any_auto {
            v.push(MenuEntry::Separator);
            for scope in [
                InheritScope::Files,
                InheritScope::Subfolders,
                InheritScope::AllSubfolders,
                InheritScope::Everything,
            ] {
                v.push(MenuEntry::run(
                    scope.label(),
                    "",
                    true,
                    move |this, w, cx| this.inherit_tag(scope, w, cx),
                ));
            }
        }
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::run("zip に圧縮", "", any, |this, w, cx| {
            this.archive_op(ArchiveOp::Compress(Format::Zip), w, cx)
        }));
        v.push(MenuEntry::run("rar に圧縮", "", any, |this, w, cx| {
            this.archive_op(ArchiveOp::Compress(Format::Rar), w, cx)
        }));
        if all_archives {
            v.push(MenuEntry::run("解凍", "", true, |this, w, cx| {
                this.archive_op(ArchiveOp::Extract, w, cx)
            }));
        }
        if all_zip {
            v.push(MenuEntry::run("rar に変換", "", true, |this, w, cx| {
                this.archive_op(ArchiveOp::Convert(Format::Rar), w, cx)
            }));
        }
        if all_rar {
            v.push(MenuEntry::run("zip に変換", "", true, |this, w, cx| {
                this.archive_op(ArchiveOp::Convert(Format::Zip), w, cx)
            }));
        }
        v.push(MenuEntry::Separator);
        v.push(MenuEntry::run(
            "名前をコピー",
            "",
            any,
            |this, _, cx| {
                let text = finder_ext::names_text(&this.selected_paths());
                this.copy_text(text, "名前", cx);
            },
        ));
        v.push(MenuEntry::run(
            "パスをコピー",
            "",
            any,
            |this, _, cx| {
                let text = finder_ext::paths_text(&this.selected_paths());
                this.copy_text(text, "パス", cx);
            },
        ));
        // NFD の名前をサーバーで NFC に直すコマンド（R-103）
        v.push(MenuEntry::run(
            "NFD の名前を直すコマンドをコピー",
            "",
            self.search.is_none(),
            |this, _, cx| this.copy_nfc_commands(cx),
        ));
        let engine = self.search_engine_name();
        v.push(MenuEntry::run(
            format!("名前で検索（{engine}）"),
            "",
            any,
            |this, _, cx| this.search_names(cx),
        ));
        v
    }

    pub(crate) fn render_context_menu(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let theme = *theme;
        let entries = self.menu_entries(&menu.page);
        let viewport = window.viewport_size();
        let (win_w, win_h) = (f32::from(viewport.width), f32::from(viewport.height));
        // メニューの高さを項目から求め、ウィンドウに収まる位置に置く（サブメニューの位置もここから決める）
        let height = entries.iter().map(MenuEntry::height).sum::<f32>() + INSET * 2.0;
        let x = f32::from(menu.position.x)
            .min(win_w - MENU_WIDTH - MARGIN)
            .max(MARGIN);
        let y = if f32::from(menu.position.y) + height > win_h - MARGIN {
            (win_h - height - MARGIN).max(MARGIN)
        } else {
            f32::from(menu.position.y)
        };
        let open_sub = menu.submenu.as_ref().map(|s| s.kind);

        let mut panel = menu_panel(&theme).w(px(MENU_WIDTH)).id("context-menu");
        let mut top = INSET;
        for (ix, entry) in entries.into_iter().enumerate() {
            let h = entry.height();
            match entry {
                MenuEntry::Separator => panel = panel.child(separator(&theme)),
                MenuEntry::Item {
                    label,
                    shortcut,
                    enabled,
                    action,
                } => {
                    let highlighted = matches!(&action, MenuAction::Sub(k) if open_sub == Some(*k));
                    let item_top = top;
                    let mut row = menu_item(("item", ix), &theme, enabled, highlighted)
                        .child(div().flex_1().truncate().child(label));
                    row =
                        match action {
                            MenuAction::Run(f) => row
                                .child(div().text_xs().opacity(0.6).child(shortcut))
                                // 他の項目に移ったらサブメニューを閉じる（Finder と同じ）
                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    if *hovered {
                                        this.close_submenu(cx);
                                    }
                                }))
                                .when(enabled, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        let f = f.clone();
                                        this.run_menu_action(
                                            move |this, w, cx| f(this, w, cx),
                                            window,
                                            cx,
                                        );
                                    }))
                                }),
                            // マウスを載せるとサブメニューを右側に開く（R-056）
                            MenuAction::Sub(kind) => row
                                .child(
                                    gpui::svg()
                                        .path(crate::assets::CHEVRON_PATH)
                                        .size(px(9.0))
                                        .text_color(if highlighted {
                                            theme.selection_fg
                                        } else {
                                            theme.fg_muted
                                        }),
                                )
                                .when(enabled, |d| {
                                    d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        if *hovered {
                                            this.open_submenu(kind, item_top, cx);
                                        }
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.open_submenu(kind, item_top, cx);
                                    }))
                                }),
                        };
                    panel = panel.child(row);
                }
            }
            top += h;
        }

        let sub = menu.submenu.as_ref().map(|sub| {
            let mut panel = menu_panel(&theme)
                .id("context-submenu")
                .w(px(SUBMENU_WIDTH))
                .max_h(px(SUBMENU_MAX_HEIGHT))
                .overflow_y_scroll();
            let count = match &sub.items {
                SubItems::Apps(apps) => apps.len().max(1),
                SubItems::Tags(tags) => tags.len().max(1),
            };
            match &sub.items {
                SubItems::Apps(apps) if apps.is_empty() => {
                    panel = panel.child(
                        menu_item("no-app", &theme, false, false).child("開けるアプリがありません"),
                    );
                }
                SubItems::Apps(apps) => {
                    for (ix, app) in apps.iter().enumerate() {
                        let path = app.path.clone();
                        let label = if app.is_default {
                            format!("{}（デフォルト）", app.name)
                        } else {
                            app.name.clone()
                        };
                        panel = panel.child(
                            menu_item(("app", ix), &theme, true, false)
                                .child(crate::file_icons::icon_element(
                                    self.icon_for_path(
                                        &app.path,
                                        fc_core::listing::EntryKind::Dir,
                                        crate::file_icons::SMALL_ICON_PX,
                                        cx,
                                    ),
                                    gpui::rems(1.0),
                                    None,
                                ))
                                .child(div().flex_1().truncate().child(label))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_context_menu(cx);
                                    this.open_with(path.clone(), cx);
                                })),
                        );
                    }
                }
                SubItems::Tags(tags) => {
                    let adding = sub.kind == SubKind::AddTag;
                    if adding {
                        panel = panel.child(
                            menu_item("new-tag", &theme, true, false)
                                .child(div().flex_1().truncate().child("新規タグ…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    // 新規タグの入力の間も対象を保つ（入力画面を閉じるまで）
                                    let subject = this.menu_subject.take();
                                    this.close_context_menu(cx);
                                    this.menu_subject = subject;
                                    this.open_new_tag(window, cx);
                                })),
                        );
                        if !tags.is_empty() {
                            panel = panel.child(separator(&theme));
                        }
                    }
                    for (ix, tag) in tags.iter().enumerate() {
                        let t = tag.clone();
                        panel = panel.child(
                            menu_item(("tag", ix), &theme, true, false)
                                .child(div().flex_1().truncate().child(self.tag_display(tag)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let t = t.clone();
                                    this.run_menu_action(
                                        move |this, w, cx| {
                                            if adding {
                                                this.add_tags(vec![t], w, cx);
                                            } else {
                                                this.remove_tags(vec![t], w, cx);
                                            }
                                        },
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    }
                }
            }
            // 「タグを追加」は先頭の「新規タグ…」と区切り線の分だけ高い
            let extra = match (&sub.items, sub.kind) {
                (SubItems::Tags(tags), SubKind::AddTag) if tags.is_empty() => 0.0,
                (SubItems::Tags(_), SubKind::AddTag) => ITEM_HEIGHT + SEPARATOR_HEIGHT,
                _ => 0.0,
            };
            let sub_h = (count as f32 * ITEM_HEIGHT + extra + INSET * 2.0).min(SUBMENU_MAX_HEIGHT);
            // 右に入らなければ左に出す
            let sx = if x + MENU_WIDTH - 4.0 + SUBMENU_WIDTH > win_w - MARGIN {
                x - SUBMENU_WIDTH + 4.0
            } else {
                x + MENU_WIDTH - 4.0
            };
            let sy = (y + sub.top - INSET)
                .min(win_h - sub_h - MARGIN)
                .max(MARGIN);
            deferred(
                anchored()
                    .position(gpui::point(px(sx), px(sy)))
                    .child(panel),
            )
            .with_priority(2)
        });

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
                    deferred(anchored().position(gpui::point(px(x), px(y))).child(panel))
                        .with_priority(1),
                )
                .children(sub)
                .into_any_element(),
        )
    }
}

/// メニューの寸法（ピクセル）。項目の高さを固定し、サブメニューの位置を計算で決める。
const MENU_WIDTH: f32 = 260.0;
const SUBMENU_WIDTH: f32 = 240.0;
const SUBMENU_MAX_HEIGHT: f32 = 420.0;
const ITEM_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
/// パネルの上下の内側の余白（枠を含む）。
const INSET: f32 = 6.0;
/// ウィンドウの端から空ける幅。
const MARGIN: f32 = 6.0;

type MenuFn = std::rc::Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// メニューの1行。
enum MenuEntry {
    Item {
        label: String,
        shortcut: &'static str,
        enabled: bool,
        action: MenuAction,
    },
    Separator,
}

enum MenuAction {
    Run(MenuFn),
    Sub(SubKind),
}

impl MenuEntry {
    fn run(
        label: impl Into<String>,
        shortcut: &'static str,
        enabled: bool,
        f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self::Item {
            label: label.into(),
            shortcut,
            enabled,
            action: MenuAction::Run(std::rc::Rc::new(f)),
        }
    }

    fn sub(label: impl Into<String>, enabled: bool, kind: SubKind) -> Self {
        Self::Item {
            label: label.into(),
            shortcut: "",
            enabled,
            action: MenuAction::Sub(kind),
        }
    }

    fn height(&self) -> f32 {
        match self {
            Self::Item { .. } => ITEM_HEIGHT,
            Self::Separator => SEPARATOR_HEIGHT,
        }
    }
}

/// Finder と同じ見た目のメニューの枠（角の大きな丸み、薄い枠と影）。
fn menu_panel(theme: &Theme) -> gpui::Div {
    div()
        .occlude()
        .p(px(INSET - 1.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover_bg)
        .shadow_lg()
        .flex()
        .flex_col()
}

/// メニューの項目。マウスを載せると青地に白字（Finder と同じ）。
fn menu_item(
    id: impl Into<ElementId>,
    theme: &Theme,
    enabled: bool,
    highlighted: bool,
) -> gpui::Stateful<gpui::Div> {
    let theme = *theme;
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .px_2p5()
        .h(px(ITEM_HEIGHT))
        .rounded(px(5.0))
        .text_sm()
        .text_color(if !enabled {
            theme.fg_muted.opacity(0.6)
        } else if highlighted {
            theme.selection_fg
        } else {
            theme.fg
        })
        .when(highlighted, |d| d.bg(theme.selection))
        .when(enabled && !highlighted, |d| {
            d.hover(move |s| s.bg(theme.selection).text_color(theme.selection_fg))
        })
}

fn separator(theme: &Theme) -> gpui::Div {
    div()
        .flex_shrink_0()
        .h(px(SEPARATOR_HEIGHT))
        .px_2p5()
        .flex()
        .items_center()
        .child(div().w_full().h(px(1.0)).bg(theme.border))
}

/// 取り消した処理が作ったアーカイブや解凍先を消す（直前に新しく作った物だけを渡すこと）。
fn remove_created(path: &Path) {
    let _ = if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}
