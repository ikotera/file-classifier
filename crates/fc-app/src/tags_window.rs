//! タグとエイリアスの管理のウィンドウ（R-089・R-090・R-110）。
//!
//! 左ペインの Tags の区分の代わりに、別のウィンドウ（メニューの「タグの管理…」・⌘T・左ペインの下のタグのボタン）で管理する。
//!
//! - 各行: つまみ（ドラッグで並べ替え）、付与のショートカット（クリックして次に押したキーを割り当てる）、
//!   タグ名、エイリアス、「一覧」（そのタグの項目をメインウィンドウに一覧）、「削除」（登録から外す）。
//! - タグ名・エイリアスの変更は「保存」（入力欄で Enter）で反映する。並べ替え・ショートカット・削除・追加は
//!   すぐ反映する。
//! - 「選んだフォルダのタグを追加」: メインウィンドウで選んだフォルダ（無ければ表示中のフォルダ）のタグを
//!   登録し、フォルダ名（タグを除いた部分）をエイリアスにする。タグが複数あれば、どのタグに紐付けるかを
//!   このウィンドウで尋ねる。
//! - タグ名・エイリアスの変更は、実際のファイル・フォルダの名前にも反映する（R-120）。タグ名を変えたら、
//!   索引でそのタグの付いた項目を探してタグを置き換え、エイリアスを変えたら、そのタグを名付けたフォルダ
//!   （タグが1つだけで、親から継承していない物）の名前を変える。どちらもメインウィンドウの確認画面を通し、
//!   ⌘Z で戻せる。登録したエイリアスとフォルダ名が違うなどの矛盾は、行の下に ⚠ で知らせる。
//! - 「タグ名順」「エイリアス順」で並べ替える（R-119）。
//! - 登録の正本はメインウィンドウ（[`Workspace`]）の `registry`。変わったら行を作り直す。

use std::path::PathBuf;

use fc_core::plan::Request;
use fc_core::tag::TagName;
use gpui::{
    AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::FluentBuilder, px,
    size,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::workspace::{KeySlot, Workspace, shortcut_label};

pub(crate) struct TagsWindow {
    workspace: WeakEntity<Workspace>,
    /// メインウィンドウ（名前の変更を頼む。確認画面はそちらに出る）。
    main: WindowHandle<Workspace>,
    focus: FocusHandle,
    rows: Vec<Row>,
    new_tag: Entity<TextInput>,
    new_alias: Entity<TextInput>,
    /// ショートカットの入力待ちの行。
    capturing: Option<usize>,
    /// エイリアスを紐付けるタグの問い合わせ（タグが複数のフォルダ。先頭を尋ねている）。
    queue: Vec<(String, Vec<TagName>)>,
    message: Option<(String, bool)>,
    /// 行を作ったときの登録。変わったら作り直す。
    snapshot: Vec<TagData>,
    /// 前に読んだときの登録（タグ名・エイリアス・キー）と索引の版。同じなら索引から警告を求め直さない。
    seen: (Vec<RegistryKey>, u64),
}

/// 登録の変化を見るための、タグ名・エイリアス・付与のキー。
type RegistryKey = (TagName, Option<String>, Option<String>);

/// 1つのタグの登録と、今の表示名・矛盾の警告。
/// メインウィンドウの更新中に開くことがあるので、ウィンドウを作る前・描画の前にまとめて読んでおく
/// （更新中の Workspace を読むと GPUI が止まる）。
#[derive(Clone, PartialEq)]
struct TagData {
    name: TagName,
    alias: Option<String>,
    key: Option<String>,
    /// 今の表示名（エイリアスが無いときのフォルダ名など）。
    shown: Option<String>,
    /// 登録したエイリアスと、そのタグを名付けたフォルダの名前が違うなどの矛盾（R-120）。
    warning: Option<String>,
    /// フォルダの名前をエイリアスに合わせる名前の変更（パス, 新しい名前（タグと拡張子を除く））。
    fix: Vec<(PathBuf, String)>,
    /// 警告に関わるフォルダ（青字で出し、クリックで開く。R-125）。
    folders: Vec<PathBuf>,
}

struct Row {
    name: TagName,
    alias: Option<String>,
    key: Option<String>,
    /// 今の表示名（エイリアスが無いとき）。
    shown: Option<String>,
    warning: Option<String>,
    fix: Vec<(PathBuf, String)>,
    folders: Vec<PathBuf>,
    tag_input: Entity<TextInput>,
    alias_input: Entity<TextInput>,
}

/// ドラッグ中の行（並べ替え）。
#[derive(Clone)]
struct TagDrag {
    ix: usize,
    label: SharedString,
}

impl Render for TagDrag {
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
    /// タグの管理のウィンドウを開く（開いていれば前に出す。R-110）。
    pub(crate) fn open_tags_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        if let Some(handle) = self.tags_window
            && handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        {
            return;
        }
        let workspace = cx.entity().downgrade();
        let folder = self.current_folder_base();
        let initial = self.tag_rows_data();
        let bounds = Bounds::centered(None, size(px(720.0), px(560.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("タグの管理".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(520.0), px(360.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let new_tag = new_input("新しいタグ（例: wk）", "", window, cx);
                    // エイリアスの既定は表示中のフォルダの名前（R-107）
                    let new_alias = new_input("エイリアス（例: 仕事）", &folder, window, cx);
                    let mut this = TagsWindow {
                        workspace: workspace.clone(),
                        main,
                        seen: (Vec::new(), u64::MAX),
                        focus: cx.focus_handle(),
                        rows: Vec::new(),
                        new_tag,
                        new_alias,
                        capturing: None,
                        queue: Vec::new(),
                        message: None,
                        snapshot: Vec::new(),
                    };
                    if let Some(ws) = workspace.upgrade() {
                        cx.observe_in(&ws, window, |this, _, window, cx| this.sync(window, cx))
                            .detach();
                    }
                    this.apply(initial, window, cx);
                    window.focus(&this.new_tag.read(cx).focus_handle(cx));
                    this
                })
            },
        );
        match opened {
            Ok(handle) => self.tags_window = Some(handle),
            Err(e) => self.set_message(format!("タグの管理の画面を開けません: {e}"), true, cx),
        }
    }
}

/// このウィンドウの入力欄。Enter で保存、Esc でウィンドウを閉じる。
fn new_input(
    placeholder: &'static str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<TagsWindow>,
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
        |this, input, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Submit => {
                // 新しいタグの欄の Enter は追加、それ以外は保存
                if *input == this.new_tag || *input == this.new_alias {
                    this.add_new(window, cx);
                } else {
                    this.save(window, cx);
                }
            }
            TextInputEvent::Cancel => window.remove_window(),
            TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
        },
    )
    .detach();
    input
}

impl TagsWindow {
    /// 登録が変わっていたら行を作り直す（同じタグ・エイリアスの行は入力欄をそのまま使う）。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let ws = ws.read(cx);
        // メインウィンドウは進み具合の表示などで頻繁に描き直すので、登録と索引が変わったときだけ求め直す
        let seen = (
            ws.registry
                .tags
                .iter()
                .map(|t| (t.name.clone(), t.alias.clone(), t.add_key.clone()))
                .collect(),
            ws.idx.revision,
        );
        if seen == self.seen {
            return;
        }
        let now = ws.tag_rows_data();
        self.seen = seen;
        self.apply(now, window, cx);
    }

    fn apply(&mut self, now: Vec<TagData>, window: &mut Window, cx: &mut Context<Self>) {
        if now == self.snapshot {
            return;
        }
        let mut old = std::mem::take(&mut self.rows);
        for d in &now {
            let (name, alias) = (&d.name, &d.alias);
            let reuse = old
                .iter()
                .position(|r| r.name == *name && r.alias == *alias)
                .map(|i| old.remove(i));
            let row = match reuse {
                Some(mut r) => {
                    r.key = d.key.clone();
                    r.shown = d.shown.clone();
                    r.warning = d.warning.clone();
                    r.fix = d.fix.clone();
                    r.folders = d.folders.clone();
                    r
                }
                None => Row {
                    name: name.clone(),
                    alias: alias.clone(),
                    key: d.key.clone(),
                    shown: d.shown.clone(),
                    warning: d.warning.clone(),
                    fix: d.fix.clone(),
                    folders: d.folders.clone(),
                    tag_input: new_input("タグ名", name.as_str(), window, cx),
                    alias_input: new_input(
                        "エイリアス",
                        alias.as_deref().unwrap_or_default(),
                        window,
                        cx,
                    ),
                },
            };
            self.rows.push(row);
        }
        self.snapshot = now;
        self.capturing = None;
        cx.notify();
    }

    fn set_message(&mut self, text: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.message = Some((text.into(), is_error));
        cx.notify();
    }

    /// 入力欄の内容で登録を差し替える。`extra` は新しく足す行（タグ名・エイリアスの入力）。
    /// タグ名・エイリアスを変えた行は、ファイル・フォルダの名前に反映する（R-120）。
    fn commit(&mut self, extra: Option<(String, String)>, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.workspace.upgrade() else {
            return false;
        };
        let read = |e: &Entity<TextInput>| e.read(cx).content().trim().to_owned();
        let mut raw: Vec<(Option<TagName>, String, String)> = self
            .rows
            .iter()
            .map(|r| {
                (
                    Some(r.name.clone()),
                    read(&r.tag_input),
                    read(&r.alias_input),
                )
            })
            .collect();
        if let Some((tag, alias)) = extra {
            raw.push((None, tag, alias));
        }
        let result = ws.update(cx, |ws, cx| {
            let mut rows = Vec::new();
            for (before, tag, alias) in raw {
                if tag.is_empty() {
                    continue;
                }
                let name = ws.parse_tag_input(&tag)?;
                if before.is_none() && ws.registry.tags.iter().any(|t| t.name == name) {
                    return Err(format!("タグ {name} は登録済みです"));
                }
                // 新しいタグは、既存のタグ・エイリアスと矛盾しないか確かめる（R-124）
                if before.is_none() {
                    ws.check_new_tag(&name, &alias)?;
                }
                rows.push((before, name, Some(alias)));
            }
            // 名前を変えたタグの付いた項目と、エイリアスを変えたタグを名付けたフォルダ（変える前に求める）
            let pairs: Vec<(TagName, TagName)> = rows
                .iter()
                .filter_map(|(b, n, _)| b.clone().filter(|b| b != n).map(|b| (b, n.clone())))
                .collect();
            let mut targets: Vec<PathBuf> = pairs
                .iter()
                .flat_map(|(from, _)| ws.idx.index.exact(from))
                .collect();
            targets.sort();
            targets.dedup();
            let named = ws.named_folders();
            let mut folder_renames = Vec::new();
            for (before, _, alias) in &rows {
                let (Some(b), Some(alias)) = (before, alias.as_deref().filter(|a| !a.is_empty()))
                else {
                    continue;
                };
                let old = ws.tag_alias(b);
                if old.as_deref() == Some(alias) {
                    continue;
                }
                for (path, base) in named.get(b).into_iter().flatten() {
                    if old.as_deref() == Some(base.as_str()) {
                        folder_renames.push((path.clone(), alias.to_owned()));
                    }
                }
            }
            let mut next = ws.registry.clone();
            next.replace_tags(&rows)?;
            ws.registry = next;
            ws.capturing = None;
            ws.save_registry(cx);
            cx.notify();
            Ok((rows.len(), pairs, targets, folder_renames))
        });
        let (n, pairs, targets, folder_renames) = match result {
            Ok(r) => r,
            Err(e) => {
                self.set_message(e, true, cx);
                return false;
            }
        };
        let mut text = format!("タグを保存しました（{n} 件）");
        let request = if !pairs.is_empty() && !targets.is_empty() {
            text += &format!(
                "。{} 件の名前のタグを置き換えます（メインウィンドウで確認）",
                targets.len()
            );
            if !folder_renames.is_empty() {
                text += "。フォルダ名をエイリアスに合わせるのは、置き換えの後に「フォルダ名を合わせる」で行います";
            }
            Some(Request::ReplaceTags { targets, pairs })
        } else if !folder_renames.is_empty() {
            text += &format!(
                "。エイリアスに合わせて {} 個のフォルダの名前を変えます（メインウィンドウで確認）",
                folder_renames.len()
            );
            Some(Request::RenameMany {
                items: folder_renames,
            })
        } else {
            None
        };
        self.set_message(text, false, cx);
        if let Some(request) = request {
            self.request(request, cx);
        }
        true
    }

    /// メインウィンドウに名前の変更を頼む（確認画面・取り消しはほかの操作と同じ）。
    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        let result = self.main.update(cx, |ws, window, cx| {
            window.activate_window();
            ws.force_preview = true;
            ws.request(request, window, cx);
        });
        if result.is_err() {
            self.set_message("メインウィンドウが見つかりません", true, cx);
        }
    }

    /// メインウィンドウでフォルダを開く（R-125）。
    fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.main
            .update(cx, |ws, window, cx| {
                window.activate_window();
                ws.reveal(&path, cx);
            })
            .ok();
    }

    /// 「フォルダ名を合わせる」: タグを名付けたフォルダの名前を、登録したエイリアスにする（R-120）。
    fn apply_fix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(fix) = self
            .rows
            .get(ix)
            .map(|r| r.fix.clone())
            .filter(|f| !f.is_empty())
        else {
            return;
        };
        self.request(Request::RenameMany { items: fix }, cx);
    }

    /// タグ名順・エイリアス順に並べる（すぐ反映。R-119）。
    fn sort(&mut self, by_alias: bool, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                let key = |ws: &Workspace, t: &fc_core::registry::TagEntry| {
                    if by_alias {
                        ws.tag_alias(&t.name)
                            .unwrap_or_else(|| t.name.to_string())
                            .to_lowercase()
                    } else {
                        t.name.to_string()
                    }
                };
                let mut tags = ws.registry.tags.clone();
                tags.sort_by_cached_key(|t| key(ws, t));
                ws.registry.tags = tags;
                ws.capturing = None;
                ws.save_registry(cx);
                cx.notify();
            });
        }
        self.set_message(
            if by_alias {
                "エイリアス順に並べました"
            } else {
                "タグ名順に並べました"
            },
            false,
            cx,
        );
    }

    /// 「保存」: タグ名・エイリアスの変更を反映する。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 自分で変えた行も作り直すため、保存の前の状態は捨てる
        if self.commit(None, cx) {
            self.snapshot.clear();
            self.seen.1 = u64::MAX;
            self.rows.clear();
            self.sync(window, cx);
        }
    }

    /// 「追加」: 新しいタグの欄の内容を登録する（ほかの行の変更も一緒に保存する）。
    fn add_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tag = self.new_tag.read(cx).content().trim().to_owned();
        let alias = self.new_alias.read(cx).content().trim().to_owned();
        if tag.is_empty() {
            return self.set_message("新しいタグの名前を入れてください", true, cx);
        }
        if self.commit(Some((tag, alias)), cx) {
            for input in [&self.new_tag, &self.new_alias] {
                input.update(cx, |i, cx| i.set_content("", 0..0, cx));
            }
            window.focus(&self.new_tag.read(cx).focus_handle(cx));
            self.snapshot.clear();
            self.seen.1 = u64::MAX;
            self.rows.clear();
            self.sync(window, cx);
        }
    }

    /// 行を登録から外す（すぐ反映）。
    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if ix < ws.registry.tags.len() {
                    ws.registry.tags.remove(ix);
                    ws.capturing = None;
                    ws.save_registry(cx);
                    cx.notify();
                }
            });
        }
    }

    /// 行を並べ替える（すぐ反映）。
    fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                if fc_core::registry::Registry::move_item(&mut ws.registry.tags, from, to) {
                    ws.capturing = None;
                    ws.save_registry(cx);
                    cx.notify();
                }
            });
        }
    }

    /// 「一覧」: そのタグの項目をメインウィンドウに一覧する。
    fn show_tag(&mut self, tag: TagName, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| ws.open_tag(tag, cx));
        }
    }

    fn start_capture(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.capturing = Some(ix);
        window.focus(&self.focus);
        self.set_message(
            "割り当てるキーを押してください（Esc で中止、Delete で解除）",
            false,
            cx,
        );
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.capturing.take() else {
            return;
        };
        cx.stop_propagation();
        let pressed = &event.keystroke;
        let key = match pressed.key.as_str() {
            "escape" => return self.set_message("ショートカットの変更を取り消しました", false, cx),
            "backspace" | "delete" => None,
            _ => Some(pressed.unparse()),
        };
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        match ws.update(cx, |ws, cx| ws.try_assign_key(KeySlot::TagAdd(ix), key, cx)) {
            Ok(text) => self.set_message(text, false, cx),
            Err(text) => self.set_message(text, true, cx),
        }
    }

    /// 「選んだフォルダのタグを追加」（R-090）。
    fn add_folder_tags(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let (text, is_error, queue) = ws.update(cx, |ws, cx| ws.register_folder_tags(cx));
        self.queue.extend(queue);
        self.set_message(text, is_error, cx);
    }

    /// エイリアスを紐付けるタグを選んだとき（`None` なら紐付けない）。
    fn choose_alias(&mut self, tag: Option<TagName>, cx: &mut Context<Self>) {
        if self.queue.is_empty() {
            return;
        }
        let (alias, _) = self.queue.remove(0);
        if let Some(tag) = tag
            && let Some(ws) = self.workspace.upgrade()
        {
            ws.update(cx, |ws, cx| {
                ws.registry.set_alias(&tag, Some(&alias));
                ws.save_registry(cx);
                cx.notify();
            });
            self.set_message(
                format!("「{alias}」を {tag} のエイリアスにしました"),
                false,
                cx,
            );
        }
        cx.notify();
    }
}

impl Workspace {
    /// タグを名付けたフォルダ（タグが1つだけで、親から継承していない物）と、その名前（タグを除く）。
    pub(crate) fn named_folders(
        &self,
    ) -> std::collections::BTreeMap<TagName, Vec<(PathBuf, String)>> {
        let inherited = |dir: &std::path::Path, tag: &TagName| {
            dir.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .and_then(|n| fc_core::TaggedName::parse(n, true))
                .is_some_and(|p| p.tags.contains(tag))
        };
        self.idx
            .index
            .single_tag_folders()
            .into_iter()
            .map(|(tag, dirs)| {
                // ゴミ箱の中の物と、もう無い物（消した・動かした）は矛盾の判定に入れない（R-126）
                let named = dirs
                    .into_iter()
                    .filter(|d| !fc_core::index::in_trash(d, &self.config.network_trash))
                    .filter(|d| !inherited(d, &tag))
                    .filter(|d| d.is_dir())
                    .filter_map(|d| {
                        let name = d.file_name()?.to_str()?.to_owned();
                        let base = fc_core::TaggedName::parse(&name, true)?
                            .base
                            .trim()
                            .to_owned();
                        (!base.is_empty()).then_some((d, base))
                    })
                    .collect();
                (tag, named)
            })
            .collect()
    }

    /// タグの管理のウィンドウに出す登録の一覧と、矛盾の警告（R-120）。
    fn tag_rows_data(&self) -> Vec<TagData> {
        let named = self.named_folders();
        self.registry
            .tags
            .iter()
            .map(|t| {
                let folders = named.get(&t.name).map(Vec::as_slice).unwrap_or_default();
                let (warning, fix) = match t.alias.as_deref() {
                    Some(alias) => {
                        let bad: Vec<&(PathBuf, String)> =
                            folders.iter().filter(|(_, b)| b != alias).collect();
                        if bad.is_empty() {
                            (None, Vec::new())
                        } else {
                            let mut names: Vec<&str> = bad.iter().map(|(_, b)| b.as_str()).collect();
                            names.sort();
                            names.dedup();
                            (
                                Some(format!(
                                    "フォルダ名「{}」がエイリアスと違います（{} 個）",
                                    names.join("」「"),
                                    bad.len()
                                )),
                                bad.iter().map(|(p, _)| (p.clone(), alias.to_owned())).collect(),
                            )
                        }
                    }
                    None => {
                        let mut names: Vec<&str> = folders.iter().map(|(_, b)| b.as_str()).collect();
                        names.sort();
                        names.dedup();
                        let warning = (names.len() > 1).then(|| {
                            format!(
                                "このタグのフォルダ名が複数あります（「{}」）。エイリアスを決めてください",
                                names.join("」「")
                            )
                        });
                        (warning, Vec::new())
                    }
                };
                let involved: Vec<PathBuf> = if warning.is_some() {
                    match t.alias.as_deref() {
                        Some(alias) => folders
                            .iter()
                            .filter(|(_, b)| b != alias)
                            .map(|(p, _)| p.clone())
                            .collect(),
                        None => folders.iter().map(|(p, _)| p.clone()).collect(),
                    }
                } else {
                    Vec::new()
                };
                TagData {
                    folders: involved,
                    name: t.name.clone(),
                    alias: t.alias.clone(),
                    key: t.add_key.clone(),
                    shown: self.tag_alias(&t.name),
                    warning,
                    fix,
                }
            })
            .collect()
    }

    /// 選んだフォルダ（無ければ表示中のフォルダ）のタグを登録し、タグが1つのフォルダは名前をエイリアスにする。
    /// 結果の説明と、タグが複数でエイリアスを紐付けるタグを尋ねるフォルダ（名前・タグ）を返す（R-090）。
    pub(crate) fn register_folder_tags(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (String, bool, Vec<(String, Vec<TagName>)>) {
        let mut dirs: Vec<PathBuf> = self
            .selection_entries()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect();
        if dirs.is_empty() {
            dirs.push(self.current.clone());
        }
        let (mut added, mut aliased) = (0, 0);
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
        cx.notify();
        let mut text = format!("タグを {added} 件登録し、エイリアスを {aliased} 件付けました");
        if !untagged.is_empty() {
            text += &format!("（タグの無いフォルダ: {}）", untagged.join("、"));
        }
        (text, !untagged.is_empty() && added == 0, queue)
    }
}

impl Focusable for TagsWindow {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TagsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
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
        let button = |id: (&'static str, usize), label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(primary, |d| {
                    d.bg(theme.selection).text_color(theme.selection_fg)
                })
                .when(!primary, |d| {
                    d.border_1()
                        .border_color(theme.border)
                        .bg(theme.button_bg)
                        .hover(|s| s.bg(theme.hover))
                })
                .child(label)
        };

        let mut list = div()
            .id("tags-list")
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.rows.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child("登録したタグはまだありません"),
            );
        }
        for (ix, row) in self.rows.iter().enumerate() {
            let capturing = self.capturing == Some(ix);
            let key_text = if capturing {
                "キー…".to_owned()
            } else {
                row.key
                    .as_deref()
                    .map_or_else(|| "－".to_owned(), shortcut_label)
            };
            // エイリアスが空のときは、今の表示名（フォルダ名や語彙の label）を薄く添える
            let shown = row.alias.is_none().then(|| row.shown.clone()).flatten();
            let label: SharedString = row
                .alias
                .clone()
                .unwrap_or_else(|| row.name.to_string())
                .into();
            let show = row.name.clone();
            list = list.child(
                div()
                    .id(("tag-row", ix))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .rounded_md()
                    .can_drop(|value, _, _| value.downcast_ref::<TagDrag>().is_some())
                    .drag_over::<TagDrag>(move |s, _, _, _| {
                        s.bg(theme.hover).border_t_2().border_color(theme.selection)
                    })
                    .on_drop(
                        cx.listener(move |this, d: &TagDrag, _, cx| this.reorder(d.ix, ix, cx)),
                    )
                    // つまみ: ドラッグで並べ替え
                    .child(
                        div()
                            .id(("tag-grip", ix))
                            .flex_shrink_0()
                            .px_1()
                            .text_color(theme.fg_muted)
                            .cursor_grab()
                            .child("⋮⋮")
                            .on_drag(TagDrag { ix, label }, |d, _, _, cx| cx.new(|_| d.clone())),
                    )
                    .child(
                        div()
                            .id(("tag-key", ix))
                            .flex_shrink_0()
                            .min_w(px(36.0))
                            .px_1()
                            .flex()
                            .justify_center()
                            .rounded_sm()
                            .border_1()
                            .border_color(if capturing {
                                theme.selection
                            } else {
                                theme.border
                            })
                            .text_xs()
                            .text_color(theme.fg_muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.hover))
                            .child(key_text)
                            .tooltip(crate::chrome::Tooltip::text(
                                "クリック: 付与のショートカットを変更",
                                None,
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_capture(ix, window, cx)
                            })),
                    )
                    .child(field(&row.tag_input, Some(90.0)))
                    .child(field(&row.alias_input, None))
                    .when_some(shown, |d, s| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(120.0))
                                .truncate()
                                .text_xs()
                                .text_color(theme.fg_muted)
                                .child(format!("表示: {s}")),
                        )
                    })
                    .child(button(("tag-show", ix), "一覧", false).on_click(
                        cx.listener(move |this, _, _, cx| this.show_tag(show.clone(), cx)),
                    ))
                    .child(
                        button(("tag-remove", ix), "削除", false)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(ix, cx))),
                    ),
            );
            // 矛盾があれば行の下に赤字で出し、直せるものは「フォルダ名を合わせる」を出す（R-120）
            if let Some(warning) = row.warning.clone() {
                let fixable = !row.fix.is_empty();
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(66.0))
                        .text_xs()
                        .child(div().text_color(gpui::red()).child(format!("⚠ {warning}")))
                        // 関わるフォルダは青字で、クリックするとメインウィンドウで開く（R-125）
                        .children(row.folders.iter().take(5).enumerate().map(|(k, path)| {
                            let target = path.clone();
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            div()
                                .id(SharedString::from(format!("tag-folder:{ix}:{k}")))
                                .text_color(gpui::blue())
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(format!("📁 {name}"))
                                .tooltip(crate::chrome::Tooltip::text(
                                    format!("クリックで開く: {}", path.display()),
                                    None,
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal(target.clone(), cx)
                                }))
                        }))
                        .when(fixable, |d| {
                            d.child(
                                button(("tag-fix", ix), "フォルダ名を合わせる", false).on_click(
                                    cx.listener(move |this, _, _, cx| this.apply_fix(ix, cx)),
                                ),
                            )
                        }),
                );
            }
        }

        // タグが複数のフォルダのエイリアスの問い合わせ
        let choice = self.queue.first().map(|(alias, tags)| {
            let mut options = div().flex().flex_wrap().gap_1();
            for (k, tag) in tags.iter().enumerate() {
                let t = tag.clone();
                options = options.child(
                    button(("alias-choice", k), "", false)
                        .child(tag.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_alias(Some(t.clone()), cx)
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.selection)
                .child(div().text_sm().child(format!(
                    "フォルダ名「{alias}」には複数のタグがあります。どのタグのエイリアスにしますか。"
                )))
                .child(
                    options.child(
                        button(("alias-none", 0), "紐付けない", false)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_alias(None, cx))),
                    ),
                )
        });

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
            .id("tags-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(theme.sidebar_bg)
            .text_color(theme.fg)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pl(px(22.0))
                    .child(header("キー", Some(44.0)))
                    .child(header("タグ", Some(98.0)))
                    .child(header("エイリアス（表示名・入力に使える）", None)),
            )
            .child(list)
            .children(choice)
            .child(div().h(px(1.0)).flex_shrink_0().bg(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&self.new_tag, Some(110.0)))
                    .child(field(&self.new_alias, None))
                    .child(
                        button(("tags-add", 0), "追加", false)
                            .on_click(cx.listener(|this, _, window, cx| this.add_new(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .min_h(px(16.0))
                    .map(|d| match &self.message {
                        Some((text, true)) => d.text_color(gpui::red()).child(text.clone()),
                        Some((text, false)) => d.text_color(theme.fg_muted).child(text.clone()),
                        None => d.text_color(theme.fg_muted).child(
                            "タグは英小文字で始まる2文字（日付は y26・r08 のように3文字）。タグ名・エイリアスを変えると、ファイル・フォルダの名前も変えます（確認画面を出します）",
                        ),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button(("tags-folder", 0), "選んだフォルダのタグを追加", false)
                            .tooltip(crate::chrome::Tooltip::text(
                                "メインウィンドウで選んだフォルダ（無ければ表示中のフォルダ）のタグを、フォルダ名をエイリアスにして追加",
                                None,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.add_folder_tags(cx))),
                    )
                    // タグ名順・エイリアス順に並べる（R-119）
                    .child(
                        button(("tags-sort-name", 0), "タグ名順", false)
                            .on_click(cx.listener(|this, _, _, cx| this.sort(false, cx))),
                    )
                    .child(
                        button(("tags-sort-alias", 0), "エイリアス順", false)
                            .on_click(cx.listener(|this, _, _, cx| this.sort(true, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        button(("tags-close", 0), "閉じる（Esc）", false)
                            .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    )
                    .child(
                        button(("tags-save", 0), "保存（Enter）", true)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
