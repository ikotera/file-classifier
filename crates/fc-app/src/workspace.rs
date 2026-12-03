//! メインウィンドウ: ツールバー、左ペイン（登録済フォルダ・タグ・場所）、右ペイン（フォルダツリー）、
//! ステータスバー、確認画面などのダイアログ。
//!
//! 無操作時に CPU を使わないよう、再描画（`cx.notify()`）は状態が変わったときだけ呼ぶ。
//! ファイル監視も持たない（nohrs で起きたフィードバックループの教訓。PLAN.md §1.3）。
//! アプリ内の操作の後は、展開状態と選択を保ったまま読み直す。

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use fc_core::autotag;
use fc_core::config::{Config, DataDir};
use fc_core::exclude::Exclusions;
use fc_core::exec::{self, Outcome};
use fc_core::journal::Journal;
use fc_core::listing::{Entry, list_dir_with};
use fc_core::plan::{Plan, Planner, Request};
use fc_core::registry::Registry;
use fc_core::search::{self, Query};
use fc_core::tag::TagName;
use fc_core::vocab::Vocabulary;
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, actions, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{Theme, tag_color};
use crate::tree::{SortKey, Tree, compare_entries};
use crate::ui_state::Col;

actions!(
    fc,
    [
        MoveUp,
        MoveDown,
        ExtendUp,
        ExtendDown,
        Expand,
        Collapse,
        OpenSelected,
        GoBack,
        GoForward,
        GoParent,
        SelectAll,
        Refresh,
        Undo,
        Confirm,
        Dismiss,
        CancelJob,
        RestoreBlock,
        Trash,
        StartRename,
        CopyFiles,
        CutFiles,
        PasteFiles,
        NewFolder,
        FocusSearch,
        TogglePreview,
        ViewList,
        ViewIcons,
        ToggleHidden,
        RebuildIndex,
        OpenSettings,
        OpenTags,
        ShowVersion,
        GetInfo
    ]
);

/// 組み込みのキー割り当て。同じ一覧から、登録ショートカットに使えないキー（[`BUILTIN_KEYS`]）を作る。
macro_rules! builtin_keys {
    ($($key:literal => $action:expr),* $(,)?) => {
        /// 組み込みの操作に割り当て済みで、登録ショートカットには使えないキー。
        /// Space は名前の変更に使う（R-061。入力欄で空白や変換を妨げないよう、キー割り当てではなく
        /// `on_key_down` で受け取る）。
        pub const BUILTIN_KEYS: &[&str] = &[$($key),*, "cmd-q", "space"];

        pub fn bind_keys(cx: &mut gpui::App) {
            let dialog = Some(DIALOG_CONTEXT);
            cx.bind_keys([
                gpui::KeyBinding::new("enter", Confirm, dialog),
                gpui::KeyBinding::new("escape", Dismiss, dialog),
                // 名前の変更画面で、外へドラッグして消したブロックを戻す（R-068）
                gpui::KeyBinding::new("ctrl-z", RestoreBlock, dialog),
                gpui::KeyBinding::new("cmd-z", RestoreBlock, dialog),
            ]);
            let ctx = Some(CONTEXT);
            cx.bind_keys([$(gpui::KeyBinding::new($key, $action, ctx)),*]);
        }
    };
}

builtin_keys! {
    "up" => MoveUp,
    "down" => MoveDown,
    "shift-up" => ExtendUp,
    "shift-down" => ExtendDown,
    "right" => Expand,
    "left" => Collapse,
    "cmd-down" => OpenSelected,
    "cmd-o" => OpenSelected,
    "cmd-[" => GoBack,
    "cmd-]" => GoForward,
    "cmd-up" => GoParent,
    "cmd-a" => SelectAll,
    "cmd-r" => Refresh,
    "cmd-z" => Undo,
    "cmd-backspace" => Trash,
    // Finder の「情報を見る」（R-135）
    "cmd-i" => GetInfo,
    "cmd-c" => CopyFiles,
    // カット・ペースト（Windows と同じ。R-095）
    "cmd-x" => CutFiles,
    "cmd-v" => PasteFiles,
    // 新しいフォルダ（選んだフォルダの中、または表示中のフォルダの中。R-082）
    "cmd-b" => NewFolder,
    "cmd-f" => FocusSearch,
    "cmd-1" => ViewList,
    "cmd-2" => ViewIcons,
    "cmd-shift-." => ToggleHidden,
    // 隠しファイルの表示の切り替え（ツールバーの目のボタン。R-093）
    "cmd-g" => ToggleHidden,
    "cmd-," => OpenSettings,
    // タグとエイリアスの管理のウィンドウ（R-110）
    "cmd-t" => OpenTags,
    // Quick Look ペイン（R-118。⌘Q は終了のまま）
    "cmd-w" => TogglePreview,
    // 圧縮・解凍などの実行中の処理を止める（Esc でも止まる。R-065）
    "cmd-." => CancelJob,
    // Enter は確認画面では「実行」、それ以外では名前変更（Finder と同じ。名前変更は Space でも始める。R-061）
    "enter" => Confirm,
    "escape" => Dismiss,
}

/// 左ペインでショートカットを入力中の項目（R-004）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySlot {
    Folder(usize),
    TagAdd(usize),
    TagRemove(usize),
}

/// キー操作の文脈名（main.rs のキー割り当てと対応）。
pub const CONTEXT: &str = "Workspace";
/// ショートカット入力中の文脈名。組み込みの割り当てを持たないので、全てのキーが入力として届く。
const CAPTURE_CONTEXT: &str = "CapturingShortcut";
/// 確認画面のキー操作の文脈名。
pub const DIALOG_CONTEXT: &str = "Dialog";

/// 行の高さ（rem。文字の基準の大きさに比例する。R-026）。
pub(crate) const ROW_REMS: f32 = 1.5;
const INDENT: f32 = 16.0;

/// 開いているダイアログ。
pub(crate) enum Dialog {
    /// 実行前の確認（§6.2 プレビュー）。
    Preview(Plan),
    /// 右クリックの「タグを追加 ▸ 新規タグ…」の入力（R-102）。
    NewTag(Box<crate::tags_editor::NewTagForm>),
    /// 設定画面（R-026・R-069）。
    Settings(Box<crate::search_engines::SettingsState>),
}

pub struct Workspace {
    pub(crate) focus: FocusHandle,
    pub(crate) dialog_focus: FocusHandle,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) config: Arc<Config>,
    pub(crate) vocab: Arc<Vocabulary>,
    pub(crate) data: DataDir,
    pub(crate) journal: Journal,
    pub(crate) registry: Registry,
    /// 右ペインに表示しているフォルダ。
    pub(crate) current: PathBuf,
    /// 戻る・進むの履歴。フォルダとタグの一覧（仮想フォルダ）を同じように扱う（R-034）。
    back: Vec<Place>,
    forward: Vec<Place>,
    pub(crate) tree: Tree,
    /// 読み込みの世代。古い読み込み結果を捨てるために使う。
    pub(crate) generation: u64,
    pub(crate) loading: bool,
    /// 計画・実行の最中（重ねて実行しない）。
    pub(crate) busy: bool,
    /// 一覧の空いている所をクリックして、表示中のフォルダ自体を選んでいるか（R-081）。
    pub(crate) folder_selected: bool,
    /// 次に読み直したときに選ぶ項目（圧縮・解凍で作った物、新しいフォルダ。R-079・R-082）。
    pub(crate) select_after_reload: Option<Vec<PathBuf>>,
    /// このアプリでコピー・カットした項目（R-095）。
    pub(crate) clip: Option<crate::file_ops::Clip>,
    /// 左ペインの Targets の各フォルダのサブフォルダ（読み込んだもの。R-091）。
    pub(crate) target_dirs: std::collections::HashMap<PathBuf, Vec<PathBuf>>,
    /// 読み込み中の Targets のフォルダ。
    pub(crate) target_loading: HashSet<PathBuf>,
    /// 開いている名前の変更ウィンドウ（R-084）。
    pub(crate) rename_window: Option<gpui::WindowHandle<crate::rename_editor::RenameEditor>>,
    /// 開いているタグの管理のウィンドウ（R-110）。
    pub(crate) tags_window: Option<gpui::WindowHandle<crate::tags_window::TagsWindow>>,
    /// 進み具合を出す時間の掛かる処理（圧縮・解凍など。R-065）。
    pub(crate) jobs: Vec<Job>,
    /// 次の処理の番号。
    next_job_id: u64,
    /// 実行後に、タグが変わった自動タグのフォルダの中のファイルへの付与を提案するか。
    chain_after: bool,
    pub(crate) dialog: Option<Dialog>,
    /// ショートカットの入力待ち（R-004）。
    pub(crate) capturing: Option<KeySlot>,
    /// 右クリックメニュー（R-006）。
    pub(crate) context_menu: Option<crate::context_menu::ContextMenu>,
    /// ステータスバーに出すメッセージと、それがエラーかどうか。
    pub(crate) message: Option<(String, bool)>,
    /// メッセージに添える、クリックで開けるフォルダ（失敗した項目の場所など。青字。R-125）。
    pub(crate) message_link: Option<PathBuf>,
    /// ツールバーの検索欄（R-017）。
    search_input: Entity<TextInput>,
    /// 検索中なら、その状態。右ペインには検索結果を表示する。
    pub(crate) search: Option<SearchState>,
    /// 検索欄の切り替え: `true` なら Spotlight で内容を検索する（R-021）。
    pub(crate) search_content: bool,
    /// Quick Look ペインを出しているか（R-007）。
    pub(crate) show_preview: bool,
    pub(crate) preview: Option<crate::preview_pane::PreviewState>,
    pub(crate) preview_generation: u64,
    /// 数え終わったフォルダの合計サイズ（R-018）。
    pub(crate) sizes: std::collections::HashMap<PathBuf, u64>,
    /// 実行中のフォルダサイズの計算を止める旗。
    pub(crate) size_cancel: Arc<AtomicBool>,
    /// 一覧表示かアイコン表示か（R-020）。
    pub(crate) view_mode: crate::icon_view::ViewMode,
    pub(crate) thumbs: crate::icon_view::Thumbs,
    /// 直近の描画でのアイコン表示の列数。
    pub(crate) icon_cols: usize,
    /// 画面の状態（列幅・開閉状態・隠し項目の表示・フォルダごとの選択）。終了後も保つ（R-029）。
    pub(crate) ui: crate::ui_state::UiState,
    /// 列やペインの境界をドラッグ中なら、その状態（R-022・R-047）。
    drag: Option<Drag>,
    /// 自動タグのフォルダ名（タグの別名）。表示したフォルダと索引から集める（R-027・R-028）。
    pub(crate) aliases: autotag::FolderAliases,
    /// 直近に警告した、同じタグに異なるフォルダ名がある組の数（同じ警告を繰り返さないため）。
    alias_conflicts_seen: usize,
    /// タグの索引（R-033）。
    pub(crate) idx: crate::index_view::IndexState,
    /// Finder と同じアイコン（R-036）。
    pub(crate) icons: crate::file_icons::IconCache,
    /// 次の描画で GPUI のキャッシュから外す画像（サムネイル・プレビュー）。
    pub(crate) released_images: Vec<PathBuf>,
    /// エラーの記録（R-112。設定画面の「エラー」で見る）。
    pub(crate) errlog: fc_core::errlog::ErrorLog,
    /// 実行中の操作の名前（失敗をエラーの記録に残すときに使う。R-112）。
    pub(crate) op_label: Option<String>,
    /// 実行中のバックアップ（R-114）。
    pub(crate) backup: Option<crate::backup_view::BackupRun>,
    /// 右クリックメニューの対象を、右ペインの選択の代わりにこの項目にする（左ペインのフォルダのメニュー。R-123）。
    pub(crate) menu_subject: Option<Vec<Rc<Entry>>>,
    /// ネットワークドライブの接続先の記録（R-133）。
    pub(crate) mounts: fc_core::mounts::MountBook,
    /// この起動の間に接続先を記録したボリューム（同じボリュームで `mount` を何度も動かさない）。
    pub(crate) mounts_seen: HashSet<String>,
    /// 再接続中のボリューム名（ステータスバーに「接続中」と出す。R-133）。
    pub(crate) reconnecting: Option<String>,
    /// Git の commit・push を1つずつ行うための鍵（R-136）。
    pub(crate) git_lock: Arc<std::sync::Mutex<()>>,
    /// 次の `finish` で、Git の commit に加える項目（圧縮・解凍で作った物。R-136）。
    pub(crate) git_extra: Vec<PathBuf>,
    /// 確認画面の上に出す注意（タグの表示名との食い違いなど。R-124）。
    pub(crate) preview_note: Option<String>,
    /// 次の要求で、確認なしの設定でも確認画面を出す（タグの管理からの名前の変更。R-120）。
    pub(crate) force_preview: bool,
}

/// フォルダの読み込みの結果。
enum Listed {
    Done(std::io::Result<Vec<Entry>>),
    /// つながっていない記録済みのネットワークドライブの中だった（R-133）。
    Reconnect(crate::mount_view::Reconnect),
}

/// 右ペインに表示している場所（R-034。タグの一覧は仮想フォルダとして履歴に入る）。
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Place {
    Folder(PathBuf),
    Tag(TagName),
}

/// ドラッグで動かしている境界（列の幅 R-022、ペインの幅 R-047）。
#[derive(Clone, Copy)]
pub(crate) struct Drag {
    target: DragTarget,
    /// ドラッグ開始時のマウス位置と幅。
    start_x: f32,
    start_w: f32,
}

#[derive(Clone, Copy)]
pub(crate) enum DragTarget {
    /// 列の幅。数値は、右へ動かしたときに幅が増えるなら 1、減るなら -1。
    Column(Col, f32),
    Sidebar,
    Preview,
    /// アイコン表示のアイコンの大きさ（R-058）。`start_w` は大きさ（rem）。
    IconSize,
}

/// 名前の列の最低限の幅（狭いときはタグの列が先に縮む）。
const NAME_MIN_WIDTH: f32 = 140.0;

/// ツールバーのボタンの大きさ（直径）。
const BUTTON: f32 = 32.0;
/// ツールバーの下の段（パスの表示。R-055）の高さ。
const PATH_BAR_HEIGHT: f32 = 26.0;

/// ツールバー（タイトルバーと一体）の上の段の高さ。
pub(crate) const TOOLBAR_HEIGHT: f32 = 52.0;

/// 検索の状態（R-017）。
pub(crate) struct SearchState {
    /// 検索範囲（表示していたフォルダ）。
    pub root: PathBuf,
    pub query: String,
    pub running: bool,
    pub truncated: bool,
    /// Spotlight による内容検索か（R-021）。
    pub content: bool,
    /// 左ペインのタグのクリックで、索引から一覧しているならそのタグ（R-033）。
    pub tag: Option<TagName>,
    /// 実行中の検索を止める旗。新しい検索を始めるときに立てる。
    pub(crate) cancel: Arc<AtomicBool>,
}

/// 検索結果の上限件数。
pub(crate) const SEARCH_LIMIT: usize = 5000;
/// 入力が止まってから検索を始めるまでの時間。
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(250);

impl Workspace {
    pub fn new(
        start: PathBuf,
        config: Config,
        vocab: Vocabulary,
        data: DataDir,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut message = None;
        let registry = Registry::load(&data.registry_file()).unwrap_or_else(|e| {
            message = Some((e.to_string(), true));
            Registry::default()
        });
        let ui_state_path = data.ui_state_file();
        let theme = Theme::for_appearance(window.appearance());
        let search_input = cx.new(|cx| {
            let mut input = TextInput::new("検索（#タグ で絞り込み）", cx);
            // ダイアログの欄の Tab で、後ろの検索欄へ移らないようにする（R-108）
            input.set_tab_stop(false);
            input.colors = (
                theme.fg,
                theme.fg_muted,
                theme.selection,
                theme.selection.opacity(0.35),
            );
            input
        });
        cx.subscribe_in(
            &search_input,
            window,
            |this, input, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => {
                    let text = input.read(cx).content().to_owned();
                    this.schedule_search(text, cx);
                }
                // Enter で結果の一覧へ移る
                TextInputEvent::Submit => {
                    window.focus(&this.focus);
                    if this.tree.cursor.is_none() && this.tree.len() > 0 {
                        this.tree.click(0, false, false);
                    }
                    cx.notify();
                }
                TextInputEvent::Cancel => this.end_search(window, cx),
                TextInputEvent::Vertical { .. } => {}
            },
        )
        .detach();
        let mut this = Self {
            focus,
            dialog_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            config: Arc::new(config),
            vocab: Arc::new(vocab),
            journal: Journal::new(data.journal_file()),
            errlog: fc_core::errlog::ErrorLog::new(data.error_log_file()),
            op_label: None,
            backup: None,
            force_preview: false,
            preview_note: None,
            menu_subject: None,
            mounts: fc_core::mounts::MountBook::load(&data.mounts_file()).unwrap_or_else(|e| {
                eprintln!("mounts.toml を読めません: {e}");
                Default::default()
            }),
            mounts_seen: HashSet::new(),
            reconnecting: None,
            git_lock: Arc::new(std::sync::Mutex::new(())),
            git_extra: Vec::new(),
            data,
            registry,
            current: start.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            tree: Tree::default(),
            generation: 0,
            loading: false,
            busy: false,
            folder_selected: false,
            select_after_reload: None,
            rename_window: None,
            tags_window: None,
            clip: None,
            target_dirs: Default::default(),
            target_loading: HashSet::new(),
            jobs: Vec::new(),
            next_job_id: 1,
            chain_after: true,
            dialog: None,
            capturing: None,
            context_menu: None,
            message,
            message_link: None,
            search_input,
            search: None,
            search_content: false,
            show_preview: false,
            preview: None,
            preview_generation: 0,
            sizes: std::collections::HashMap::new(),
            size_cancel: Arc::new(AtomicBool::new(false)),
            view_mode: Default::default(),
            thumbs: Default::default(),
            icon_cols: 1,
            ui: crate::ui_state::UiState::load(&ui_state_path),
            drag: None,
            aliases: Default::default(),
            alias_conflicts_seen: 0,
            idx: Default::default(),
            icons: Default::default(),
            released_images: Vec::new(),
        };
        window.set_rem_size(px(this.ui.appearance.font_size));
        // 画面で変えた Git の設定を、計画・走査に渡す設定に反映する（R-136）
        this.apply_git_settings();
        // 従来の Targets と Locations を1つの Locations にする（初回だけ。R-123）
        this.migrate_places(cx);
        this.load(start, cx);
        // 今つながっているネットワークドライブの接続先を記録する（R-133）
        this.record_mounts(None, cx);
        this.start_index(cx);
        this.start_backup_scheduler(cx);
        this
    }

    pub(crate) fn set_message(
        &mut self,
        text: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        // エラーは記録にも残す（R-112）
        if is_error {
            self.log_errors(vec![fc_core::errlog::LogEntry::new(
                "メッセージ",
                None,
                &text,
            )]);
        }
        self.message = Some((text, is_error));
        self.message_link = None;
        cx.notify();
    }

    /// メッセージに、クリックで開けるフォルダを添える（R-125）。`set_message` の後に呼ぶ。
    pub(crate) fn link_message(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.message_link = Some(path);
        cx.notify();
    }

    /// フォルダなら開き、ファイルならそのフォルダを開いて選ぶ（エラーの中のフォルダ名のクリック。R-125）。
    pub(crate) fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        // つながっていないネットワークドライブの中なら、つないでから開く（ファイルならそのフォルダで選ぶ。R-133）
        if path.is_dir() || self.needs_reconnect(path) {
            return self.navigate(path.to_owned(), cx);
        }
        let Some(parent) = path.parent().filter(|p| p.is_dir()) else {
            return self.set_message(format!("見つかりません: {}", path.display()), false, cx);
        };
        self.ui
            .selections
            .insert(parent.to_owned(), vec![path.to_owned()]);
        self.navigate(parent.to_owned(), cx);
    }

    /// エラーの記録に足す（R-112）。書けなくても操作は止めない。
    pub(crate) fn log_errors(&self, entries: Vec<fc_core::errlog::LogEntry>) {
        if let Err(e) = self.errlog.append(&entries) {
            eprintln!("エラーの記録に書けません: {e}");
        }
    }

    // ---- 読み込みと移動 ----

    /// フォルダの中身をバックグラウンドで読み、右ペインに表示する。フォルダを開く共通の入口
    /// （左ペイン・パスの表示・戻る/進む・起動時・エラーのリンク等）。
    /// つながっていない記録済みのネットワークドライブの中なら、つないでから開く（R-133）。
    pub(crate) fn load(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.reconnecting = None;
        let reconnect = fc_core::mounts::volume_of(&dir).and_then(|(name, root)| {
            let url = self.mounts.volumes.get(&name)?.clone();
            Some((name, root, url))
        });
        self.clear_search(cx);
        // 前のフォルダで出したサムネイルとプレビューは、メモリから外す
        self.release_thumbnails();
        self.generation += 1;
        let generation = self.generation;
        self.current = dir.clone();
        self.folder_selected = false;
        self.loading = true;
        self.message = None;
        cx.notify();
        let hidden = self.ui.show_hidden;
        cx.spawn(async move |this, cx| {
            // マウントの判定もここで行う（ネットワークドライブの stat で UI を止めない）
            let listed = cx
                .background_executor()
                .spawn(async move {
                    match reconnect {
                        Some((name, root, url)) if !fc_core::mounts::is_mount_point(&root) => {
                            Listed::Reconnect(crate::mount_view::Reconnect {
                                dir,
                                name,
                                root,
                                url,
                            })
                        }
                        _ => Listed::Done(list_dir_with(&dir, hidden)),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let result = match listed {
                    Listed::Done(result) => result,
                    Listed::Reconnect(r) => return this.reconnect_and_open(r, generation, cx),
                };
                this.loading = false;
                match result {
                    Ok(entries) => {
                        let dir = this.current.clone();
                        // ネットワークドライブなら接続先を記録する（R-133）
                        if let Some((name, _)) = fc_core::mounts::volume_of(&dir)
                            && this.mounts_seen.insert(name.clone())
                        {
                            this.record_mounts(Some(name), cx);
                        }
                        this.index_listing(&dir, &entries, cx);
                        this.tree.set_root(entries);
                        this.apply_sort();
                        this.note_aliases(cx);
                        this.restore_selection();
                        this.auto_expand(cx);
                        this.schedule_sizes(cx);
                        this.update_preview(cx);
                    }
                    Err(e) => {
                        this.tree.set_root(Vec::new());
                        this.message = Some((format!("読み込めません: {e}"), true));
                    }
                }
                // 選択を戻したときはその位置、そうでなければ先頭を表示する
                match this.tree.cursor {
                    Some(c) => this.scroll_to_cursor(c),
                    None => this.scroll.scroll_to_item(0, ScrollStrategy::Top),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 展開状態と選択を保ったまま読み直す。`renames` は直前の操作で変わったパス（選択の追従に使う）。
    pub(crate) fn reload(&mut self, renames: Vec<(PathBuf, PathBuf)>, cx: &mut Context<Self>) {
        let map = |p: &Path| map_path(p, &renames);
        self.current = map(&self.current);
        // 左ペインの Targets のツリーは読み直す（作った・消した・移したフォルダを反映する）
        self.target_dirs.clear();
        // 表示中のフォルダ自体をゴミ箱へ移したときなどは、残っている一番近い親を表示する
        if !self.current.is_dir()
            && let Some(dir) = self.current.ancestors().find(|p| p.is_dir())
        {
            self.current = dir.to_owned();
            self.folder_selected = false;
        }
        if let Some(search) = &mut self.search {
            // 検索中は同じ条件で探し直し、選択は変更後のパスで引き継ぐ
            search.root = map(&search.root);
            let selected: HashSet<PathBuf> = self.tree.selected.iter().map(|p| map(p)).collect();
            if let Some(tag) = search.tag.clone() {
                self.show_tag(tag, Some(selected), cx);
                return;
            }
            let query = search.query.clone();
            self.run_search(query, Some(selected), cx);
            return;
        }
        let root = self.current.clone();
        let expanded: Vec<PathBuf> = self
            .tree
            .rows
            .iter()
            .filter(|r| r.expanded)
            .map(|r| map(&r.entry.path))
            .collect();
        let mut selected: HashSet<PathBuf> = self.tree.selected.iter().map(|p| map(p)).collect();
        let mut cursor = self
            .tree
            .cursor
            .and_then(|c| self.tree.rows.get(c))
            .map(|r| map(&r.entry.path));
        // 作った物を選ぶ（R-079・R-082）
        if let Some(made) = self.select_after_reload.take().filter(|m| !m.is_empty()) {
            cursor = made.last().cloned();
            selected = made.into_iter().collect();
            self.folder_selected = false;
        }
        self.generation += 1;
        let generation = self.generation;
        let hidden = self.ui.show_hidden;
        cx.spawn(async move |this, cx| {
            let lists = cx
                .background_executor()
                .spawn(async move {
                    let root_list = list_dir_with(&root, hidden);
                    let children: Vec<_> = expanded
                        .into_iter()
                        .filter_map(|d| list_dir_with(&d, hidden).ok().map(|l| (d, l)))
                        .collect();
                    (root_list, children)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match lists {
                    (Ok(root_list), children) => {
                        let dir = this.current.clone();
                        this.index_listing(&dir, &root_list, cx);
                        for (d, l) in &children {
                            this.index_listing(d, l, cx);
                        }
                        this.tree.restore(root_list, children, selected, cursor);
                        this.apply_sort();
                        this.note_aliases(cx);
                        this.auto_expand(cx);
                        this.schedule_sizes(cx);
                        this.update_preview(cx);
                    }
                    (Err(e), _) => {
                        this.tree.set_root(Vec::new());
                        this.message = Some((format!("読み込めません: {e}"), true));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 今表示している場所（タグの一覧ならそのタグ、それ以外は表示中のフォルダ）。
    fn current_place(&self) -> Place {
        match self.search.as_ref().and_then(|s| s.tag.clone()) {
            Some(tag) => Place::Tag(tag),
            None => Place::Folder(self.current.clone()),
        }
    }

    /// 場所を開き、今の場所を戻る履歴に積む（進む履歴は消す）。
    fn open_place(&mut self, place: Place, cx: &mut Context<Self>) {
        let here = self.current_place();
        if place == here {
            return;
        }
        // 表示中のフォルダを切り替える前に、そのフォルダの選択を記憶する
        self.remember_selection();
        self.back.push(here);
        self.forward.clear();
        self.show_place(place, cx);
    }

    /// 履歴に積まずに場所を表示する。
    fn show_place(&mut self, place: Place, cx: &mut Context<Self>) {
        match place {
            Place::Folder(dir) => self.load(dir, cx),
            Place::Tag(tag) => self.show_tag(tag, None, cx),
        }
    }

    pub(crate) fn navigate(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.open_place(Place::Folder(dir), cx);
    }

    /// 左ペインのタグ（仮想フォルダ）を開く（R-033・R-034）。
    pub(crate) fn open_tag(&mut self, tag: TagName, cx: &mut Context<Self>) {
        self.open_place(Place::Tag(tag), cx);
    }

    fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.back.pop() {
            self.remember_selection();
            self.forward.push(self.current_place());
            self.show_place(place, cx);
        }
    }

    fn go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.forward.pop() {
            self.remember_selection();
            self.back.push(self.current_place());
            self.show_place(place, cx);
        }
    }

    fn go_parent(&mut self, _: &GoParent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.current.parent() {
            self.navigate(parent.to_owned(), cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_sizes();
        self.reload(Vec::new(), cx);
    }

    /// 行を展開し、中身をバックグラウンドで読む。
    fn expand_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        // アイコン表示ではサブフォルダを開かない（R-042）
        if self.view_mode == crate::icon_view::ViewMode::Icons || !self.tree.expand(ix) {
            return;
        }
        let dir = self.tree.rows[ix].entry.path.clone();
        if !self.ui.expanded.contains(&dir) {
            self.ui.set_expanded(&dir, true);
            self.save_ui();
        }
        cx.notify();
        let hidden = self.ui.show_hidden;
        cx.spawn(async move |this, cx| {
            let path = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move { list_dir_with(&path, hidden) })
                .await;
            this.update(cx, |this, cx| {
                let list = result.unwrap_or_default();
                this.index_listing(&dir, &list, cx);
                this.tree.insert_children(&dir, list);
                this.apply_sort();
                this.note_aliases(cx);
                this.auto_expand(cx);
                this.schedule_sizes(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 前回開いていたフォルダを開き直す（R-029）。中身を読み終えるたびに呼ぶので、深い階層も順に開く。
    pub(crate) fn auto_expand(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() || self.view_mode == crate::icon_view::ViewMode::Icons {
            return;
        }
        let targets: Vec<usize> = (0..self.tree.len())
            .filter(|&i| {
                let r = &self.tree.rows[i];
                r.entry.is_dir() && !r.expanded && self.ui.expanded.contains(&r.entry.path)
            })
            .collect();
        // 前から開くと後ろの行の位置がずれるので、後ろから開く
        for ix in targets.into_iter().rev() {
            self.expand_row(ix, cx);
        }
    }

    /// 表示中のフォルダで選んでいる項目を記憶する（R-032。戻ってきたときに選択を戻す）。
    fn remember_selection(&mut self) {
        if self.search.is_some() || self.tree.len() == 0 {
            return;
        }
        let selected = self.selected_paths();
        let dir = self.current.clone();
        self.ui.remember_selection(&dir, selected);
        self.save_ui();
    }

    /// 記憶していた選択を戻す。項目が無くなっていれば、その分は戻さない。
    fn restore_selection(&mut self) {
        let Some(saved) = self.ui.selections.get(&self.current) else {
            return;
        };
        let selected: HashSet<PathBuf> = saved.iter().cloned().collect();
        let cursor = saved.last().cloned();
        let rows: Vec<_> = self.tree.rows.iter().map(|r| (*r.entry).clone()).collect();
        self.tree.restore(rows, Vec::new(), selected, cursor);
        if let Some(c) = self.tree.cursor {
            self.scroll_to_cursor(c);
        }
    }

    /// 表示中の自動タグのフォルダの名前を、タグの別名として記録する。
    /// 同じタグに異なるフォルダ名が新たに見つかったら、変更を促す（R-028）。
    pub(crate) fn note_aliases(&mut self, cx: &mut Context<Self>) {
        for row in &self.tree.rows {
            if row.entry.auto_tag
                && !fc_core::index::in_trash(&row.entry.path, &self.config.network_trash)
            {
                self.aliases.add_folder(&row.entry.path);
            }
        }
        // エイリアスを登録したタグは、表示名が決まっているので知らせない
        let conflicts: Vec<_> = self
            .aliases
            .conflicts()
            .into_iter()
            .filter(|(t, _)| self.registry.alias_of(t).is_none())
            .collect();
        if conflicts.len() > self.alias_conflicts_seen {
            let text: Vec<String> = conflicts
                .iter()
                .map(|(t, names)| format!("{t}: {}", names.join("・")))
                .collect();
            self.set_message(
                format!(
                    "同じタグに異なるフォルダ名があります（{}）。フォルダ名かタグを変えてください",
                    text.join("、")
                ),
                true,
                cx,
            );
        }
        self.alias_conflicts_seen = conflicts.len();
    }

    pub(crate) fn save_ui(&self) {
        self.ui.save(&self.data.ui_state_file());
    }

    /// 行を閉じ、閉じたことを記憶する。
    fn collapse_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.tree.rows.get(ix).map(|r| r.entry.path.clone()) {
            self.ui.set_expanded(&path, false);
            self.save_ui();
        }
        self.tree.collapse(ix);
        cx.notify();
    }

    fn toggle_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.tree.rows.get(ix).is_some_and(|r| r.expanded) {
            self.collapse_row(ix, cx);
        } else {
            self.expand_row(ix, cx);
        }
    }

    /// 開く: フォルダは右ペインで開き、ファイルは既定のアプリで開く（R-015）。
    pub(crate) fn open_entries(&mut self, entries: Vec<Rc<Entry>>, cx: &mut Context<Self>) {
        let (dirs, files): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.is_dir());
        if !files.is_empty() {
            let paths: Vec<&Path> = files.iter().map(|e| e.path.as_path()).collect();
            if let Err(e) = fc_mac::open_with_default_app(&paths) {
                self.set_message(format!("開けません: {e}"), true, cx);
            }
        }
        if let [dir] = dirs.as_slice() {
            self.navigate(dir.path.clone(), cx);
        }
    }

    // ---- 操作（計画 → 確認 → 実行） ----

    /// 右ペインで選択中の項目のパス。表示中のフォルダ自体を選んでいれば、そのフォルダ（R-081）。
    pub(crate) fn selected_paths(&self) -> Vec<PathBuf> {
        self.selection_entries()
            .iter()
            .map(|e| e.path.clone())
            .collect()
    }

    /// 右ペインで選択中の項目。行を選んでいなくて、表示中のフォルダ自体を選んでいれば、そのフォルダ（R-081）。
    pub(crate) fn selection_entries(&self) -> Vec<Rc<Entry>> {
        if let Some(subject) = &self.menu_subject {
            return subject.clone();
        }
        let rows = self.tree.selection();
        if !rows.is_empty() || !self.folder_selected || self.search.is_some() {
            return rows;
        }
        fc_core::listing::entry_for(&self.current)
            .map(|e| vec![Rc::new(e)])
            .unwrap_or_default()
    }

    /// 一覧の空いている所をクリックしたとき: 行の選択を外し、表示中のフォルダ自体を選ぶ（R-081）。
    pub(crate) fn select_current_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.close_context_menu(cx);
        if self.search.is_some() {
            return;
        }
        self.tree.clear_selection();
        self.folder_selected = true;
        self.update_preview(cx);
        cx.notify();
    }

    fn on_empty_mouse_down(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_current_folder(window, cx);
    }

    /// 一覧の空いている所の右クリック: 表示中のフォルダ自体を選んでメニューを出す（R-081・R-082）。
    fn on_empty_right_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.search.is_some() {
            return;
        }
        self.select_current_folder(window, cx);
        self.open_folder_context_menu(e.position, cx);
    }

    /// 新しいフォルダを作る（R-082）。フォルダを1つだけ選んでいればその中、それ以外（表示中のフォルダ自体を
    /// 選んでいる・ファイルを選んでいる・何も選んでいない）は表示中のフォルダの中に作り、作ったフォルダを選ぶ。
    pub(crate) fn new_folder(
        &mut self,
        _: &NewFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.busy || self.search.is_some() {
            return;
        }
        let rows = self.tree.selection();
        let parent = match rows.as_slice() {
            [only] if only.is_dir() && !self.folder_selected => only.path.clone(),
            _ => self.current.clone(),
        };
        let made = match fc_core::listing::create_folder(&parent, "名称未設定フォルダ") {
            Ok(p) => p,
            Err(e) => return self.set_message(format!("フォルダを作れません: {e}"), true, cx),
        };
        // 選んだフォルダの中に作ったときは、そのフォルダを開いて見えるようにする
        if let Some(row) = self.tree.rows.iter_mut().find(|r| r.entry.path == parent) {
            row.expanded = true;
        }
        let name = made
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.set_message(format!("「{name}」を作りました"), false, cx);
        self.select_after_reload = Some(vec![made.clone()]);
        self.git_sync(vec![made.clone()], "新規フォルダ".to_owned(), cx);
        self.reload(Vec::new(), cx);
        // 名前の変更の画面を開いて、フォルダの名前を入れてもらう（R-099）
        self.name_new_folder(made, window, cx);
    }

    pub(crate) fn add_tags(
        &mut self,
        tags: Vec<TagName>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.selected_paths();
        // 付けるとタグの表示名とフォルダ名が食い違うときは、確認画面に注意を出す（R-124）
        let notes: Vec<String> = tags
            .iter()
            .flat_map(|t| self.alias_conflicts(t, &targets))
            .collect();
        if !notes.is_empty() {
            self.preview_note = Some(notes.join("\n"));
            self.force_preview = true;
        }
        self.request_for_selection(
            targets,
            |targets| Request::AddTags { targets, tags },
            window,
            cx,
        );
    }

    pub(crate) fn remove_tags(
        &mut self,
        tags: Vec<TagName>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.selected_paths();
        self.request_for_selection(
            targets,
            |targets| Request::RemoveTags { targets, tags },
            window,
            cx,
        );
    }

    pub(crate) fn move_to(&mut self, dest: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.selected_paths();
        self.request_for_selection(
            targets,
            |targets| Request::Move { targets, dest },
            window,
            cx,
        );
    }

    fn request_for_selection(
        &mut self,
        targets: Vec<PathBuf>,
        make: impl FnOnce(Vec<PathBuf>) -> Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            self.set_message("右ペインで項目を選択してください", true, cx);
            return;
        }
        self.request(make(targets), window, cx);
    }

    /// 要求を計画し（バックグラウンド）、確認画面を出すか、確認なしの設定ならそのまま実行する。
    pub(crate) fn request(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            self.force_preview = false;
            return self.set_message(
                "ほかの処理の実行中です。終わってからもう一度行ってください",
                false,
                cx,
            );
        }
        self.busy = true;
        self.set_message(format!("確認中… {}", request.describe()), false, cx);
        // 名前変更は入力画面で確認済みなので、問題が無ければ確認画面を重ねない
        // タグの管理から頼んだ名前の変更（R-120）は、確認なしの設定でも確認画面を必ず出す
        let forced = std::mem::take(&mut self.force_preview);
        let confirmed =
            !forced && matches!(request, Request::Rename { .. } | Request::RenameMany { .. });
        // 継承でサブフォルダが自動タグのフォルダになっても、その中のファイルへの付与は提案しない（R-043）
        self.chain_after = !matches!(request, Request::ApplyAutoTags { .. });
        let (config, vocab, data_dir) = (
            self.config.clone(),
            self.vocab.clone(),
            self.data.path().to_owned(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move { Planner::new(&config, &vocab, &data_dir).plan(&request) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let skipped = plan.items.len() - plan.ready_count();
                if plan.ready_count() == 0 && skipped == 0 {
                    this.preview_note = None;
                    this.set_message(
                        format!("変更はありません（変更不要 {} 件）", plan.unchanged),
                        false,
                        cx,
                    );
                } else if skipped > 0
                    || forced
                    || (this.confirm_enabled() && !confirmed)
                    || plan.items.iter().any(|i| !i.issues.is_empty())
                {
                    // スキップがあるときは理由を見せるため、確認なしの設定でも確認画面を出す
                    this.message = None;
                    this.dialog = Some(Dialog::Preview(plan));
                    window.focus(&this.dialog_focus);
                    cx.notify();
                } else {
                    this.execute(plan, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn execute(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        if plan.ready_count() == 0 {
            return;
        }
        // 何件目のどの項目かと経過時間をステータスバーに出し、途中で止められるようにする（R-111）。
        // 実行中もほかの操作ができる（R-132）
        let description = plan.description.clone();
        let job = Job::new(plan_label(&plan.description), plan.ready_count());
        let (permille, cancel, detail) =
            (job.permille.clone(), job.cancel.clone(), job.detail.clone());
        let started = job.started;
        let id = self.start_job(job, window, cx);
        let journal = self.journal.clone();
        let limit = self.config.batch_size;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let report = |i: usize, n: usize, item: &fc_core::plan::PlanItem| {
                        permille.store((i * 1000 / n.max(1)) as u32, Ordering::Relaxed);
                        let name = item
                            .from
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if let Ok(mut d) = detail.lock() {
                            *d = format!("{}/{n} {name}", i + 1);
                        }
                    };
                    exec::execute_with(
                        &plan,
                        &journal,
                        limit,
                        exec::Progress {
                            report: Some(&report),
                            cancel: Some(&cancel),
                        },
                    )
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.end_job(id);
                let chain = this.chain_after;
                let secs = started.elapsed().as_secs_f32();
                this.op_label = Some(description);
                this.finish(result, "", chain, window, cx);
                // かかった時間を添える（R-111）
                if let Some((text, _)) = &mut this.message
                    && secs >= 0.5
                {
                    text.push_str(&format!("（{secs:.1} 秒）"));
                }
            })
            .ok();
        })
        .detach();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.dialog.is_some() {
            return;
        }
        self.busy = true;
        let journal = self.journal.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { exec::undo(&journal, None) })
                .await;
            this.update_in(cx, |this, window, cx| match result {
                Ok((plan, outcome)) => {
                    this.busy = false;
                    this.finish(
                        Ok(outcome),
                        &format!("{}。", plan.description),
                        false,
                        window,
                        cx,
                    )
                }
                Err(e) => {
                    this.busy = false;
                    this.set_message(format!("取り消せません: {e}"), true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 実行後の後始末: 登録済フォルダのパスを追従させ、結果を表示して読み直す。
    /// `chain` なら、自動タグがオンのフォルダのタグが変わったときに、中のファイルへの付け直しを提案する。
    pub(crate) fn finish(
        &mut self,
        result: std::io::Result<Outcome>,
        prefix: &str,
        chain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = match result {
            Ok(o) => o,
            Err(e) => return self.set_message(format!("記録に失敗しました: {e}"), true, cx),
        };
        // 失敗した件を、元のパス・移動先・理由ごとに記録する（R-112）
        let op = self
            .op_label
            .take()
            .unwrap_or_else(|| prefix.trim_end_matches([':', ' ', '。']).to_owned());
        let op = if op.is_empty() {
            "操作".to_owned()
        } else {
            op
        };
        self.log_errors(
            outcome
                .failed
                .iter()
                .map(|(item, e)| {
                    fc_core::errlog::LogEntry::new(
                        &op,
                        Some(&item.from),
                        format!("{e}（移動先: {}）", item.to.display()),
                    )
                })
                .collect(),
        );
        let renames = outcome.renames();
        // Git 管理のフォルダなら、触った項目（旧パス・新パス）を commit・push する（R-136）
        let mut touched: Vec<PathBuf> = renames
            .iter()
            .flat_map(|(from, to)| [from.clone(), to.clone()])
            .collect();
        touched.append(&mut self.git_extra);
        self.git_sync(touched, op.clone(), cx);
        self.index_renames(&renames, cx);
        if self.registry.apply_renames(&renames) {
            self.save_registry(cx);
        }
        let mut text = format!("{prefix}完了 {} 件", outcome.done.len());
        if !outcome.failed.is_empty() {
            text += &format!(
                "、失敗 {} 件（{}）",
                outcome.failed.len(),
                outcome.failed[0].1
            );
        }
        if outcome.remaining > 0 {
            text += &format!(
                "、未実行 {} 件（同じ操作をもう一度行うと続きを実行）",
                outcome.remaining
            );
        }
        if !outcome.done.is_empty() {
            text += "。⌘Z で取り消せます";
        }
        self.set_message(text, !outcome.failed.is_empty(), cx);
        if let Some((item, _)) = outcome.failed.first() {
            self.link_message(item.from.clone(), cx);
        }
        if !outcome.done.is_empty() {
            self.clear_sizes();
        }
        let retagged = if chain {
            retagged_auto_dirs(&renames)
        } else {
            Vec::new()
        };
        self.reload(renames, cx);
        if !retagged.is_empty() {
            // フォルダのタグが変わった（自動タグのフォルダになった・タグが増えた・減った）ら、
            // 直下のファイルへの付与を確認画面で提案する（R-027）
            self.request(
                Request::ApplyAutoTags {
                    dirs: retagged,
                    scope: autotag::InheritScope::Files,
                },
                window,
                cx,
            );
        }
    }

    // ---- 自動タグ（R-010） ----

    /// 選択中の自動タグのフォルダのタグを、`scope` の範囲の項目に継承させる（R-027・R-043〜R-046）。
    pub(crate) fn inherit_tag(
        &mut self,
        scope: autotag::InheritScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirs: Vec<PathBuf> = self
            .selected_dirs()
            .into_iter()
            .filter(|d| autotag::is_enabled(d))
            .collect();
        if !dirs.is_empty() {
            self.request(Request::ApplyAutoTags { dirs, scope }, window, cx);
        }
    }

    /// タグの表示名: 結び付いたフォルダ名か語彙の label があれば「名前 (tg)」、無ければタグ名。
    pub(crate) fn tag_display(&self, tag: &TagName) -> String {
        let alias = self.tag_alias(tag);
        match alias {
            Some(a) => format!("{a} ({tag})"),
            None => tag.to_string(),
        }
    }

    pub(crate) fn selected_dirs(&self) -> Vec<PathBuf> {
        self.tree
            .selection()
            .iter()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .collect()
    }

    // ---- 検索（R-017） ----

    /// ⌘F: 検索欄へ移る。
    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.search_input.read(cx).content().len();
        self.search_input.update(cx, |input, cx| {
            let text = input.content().to_owned();
            input.set_content(&text, 0..len, cx);
        });
        window.focus(&self.search_input.read(cx).focus_handle(cx));
    }

    /// 入力が止まるのを待ってから検索する。空なら検索をやめて元の表示に戻す。
    fn schedule_search(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            if self.search.is_some() {
                self.clear_search(cx);
                self.reload(Vec::new(), cx);
            }
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.run_search(text, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 検索をバックグラウンドで実行する。`keep` は結果の中で選択したままにする項目。
    fn run_search(&mut self, text: String, keep: Option<HashSet<PathBuf>>, cx: &mut Context<Self>) {
        let query = match Query::parse(&text) {
            Ok(q) if !q.is_empty() => q,
            Ok(_) => return,
            Err(e) => return self.set_message(format!("検索語が正しくありません: {e}"), true, cx),
        };
        // タグの一覧から続けて入力したときは、表示していたフォルダの下を探す
        let root = match &self.search {
            Some(s) if s.tag.is_none() => s.root.clone(),
            _ => self.current.clone(),
        };
        if let Some(old) = &self.search {
            old.cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.search = Some(SearchState {
            root: root.clone(),
            query: text.clone(),
            running: true,
            truncated: false,
            content: self.search_content,
            tag: None,
            cancel: cancel.clone(),
        });
        self.message = None;
        self.generation += 1;
        let generation = self.generation;
        cx.notify();
        let (config, data_dir) = (self.config.clone(), self.data.path().to_owned());
        // 内容検索は名前の語を Spotlight に渡す。語が無い（タグだけの）ときは名前検索にする
        let terms = Query::text_terms(&text);
        let content = self.search_content && !terms.is_empty();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut ex = Exclusions::for_config(&config, data_dir);
                    if !content {
                        return search::search(&root, &query, &mut ex, &cancel, SEARCH_LIMIT);
                    }
                    let mut result = search::SearchResult::default();
                    match fc_mac::spotlight_search(&root, &terms, SEARCH_LIMIT) {
                        Ok(paths) => {
                            result.truncated = paths.len() >= SEARCH_LIMIT;
                            result.entries = paths
                                .iter()
                                .filter(|p| ex.check(p).is_none())
                                .filter_map(|p| fc_core::listing::entry_for(p))
                                .filter(|e| query.matches_tags(e))
                                .collect();
                        }
                        Err(_) => result.cancelled = cancel.load(Ordering::Relaxed),
                    }
                    result
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation || result.cancelled {
                    return;
                }
                if let Some(s) = &mut this.search {
                    s.running = false;
                    s.truncated = result.truncated;
                }
                if content && result.entries.is_empty() {
                    this.message = Some((
                        "見つかりませんでした（Spotlight の索引が無い場所、例えば多くのネットワーク共有では内容検索できません）"
                            .into(),
                        false,
                    ));
                }
                let selected = keep.unwrap_or_default();
                this.tree
                    .restore(result.entries, Vec::new(), selected, None);
                this.apply_sort();
                this.schedule_sizes(cx);
                this.update_preview(cx);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 検索欄の文字を差し替える（入力の出来事は起こさない）。
    pub(crate) fn set_search_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let len = text.len();
        let text = text.to_owned();
        self.search_input
            .update(cx, |input, cx| input.set_content(&text, len..len, cx));
    }

    /// 検索欄の「名前／内容」を切り替える。検索中なら同じ語で探し直す。
    fn toggle_search_mode(&mut self, cx: &mut Context<Self>) {
        self.search_content = !self.search_content;
        let mode = if self.search_content {
            "内容（Spotlight）"
        } else {
            "名前"
        };
        self.set_message(format!("{mode}で検索します"), false, cx);
        if let Some(query) = self.search.as_ref().map(|s| s.query.clone()) {
            self.run_search(query, None, cx);
        }
    }

    /// 検索の状態だけを消す（検索欄の文字も消す）。
    fn clear_search(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.search.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
        if !self.search_input.read(cx).content().is_empty() {
            self.search_input
                .update(cx, |input, cx| input.set_content("", 0..0, cx));
        }
    }

    /// 検索をやめて、表示していたフォルダに戻る。
    pub(crate) fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_search(cx);
        window.focus(&self.focus);
        self.reload(Vec::new(), cx);
    }

    pub(crate) fn save_registry(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.registry.save(&self.data.registry_file()) {
            self.set_message(format!("登録を保存できません: {e}"), true, cx);
        }
    }

    pub(crate) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.preview_note = None;
        self.menu_subject = None;
        window.focus(&self.focus);
        cx.notify();
    }

    // ---- ショートカットの変更（R-004） ----

    /// ショートカットを割り当てる。組み込みのキーや、他の項目と重なるキーは拒否する。
    fn assign_key(&mut self, slot: KeySlot, key: Option<String>, cx: &mut Context<Self>) {
        match self.try_assign_key(slot, key, cx) {
            Ok(text) => self.set_message(text, false, cx),
            Err(text) => self.set_message(text, true, cx),
        }
    }

    /// [`Self::assign_key`] の本体。結果の説明を返す（タグの管理のウィンドウからも使う。R-110）。
    pub(crate) fn try_assign_key(
        &mut self,
        slot: KeySlot,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if let Some(k) = &key {
            if BUILTIN_KEYS.iter().any(|b| shortcut_eq(b, k)) {
                return Err(format!(
                    "{} は組み込みの操作に使われています",
                    shortcut_label(k)
                ));
            }
            if let Some(owner) = self.key_owner(k, slot) {
                return Err(format!(
                    "{} は {owner} に割り当て済みです",
                    shortcut_label(k)
                ));
            }
        }
        let label = key
            .as_deref()
            .map_or_else(|| "なし".to_owned(), shortcut_label);
        let r = &mut self.registry;
        let target = match slot {
            KeySlot::Folder(i) => r.folders.get_mut(i).map(|f| &mut f.key),
            KeySlot::TagAdd(i) => r.tags.get_mut(i).map(|t| &mut t.add_key),
            KeySlot::TagRemove(i) => r.tags.get_mut(i).map(|t| &mut t.remove_key),
        };
        let Some(target) = target else {
            return Err("項目が見つかりません".into());
        };
        *target = key;
        self.save_registry(cx);
        cx.notify();
        Ok(format!("ショートカットを {label} にしました"))
    }

    /// `key` を使っている他の項目の説明。
    fn key_owner(&self, key: &str, except: KeySlot) -> Option<String> {
        let uses = |k: &Option<String>| k.as_deref().is_some_and(|k| shortcut_eq(k, key));
        let folder = self
            .registry
            .folders
            .iter()
            .enumerate()
            .find(|(i, f)| KeySlot::Folder(*i) != except && uses(&f.key));
        if let Some((_, f)) = folder {
            return Some(format!(
                "フォルダ {}",
                f.path
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            ));
        }
        self.registry.tags.iter().enumerate().find_map(|(i, t)| {
            if KeySlot::TagAdd(i) != except && uses(&t.add_key) {
                Some(format!("タグ {} の付与", t.name))
            } else if KeySlot::TagRemove(i) != except && uses(&t.remove_key) {
                Some(format!("タグ {} の削除", t.name))
            } else {
                None
            }
        })
    }

    // ---- 名前変更（R-005）とゴミ箱 ----

    /// 選択中の項目をゴミ箱へ移す。確認はせず、⌘Z で戻せるようにジャーナルに記録する。
    /// ゴミ箱を持たない場所では、ボリュームのルートのゴミ箱フォルダへ移す（R-076）。
    pub(crate) fn trash(&mut self, _: &Trash, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.selected_paths();
        if targets.is_empty() || self.busy || self.dialog.is_some() {
            return;
        }
        self.busy = true;
        let journal = self.journal.clone();
        let trash_folder = self.config.network_trash.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let description = format!("ゴミ箱へ移動（{} 件）", targets.len());
                    // ゴミ箱の無いネットワークドライブでは、ボリュームのルートのゴミ箱フォルダへ（R-076）
                    let results = targets.into_iter().map(|p| {
                        let r = fc_mac::trash::trash(&p, &trash_folder);
                        (p, r)
                    });
                    exec::record_external(&journal, &description, results.collect())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.finish(result, "ゴミ箱へ移動: ", false, window, cx)
            })
            .ok();
        })
        .detach();
    }

    // ---- キー操作 ----

    /// 登録済みのショートカット（移動・タグ付与・タグ削除）を照合する（R-002）。
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 検索欄に入力中のキーは、登録ショートカットとして扱わない
        if self.dialog.is_some()
            || event.is_held
            || self
                .search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }
        let pressed = &event.keystroke;
        if let Some(slot) = self.capturing.take() {
            cx.stop_propagation();
            match pressed.key.as_str() {
                "escape" => self.set_message("ショートカットの変更を取り消しました", false, cx),
                "backspace" | "delete" => self.assign_key(slot, None, cx),
                _ => self.assign_key(slot, Some(pressed.unparse()), cx),
            }
            return;
        }
        let hit =
            |key: &Option<String>| key.as_deref().is_some_and(|k| shortcut_matches(k, pressed));
        if let Some(f) = self.registry.folders.iter().find(|f| hit(&f.key)) {
            let dest = f.path.clone();
            cx.stop_propagation();
            self.move_to(dest, window, cx);
        } else if let Some(t) = self.registry.tags.iter().find(|t| hit(&t.add_key)) {
            let tag = t.name.clone();
            cx.stop_propagation();
            self.add_tags(vec![tag], window, cx);
        } else if let Some(t) = self.registry.tags.iter().find(|t| hit(&t.remove_key)) {
            let tag = t.name.clone();
            cx.stop_propagation();
            self.remove_tags(vec![tag], window, cx);
        } else if pressed.key == "space" && pressed.modifiers == gpui::Modifiers::none() {
            cx.stop_propagation();
            self.start_rename(&StartRename, window, cx);
        }
    }

    /// ↑↓ で動く行数。アイコン表示では1行（列数ぶん）。
    fn row_step(&self) -> isize {
        if self.view_mode == crate::icon_view::ViewMode::Icons {
            self.icon_cols.max(1) as isize
        } else {
            1
        }
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-self.row_step(), false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(self.row_step(), false, cx);
    }

    fn extend_up(&mut self, _: &ExtendUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(-self.row_step(), true, cx);
    }

    fn extend_down(&mut self, _: &ExtendDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_cursor(self.row_step(), true, cx);
    }

    /// カーソルの行が見えるようにスクロールする。アイコン表示ではセルのある行。
    pub(crate) fn scroll_to_cursor(&self, cursor: usize) {
        let item = if self.view_mode == crate::icon_view::ViewMode::Icons {
            cursor / self.icon_cols.max(1)
        } else {
            cursor
        };
        self.scroll.scroll_to_item(item, ScrollStrategy::Top);
    }

    fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.folder_selected = false;
        self.tree.move_cursor(delta, extend);
        if let Some(c) = self.tree.cursor {
            self.scroll_to_cursor(c);
        }
        self.update_preview(cx);
        cx.notify();
    }

    fn expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        // アイコン表示では → で次の項目へ
        if self.view_mode == crate::icon_view::ViewMode::Icons {
            return self.move_cursor(1, false, cx);
        }
        // フォルダを複数選んでいれば、全て開く（R-100）
        let dirs = self.selected_dir_rows();
        if dirs.len() > 1 {
            return self.expand_rows(&dirs, cx);
        }
        if let Some(c) = self.tree.cursor {
            self.expand_row(c, cx);
        }
    }

    /// 選んでいるフォルダの行（上から順）。
    pub(crate) fn selected_dir_rows(&self) -> Vec<usize> {
        (0..self.tree.len())
            .filter(|&ix| self.tree.is_selected(ix) && self.tree.rows[ix].entry.is_dir())
            .collect()
    }

    /// 複数の行をまとめて開く（R-100）。
    pub(crate) fn expand_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        // 開くと下に子の行が増えるので、下の行から開く
        for &ix in rows.iter().rev() {
            self.expand_row(ix, cx);
        }
    }

    /// 複数の行をまとめて閉じる（R-100）。
    pub(crate) fn collapse_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        // 閉じると下の行が詰まるので、下の行から閉じる
        for &ix in rows.iter().rev() {
            if self.tree.rows.get(ix).is_some_and(|r| r.expanded) {
                self.collapse_row(ix, cx);
            }
        }
        self.update_preview(cx);
    }

    /// 閉じる。閉じた行なら親の行へ移る（Finder と同じ）。
    fn collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode == crate::icon_view::ViewMode::Icons {
            return self.move_cursor(-1, false, cx);
        }
        // フォルダを複数選んでいれば、全て閉じる（R-100）
        let dirs = self.selected_dir_rows();
        if dirs.len() > 1 {
            return self.collapse_rows(&dirs, cx);
        }
        let Some(c) = self.tree.cursor.filter(|&c| c < self.tree.len()) else {
            return;
        };
        if self.tree.rows[c].expanded {
            self.collapse_row(c, cx);
        } else if let Some(parent) = self.tree.parent_of(c) {
            self.tree.click(parent, false, false);
            self.scroll.scroll_to_item(parent, ScrollStrategy::Top);
        }
        self.update_preview(cx);
        cx.notify();
    }

    fn open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        let selection = self.tree.selection();
        self.open_entries(selection, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.tree.select_all();
        cx.notify();
    }

    pub(crate) fn on_row_click(
        &mut self,
        ix: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        if event.click_count() >= 2 {
            if let Some(row) = self.tree.rows.get(ix) {
                let entry = row.entry.clone();
                self.open_entries(vec![entry], cx);
            }
            return;
        }
        let m = event.modifiers();
        self.folder_selected = false;
        self.tree.click(ix, m.platform, m.shift);
        self.update_preview(cx);
        cx.notify();
    }

    // ---- 描画 ----

    /// ツールバー（R-048・R-054）。Finder と同じくタイトルバーと一体で、ボタンは丸みのある形にする。
    /// アイコンにマウスを載せると機能とショートカットをバルーンで示す。下の段に今のパスを出す（R-055）。
    fn render_toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::chrome::{Tooltip, toolbar_icon};
        let theme = *theme;
        let icon_color = |enabled: bool| {
            if enabled {
                theme.fg.opacity(0.85)
            } else {
                theme.fg_muted.opacity(0.4)
            }
        };
        // 丸いボタン（1つで独立した物）
        let round = |id: &'static str,
                     icon: &'static str,
                     title: &'static str,
                     shortcut: Option<&'static str>,
                     enabled: bool,
                     active: bool| {
            div()
                .id(id)
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(BUTTON))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(if active {
                    theme.button_active
                } else {
                    theme.button_bg
                })
                .shadow_xs()
                .when(enabled && !active, |d| d.hover(|s| s.bg(theme.hover)))
                .child(toolbar_icon(icon, icon_color(enabled)))
                .tooltip(Tooltip::text(title, shortcut))
        };
        // 横長の丸いまとまりの中のボタン（戻る・進む、表示の切り替え）
        let segment = |id: &'static str,
                       icon: &'static str,
                       title: &'static str,
                       shortcut: Option<&'static str>,
                       enabled: bool,
                       active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(BUTTON + 4.0))
                .h(px(BUTTON - 6.0))
                .rounded_full()
                .when(active, |d| d.bg(theme.button_active))
                .when(enabled && !active, |d| d.hover(|s| s.bg(theme.hover)))
                .child(toolbar_icon(icon, icon_color(enabled)))
                .tooltip(Tooltip::text(title, shortcut))
        };
        let capsule = || {
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .h(px(BUTTON))
                .px(px(2.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(theme.button_bg)
                .shadow_xs()
        };
        let icons = self.view_mode == crate::icon_view::ViewMode::Icons;
        let has_selection = !self.tree.selected.is_empty();
        let (title, path) = self.place_title();
        let top = div()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .pr_3()
            .h(px(TOOLBAR_HEIGHT))
            .child(
                capsule()
                    .child(
                        segment(
                            "back",
                            "icons/back.svg",
                            "戻る",
                            Some("⌘["),
                            !self.back.is_empty(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.go_back(&GoBack, w, cx))),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).bg(theme.border))
                    .child(
                        segment(
                            "forward",
                            "icons/forward.svg",
                            "進む",
                            Some("⌘]"),
                            !self.forward.is_empty(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.go_forward(&GoForward, w, cx))),
                    ),
            )
            // 表示中の場所の名前。何も無い所をダブルクリックすると、Finder と同じくウィンドウを拡大する
            .child(
                div()
                    .id("title")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .ml_1()
                    .child(
                        div()
                            .id("title-text")
                            .truncate()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title)
                            .tooltip(Tooltip::text(path, None)),
                    )
                    .on_mouse_down(MouseButton::Left, titlebar_mouse_down),
            )
            .child(
                round(
                    "parent",
                    "icons/parent.svg",
                    "上のフォルダへ",
                    Some("⌘↑"),
                    self.current.parent().is_some(),
                    false,
                )
                .on_click(cx.listener(|this, _, w, cx| this.go_parent(&GoParent, w, cx))),
            )
            .child(
                round(
                    "rename",
                    "icons/rename.svg",
                    "名前を変更",
                    Some("Space"),
                    has_selection,
                    false,
                )
                .on_click(cx.listener(|this, _, w, cx| this.start_rename(&StartRename, w, cx))),
            )
            .child(
                round(
                    "trash",
                    "icons/trash.svg",
                    "ゴミ箱に入れる",
                    Some("⌘⌫"),
                    has_selection,
                    false,
                )
                .on_click(cx.listener(|this, _, w, cx| this.trash(&Trash, w, cx))),
            )
            .child(
                round(
                    "undo",
                    "icons/undo.svg",
                    "取り消す",
                    Some("⌘Z"),
                    !self.busy,
                    false,
                )
                .on_click(cx.listener(|this, _, w, cx| this.undo(&Undo, w, cx))),
            )
            .child(
                round(
                    "refresh",
                    "icons/refresh.svg",
                    "読み直す",
                    Some("⌘R"),
                    true,
                    false,
                )
                .on_click(cx.listener(|this, _, w, cx| this.refresh(&Refresh, w, cx))),
            )
            // 表示の切り替え（Finder と同じく一組のボタンにする）
            .child(
                capsule()
                    .child(
                        segment(
                            "view-list",
                            "icons/list.svg",
                            "リストで表示",
                            Some("⌘1"),
                            true,
                            !icons,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(crate::icon_view::ViewMode::List, cx)
                        })),
                    )
                    .child(
                        segment(
                            "view-icons",
                            "icons/grid.svg",
                            "アイコンで表示",
                            Some("⌘2"),
                            true,
                            icons,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(crate::icon_view::ViewMode::Icons, cx)
                        })),
                    ),
            )
            .child(
                round(
                    "preview",
                    "icons/preview.svg",
                    "プレビューを表示／隠す",
                    Some("⌘W"),
                    true,
                    self.show_preview,
                )
                .on_click(cx.listener(|this, _, w, cx| this.toggle_preview(&TogglePreview, w, cx))),
            )
            // 隠しファイルの表示の切り替え（R-093）
            .child(
                round(
                    "hidden",
                    "icons/eye.svg",
                    "隠しファイル・フォルダを表示／隠す",
                    Some("⌘G"),
                    true,
                    self.ui.show_hidden,
                )
                .on_click(cx.listener(|this, _, w, cx| this.toggle_hidden(&ToggleHidden, w, cx))),
            )
            // 検索欄（Finder と同じく両端が半円の形）
            .child(
                div()
                    .id("search-box")
                    .w(px(210.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .h(px(BUTTON))
                    .rounded_full()
                    .border_1()
                    .border_color(if self.search.is_some() {
                        theme.selection
                    } else {
                        theme.border
                    })
                    .bg(theme.button_bg)
                    .shadow_xs()
                    .text_sm()
                    .tooltip(Tooltip::text("検索（#タグ で絞り込み）", Some("⌘F")))
                    .child(toolbar_icon("icons/search.svg", theme.fg_muted))
                    .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                    .child(
                        div()
                            .id("search-mode")
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .text_xs()
                            .cursor_pointer()
                            .when(self.search_content, |d| {
                                d.bg(theme.selection).text_color(theme.selection_fg)
                            })
                            .when(!self.search_content, |d| {
                                d.bg(theme.button_active).text_color(theme.fg_muted)
                            })
                            .child(if self.search_content {
                                "内容"
                            } else {
                                "名前"
                            })
                            .tooltip(Tooltip::text(
                                "名前で検索するか、Spotlight で内容を検索するかを切り替える",
                                None,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_search_mode(cx))),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.border)
            .child(top)
            .child(self.render_path_bar(&theme, cx))
    }

    /// 今のパス（R-055）。フォルダ名をクリックするとそのフォルダへ移る。
    fn render_path_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let segments = self.path_segments();
        let last = segments.len().saturating_sub(1);
        let folder_selected = self.folder_selected && self.search.is_none();
        let mut bar = div()
            .id("path-bar")
            .flex()
            .items_center()
            .gap_0p5()
            .h(px(PATH_BAR_HEIGHT))
            .px_3()
            .overflow_hidden()
            .text_xs()
            .text_color(theme.fg_muted);
        for (i, (label, path)) in segments.into_iter().enumerate() {
            if i > 0 {
                bar = bar.child(
                    gpui::svg()
                        .path(crate::assets::CHEVRON_PATH)
                        .size(px(8.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted),
                );
            }
            let icon = path.as_ref().map(|p| {
                crate::file_icons::icon_element(
                    self.icon_for_path(
                        p,
                        fc_core::listing::EntryKind::Dir,
                        crate::file_icons::SMALL_ICON_PX,
                        cx,
                    ),
                    gpui::rems(0.9),
                    None,
                )
            });
            let drop_path = path.clone();
            bar = bar.child(
                div()
                    .id(("crumb", i))
                    // 項目を落とすと、その場所へ移動する（R-096）
                    .when_some(drop_path, |d, p| self.drop_into(d, p, theme, cx))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_full()
                    .min_w_0()
                    // 最後（今の場所）は縮めず、前の物から縮める
                    .when(i == last, |d| {
                        d.flex_shrink_0()
                            .text_color(theme.fg)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    // 表示中のフォルダ自体を選んでいるときは、今の場所を選択の色にする（R-081）
                    .when(i == last && folder_selected, |d| {
                        d.bg(theme.selection).text_color(theme.selection_fg)
                    })
                    .children(icon)
                    .child(div().truncate().child(label))
                    .when_some(path.filter(|_| i != last), |d, path| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(theme.hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus);
                                this.navigate(path.clone(), cx);
                            }))
                    }),
            );
        }
        bar
    }

    /// パスの表示の区切り（名前と、クリックで移るフォルダ）。ホームの下ならホームから、
    /// 外付けのディスクならそのディスクから、それ以外は Macintosh HD から並べる。
    fn path_segments(&self) -> Vec<(SharedString, Option<PathBuf>)> {
        if let Some(tag) = self.search.as_ref().and_then(|s| s.tag.as_ref()) {
            return vec![("タグ".into(), None), (self.tag_display(tag).into(), None)];
        }
        let dir = match &self.search {
            Some(s) => s.root.clone(),
            None => self.current.clone(),
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let (mut base, label): (PathBuf, String) = match &home {
            Some(h) if dir.starts_with(h) => (h.clone(), "ホーム".to_owned()),
            _ => match dir
                .strip_prefix("/Volumes")
                .ok()
                .and_then(|r| r.iter().next())
            {
                Some(vol) => (
                    Path::new("/Volumes").join(vol),
                    vol.to_string_lossy().into_owned(),
                ),
                None => (PathBuf::from("/"), "Macintosh HD".to_owned()),
            },
        };
        let rest: Vec<_> = dir
            .strip_prefix(&base)
            .map(|r| r.iter().map(|c| c.to_owned()).collect())
            .unwrap_or_default();
        let mut segments = vec![(SharedString::from(label), Some(base.clone()))];
        for c in rest {
            base.push(&c);
            let name = c.to_string_lossy().into_owned();
            // タグを除いた名前で示す
            let name = fc_core::TaggedName::parse(&name, true)
                .map(|p| p.base.to_owned())
                .filter(|b| !b.is_empty())
                .unwrap_or(name);
            segments.push((name.into(), Some(base.clone())));
        }
        if let Some(s) = &self.search {
            segments.push((format!("「{}」の検索結果", s.query).into(), None));
        }
        segments
    }

    /// ツールバーに出す場所の名前と、バルーンに出す説明（フォルダならパス）。
    fn place_title(&self) -> (SharedString, SharedString) {
        if let Some(search) = &self.search {
            if let Some(tag) = &search.tag {
                return (
                    self.tag_display(tag).into(),
                    format!("タグ {tag} の付いた項目").into(),
                );
            }
            return (
                format!("「{}」の検索結果", search.query).into(),
                search.root.display().to_string().into(),
            );
        }
        let name = self
            .current
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Macintosh HD".to_owned());
        let name = fc_core::TaggedName::parse(&name, true)
            .map(|p| p.base.to_owned())
            .filter(|b| !b.is_empty())
            .unwrap_or(name);
        (name.into(), self.current.display().to_string().into())
    }

    /// 一覧表示の列の枠（幅と余白）。見出しと行で共通にして、位置を揃える。
    /// 狭いときは、名前の列に最低限の幅を残してタグの列が縮む。
    fn column_cell(&self, col: Col) -> gpui::Div {
        let c = &self.ui.columns;
        let cell = div().flex().items_center().overflow_hidden();
        match col {
            Col::Name => cell.flex_1().min_w(px(NAME_MIN_WIDTH)),
            Col::Tags => cell
                .w(px(c.tags))
                .flex_shrink()
                .min_w(px(30.0))
                .gap_1()
                .px_1(),
            Col::Size => cell.w(px(c.size)).flex_shrink_0().justify_end().px_2(),
            Col::Date => cell.w(px(c.date)).flex_shrink_0().px_2(),
        }
    }

    /// 列の見出し。クリックで並び替え（R-040）、ドラッグで列の入れ替え（R-050）、境界のドラッグで幅を変える（R-022）。
    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::chrome::ColumnDrag;
        let order = self.ui.column_order.clone();
        let name_pos = order.iter().position(|c| *c == Col::Name).unwrap_or(0);
        let theme = *theme;
        let mut header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h(px(24.0))
            .mx_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.fg_muted);
        for (i, col) in order.iter().copied().enumerate() {
            let sorted = (self.ui.sort.col == col).then_some(self.ui.sort.descending);
            let arrow = sorted.map(|desc| {
                gpui::svg()
                    .path(if desc {
                        "icons/sort-down.svg"
                    } else {
                        "icons/sort-up.svg"
                    })
                    .size(px(10.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted)
            });
            let label = div()
                .truncate()
                .when(sorted.is_some(), |d| {
                    d.text_color(theme.fg)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .child(col.label());
            let mut cell = self
                .column_cell(col)
                .id(("col", i))
                .relative()
                .h_full()
                .gap_1()
                .when(col == Col::Name, |d| d.pl(px(INDENT + 4.0)))
                .child(label)
                .children(arrow);
            if col != Col::Name {
                // 名前の列より左の列は右端、右の列は左端の境界で幅を変える（名前の列が幅を受け持つ）
                let right_edge = i < name_pos;
                cell = cell.child(self.column_resize_handle(col, right_edge, i, &theme, cx));
            }
            header = header.child(
                cell.hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.sort_by_column(col, cx)))
                    .on_drag(ColumnDrag(col), |d, _, _, cx| cx.new(|_| *d))
                    .drag_over::<ColumnDrag>(move |s, _, _, _| s.bg(theme.selection.opacity(0.18)))
                    .on_drop(cx.listener(move |this, d: &ColumnDrag, _, cx| {
                        this.ui.move_column(d.0, col);
                        this.save_ui();
                        cx.notify();
                    })),
            );
        }
        header
    }

    fn column_resize_handle(
        &self,
        col: Col,
        right_edge: bool,
        i: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(("resize", i))
            .absolute()
            .when(right_edge, |d| d.right(px(-4.0)))
            .when(!right_edge, |d| d.left(px(-4.0)))
            .top_0()
            .bottom_0()
            .w(px(8.0))
            .cursor_col_resize()
            .flex()
            .justify_center()
            .child(div().w(px(1.0)).h(px(14.0)).my_auto().bg(theme.border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let sign = if right_edge { 1.0 } else { -1.0 };
                    this.drag = Some(Drag {
                        target: DragTarget::Column(col, sign),
                        start_x: f32::from(e.position.x),
                        start_w: this.column_width(col),
                    });
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    /// ペインの境界（左ペインと右ペイン、右ペインとプレビュー。R-047）。ドラッグで幅を変える。
    fn pane_resize_handle(
        &self,
        id: &'static str,
        target: DragTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div().w(px(0.0)).h_full().relative().child(
            div()
                .id(id)
                .absolute()
                .left(px(-4.0))
                .w(px(6.0))
                .top_0()
                .bottom_0()
                .cursor_col_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let start_w = match target {
                            DragTarget::Sidebar => this.ui.sidebar_width,
                            _ => this.ui.preview_width,
                        };
                        this.drag = Some(Drag {
                            target,
                            start_x: f32::from(e.position.x),
                            start_w,
                        });
                    }),
                ),
        )
    }

    fn column_width(&self, col: Col) -> f32 {
        let c = &self.ui.columns;
        match col {
            Col::Tags => c.tags,
            Col::Size => c.size,
            Col::Date => c.date,
            Col::Name => 0.0,
        }
    }

    /// 列や枠の境界のドラッグ中のマウス移動。
    pub(crate) fn on_drag_move(
        &mut self,
        e: &gpui::MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag else {
            return;
        };
        let dx = f32::from(e.position.x) - drag.start_x;
        match drag.target {
            DragTarget::Column(col, sign) => {
                let width = (drag.start_w + sign * dx).clamp(40.0, 800.0);
                let c = &mut self.ui.columns;
                match col {
                    Col::Tags => c.tags = width,
                    Col::Size => c.size = width,
                    Col::Date => c.date = width,
                    Col::Name => {}
                }
            }
            DragTarget::Sidebar => {
                let (min, max) = crate::ui_state::SIDEBAR_WIDTH_RANGE;
                self.ui.sidebar_width = (drag.start_w + dx).clamp(min, max);
            }
            DragTarget::Preview => {
                let (min, max) = crate::ui_state::PREVIEW_WIDTH_RANGE;
                self.ui.preview_width = (drag.start_w - dx).clamp(min, max);
            }
            DragTarget::IconSize => {
                let (min, max) = crate::icon_view::ICON_SIZE_RANGE;
                self.ui.icon_size = (drag.start_w + dx * Self::icon_size_per_px()).clamp(min, max);
            }
        }
        cx.notify();
    }

    pub(crate) fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save_ui();
            cx.notify();
        }
    }

    /// アイコンの大きさのスライダーのドラッグを始める（R-058）。
    pub(crate) fn start_icon_size_drag(&mut self, x: f32) {
        self.drag = Some(Drag {
            target: DragTarget::IconSize,
            start_x: x,
            start_w: self.icon_size(),
        });
    }

    /// 解放を予約した画像を GPUI のキャッシュと描画用の領域から外す（描画のたびに呼ぶ）。
    fn flush_released_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in std::mem::take(&mut self.released_images) {
            let resource = gpui::Resource::Path(path.into());
            if let Some(Ok(image)) = window.get_asset::<gpui::ImgResourceLoader>(&resource, cx) {
                cx.drop_image(image, Some(window));
            }
            cx.remove_asset::<gpui::ImgResourceLoader>(&resource);
        }
    }

    /// 列名のクリック: その列で並べる。同じ列ならもう一度で逆順（R-040）。
    pub(crate) fn sort_by_column(&mut self, col: Col, cx: &mut Context<Self>) {
        let sort = &mut self.ui.sort;
        if sort.col == col {
            sort.descending = !sort.descending;
        } else {
            sort.col = col;
            sort.descending = false;
        }
        self.save_ui();
        self.apply_sort();
        if let Some(c) = self.tree.cursor {
            self.scroll_to_cursor(c);
        }
        cx.notify();
    }

    /// 一覧を今の並び順で並べ替える（R-040・R-041）。読み込むたびに呼ぶ。
    pub(crate) fn apply_sort(&mut self) {
        let sort = self.ui.sort;
        let key = match sort.col {
            Col::Name => SortKey::Name,
            Col::Tags => SortKey::Tags,
            Col::Size => SortKey::Size,
            Col::Date => SortKey::Date,
        };
        let folders_first = self.ui.appearance.folders_first;
        let sizes = &self.sizes;
        self.tree
            .sort_with(&|a, b| compare_entries(key, sort.descending, folders_first, sizes, a, b));
    }

    /// フォルダを先に並べるかを切り替える（R-041）。
    /// 移動・タグの編集などの前に確認画面を出すか（R-094）。設定画面の値、無ければ `config.toml`。
    /// スキップや警告がある計画は、これがオフでも確認画面を出す。
    pub(crate) fn confirm_enabled(&self) -> bool {
        self.ui.confirm.unwrap_or(self.config.confirm)
    }

    pub(crate) fn toggle_confirm(&mut self, cx: &mut Context<Self>) {
        self.ui.confirm = Some(!self.confirm_enabled());
        self.save_ui();
        cx.notify();
    }

    pub(crate) fn toggle_folders_first(&mut self, cx: &mut Context<Self>) {
        self.ui.appearance.folders_first = !self.ui.appearance.folders_first;
        self.save_ui();
        self.apply_sort();
        cx.notify();
    }

    /// 設定画面を開く（R-026）。
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let mut fonts: Vec<String> = cx.text_system().all_font_names();
        fonts.retain(|f| !f.starts_with('.'));
        fonts.sort_by_key(|f| f.to_lowercase());
        fonts.dedup();
        let fonts = fonts.into_iter().map(SharedString::from).collect();
        let state = self.new_settings_state(fonts, window, cx);
        self.dialog = Some(Dialog::Settings(Box::new(state)));
        window.focus(&self.dialog_focus);
        cx.notify();
    }

    /// 文字の大きさを変える。行の高さなども比例して変わる（R-026）。
    pub(crate) fn set_font_size(&mut self, size: f32, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = crate::ui_state::FONT_SIZE_RANGE;
        let size = size.clamp(min, max);
        self.ui.appearance.font_size = size;
        window.set_rem_size(px(size));
        self.save_ui();
        cx.notify();
    }

    /// フォルダ名の太字を切り替える（R-035）。
    pub(crate) fn toggle_bold_folders(&mut self, cx: &mut Context<Self>) {
        self.ui.appearance.bold_folders = !self.ui.appearance.bold_folders;
        self.save_ui();
        cx.notify();
    }

    /// フォントのファミリーを変える。`None` ならシステム標準（R-026）。
    pub(crate) fn set_font_family(&mut self, family: Option<String>, cx: &mut Context<Self>) {
        self.ui.appearance.font_family = family;
        self.save_ui();
        cx.notify();
    }

    /// 隠し項目の表示を切り替える（R-030）。
    fn toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.ui.show_hidden = !self.ui.show_hidden;
        self.save_ui();
        let state = if self.ui.show_hidden {
            "表示します"
        } else {
            "隠します"
        };
        self.set_message(format!("隠しファイル・フォルダを{state}（⌘G）"), false, cx);
        self.reload(Vec::new(), cx);
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::for_appearance(window.appearance());
        let focused = self.focus.is_focused(window);
        let searching = self.search.is_some();
        let order = self.ui.column_order.clone();
        range
            .filter_map(|ix| {
                let row = self.tree.rows.get(ix)?;
                let entry = row.entry.clone();
                let selected = self.tree.is_selected(ix);
                let (bg, fg, muted) = match (selected, focused) {
                    (true, true) => (
                        Some(theme.selection),
                        theme.selection_fg,
                        theme.selection_fg,
                    ),
                    (true, false) => (Some(theme.selection_unfocused), theme.fg, theme.fg_muted),
                    (false, _) => (
                        (ix % 2 == 1).then_some(theme.row_alt),
                        theme.fg,
                        theme.fg_muted,
                    ),
                };
                // Finder と同じ山形の印。開いたら 90 度回して下向きにする（R-024）
                let expanded = row.expanded;
                let depth = row.depth;
                let mut disclosure = entry.is_dir().then(|| {
                    gpui::svg()
                        .path(crate::assets::CHEVRON_PATH)
                        .size(px(11.0))
                        .text_color(muted)
                        .when(expanded, |s| {
                            s.with_transformation(gpui::Transformation::rotate(gpui::radians(
                                std::f32::consts::FRAC_PI_2,
                            )))
                        })
                });
                let mut line = div()
                    .id(("row", ix))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .h(gpui::rems(ROW_REMS))
                    .rounded(px(5.0))
                    .text_sm()
                    .text_color(fg)
                    .when_some(bg, |d, bg| d.bg(bg));
                // 行をドラッグしてフォルダへ落とすと移動する（R-096）
                if let Some(drag) = self.files_drag(ix) {
                    line = line.on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()));
                }
                if entry.is_dir() {
                    line = self.drop_into(line, entry.path.clone(), &theme, cx);
                }
                for col in &order {
                    let cell = self.column_cell(*col);
                    let cell = match col {
                        Col::Name => cell
                            .pl(px(depth as f32 * INDENT))
                            .child(
                                div()
                                    .id(("disclosure", ix))
                                    .w(px(INDENT))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .children(disclosure.take())
                                    .when(entry.is_dir(), |d| {
                                        d.cursor_pointer().on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.toggle_row(ix, cx);
                                            },
                                        ))
                                    }),
                            )
                            // Finder と同じアイコン（R-036）。自動タグのフォルダはタグ色の印を重ねる（R-037）
                            .child(div().mx_1().child(crate::file_icons::icon_element(
                                self.file_icon(&entry, crate::file_icons::SMALL_ICON_PX, cx),
                                gpui::rems(1.0),
                                self.auto_tag_badge(&entry, false),
                            )))
                            // 名前で開けない NFD の名前は赤の ⚠（R-103・R-104・R-106）
                            .when(entry.unreachable, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .mr_1()
                                        .text_color(gpui::red())
                                        .child("⚠"),
                                )
                            })
                            .child(
                                div()
                                    .truncate()
                                    // 検索結果では名前を優先して表示し、後ろの場所の表示を切り詰める
                                    .when(searching, |d| {
                                        d.flex_shrink_0().max_w(gpui::relative(0.6))
                                    })
                                    // フォルダは太字（R-025・R-035）
                                    .when(entry.is_dir() && self.ui.appearance.bold_folders, |d| {
                                        d.font_weight(gpui::FontWeight::BOLD)
                                    })
                                    .child(SharedString::from(entry.display_name.clone())),
                            )
                            // 検索結果では、検索範囲からの場所を添える
                            .when_some(
                                search_location(
                                    &entry,
                                    self.search.as_ref(),
                                    &self.registry.places,
                                ),
                                |d, loc| {
                                    d.child(
                                        div()
                                            .ml_2()
                                            .truncate()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(loc),
                                    )
                                },
                            ),
                        Col::Tags => {
                            let mut cell = cell;
                            for (k, tag) in entry.tags.iter().enumerate() {
                                cell = cell.child(self.tag_chip_with_menu(ix, k, tag, &theme, cx));
                            }
                            cell
                        }
                        Col::Size => cell.text_color(muted).child(self.size_text(&entry)),
                        Col::Date => cell.text_color(muted).child(format_time(entry.modified)),
                    };
                    line = line.child(cell);
                }
                // 行は左右に少し余白を取り、角を丸める（Finder と同じ）
                Some(
                    div()
                        .w_full()
                        .px_2()
                        .child(
                            line.w_full()
                                .on_click(cx.listener(move |this, event, window, cx| {
                                    this.on_row_click(ix, event, window, cx)
                                }))
                                // 行の上の押下は、一覧の空いている所のクリック（R-081）として扱わない
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_context_menu(ix, event.position, window, cx)
                                    }),
                                ),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// 一覧のタグの札。右クリックでそのタグを除去するメニューを出す（R-052）。
    pub(crate) fn tag_chip_with_menu(
        &self,
        ix: usize,
        k: usize,
        tag: &TagName,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = tag.clone();
        div()
            .id(("chip", ix * 64 + k.min(63)))
            .flex_shrink_0()
            .child(tag_chip(tag, &self.vocab, theme))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_chip_menu(ix, t.clone(), event.position, window, cx);
                }),
            )
    }

    fn render_status(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.tree.selected.len();
        let (text, is_error) = if let Some(job) = self.jobs.last() {
            // 同時に動いている処理が複数あれば、最後に始めた物を出し、ほかの数を添える（R-132）
            let more = self.jobs.len() - 1;
            let status = job.status();
            (
                if more > 0 {
                    format!("{status}　ほか {more} 件の処理")
                } else {
                    status
                },
                false,
            )
        } else if let Some(name) = &self.reconnecting {
            (format!("接続中: {name}…"), false)
        } else if self.loading {
            ("読み込み中…".to_owned(), false)
        } else if let Some(search) = self.search.as_ref().filter(|s| s.running) {
            (format!("検索中…（{}）", search.root.display()), false)
        } else if let Some((text, is_error)) = &self.message {
            (text.clone(), *is_error)
        } else if self.folder_selected && selected == 0 && self.search.is_none() {
            let name = self.current.file_name().map_or_else(
                || self.current.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            (format!("「{name}」（表示中のフォルダ）を選択"), false)
        } else if selected > 0 {
            (
                format!("{} 項目中 {selected} 項目を選択", self.tree.len()),
                false,
            )
        } else if let Some(search) = &self.search {
            let more = if search.truncated {
                format!("（上限 {SEARCH_LIMIT} 件で打ち切り）")
            } else {
                String::new()
            };
            (
                format!(
                    "{} 件見つかりました{}{more}。Esc で検索を終える",
                    self.tree.len(),
                    if search.content {
                        "（内容検索）"
                    } else {
                        ""
                    }
                ),
                false,
            )
        } else {
            (format!("{} 項目", self.tree.len()), false)
        };
        div()
            .h(px(26.0))
            .px_3()
            .flex()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.toolbar_bg)
            .text_xs()
            .text_color(if is_error {
                gpui::red()
            } else {
                theme.fg_muted
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().truncate().child(text))
                    // 失敗した項目のフォルダ（青字。クリックで開く。R-125）
                    .when_some(
                        self.message_link
                            .clone()
                            .filter(|_| self.job_count() == 0 && !self.loading),
                        |d, path| d.child(folder_link("status-link", &path, cx)),
                    ),
            )
            .children({
                let compact = self.jobs.len() > 1;
                let mut controls = Vec::new();
                for job in &self.jobs {
                    controls.push(
                        self.render_job_controls(job, compact, theme, cx)
                            .into_any_element(),
                    );
                }
                controls
            })
            // 実行中のバックアップ（R-114）
            .children(self.render_backup_status(theme, cx))
            .when_some(self.idx.status.clone(), |d, status| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .pl_2()
                        .text_color(theme.fg_muted)
                        .child(status),
                )
            })
            // アイコン表示では、Finder と同じく右下にアイコンの大きさのスライダーを出す（R-058）
            .when(self.view_mode == crate::icon_view::ViewMode::Icons, |d| {
                d.child(div().pl_3().child(self.render_icon_slider(theme, cx)))
            })
            // 版を常に右端に出す（dotfiles の shared-references/dev/versioning.md）
            .child(
                div()
                    .flex_shrink_0()
                    .pl_3()
                    .text_color(theme.fg_muted)
                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
            )
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        self.flush_released_images(window, cx);
        self.load_target_dirs(cx);
        let icons = self.view_mode == crate::icon_view::ViewMode::Icons;
        let list = if icons {
            self.icon_cols = self.icon_columns(window);
            let rows = self.tree.len().div_ceil(self.icon_cols);
            uniform_list(
                "icons",
                rows,
                cx.processor(|this, range: Range<usize>, window, cx| {
                    this.render_icon_rows(range, window, cx)
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_empty_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_empty_right_down))
        } else {
            uniform_list(
                "rows",
                self.tree.len(),
                cx.processor(|this, range: Range<usize>, window, cx| {
                    this.render_rows(range, window, cx)
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_empty_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_empty_right_down))
        };
        // Finder 等から一覧の空いている所に落とすと、表示中のフォルダへ入れる（R-134）
        let list = self.drop_into_current(list, cx);
        let preview = self.render_preview_pane(&theme);
        div()
            .key_context(if self.capturing.is_some() {
                CAPTURE_CONTEXT
            } else {
                CONTEXT
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::extend_up))
            .on_action(cx.listener(Self::extend_down))
            .on_action(cx.listener(Self::expand))
            .on_action(cx.listener(Self::collapse))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::go_parent))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::undo))
            // アプリを切り替えて戻ると確認画面のフォーカスが外れることがあるため、全体でも受ける
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if this.dialog.is_some() {
                    this.confirm_dialog(window, cx);
                } else {
                    this.start_rename(&StartRename, window, cx);
                }
            }))
            .on_action(cx.listener(Self::start_rename))
            .on_action(cx.listener(Self::trash))
            .on_action(cx.listener(|this, _: &CopyFiles, _, cx| this.copy_files(cx)))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::toggle_hidden))
            .on_action(cx.listener(|this, _: &RebuildIndex, _, cx| this.rebuild_index(cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenTags, window, cx| this.open_tags_window(window, cx)),
            )
            .when_some(self.ui.appearance.font_family.clone(), |d, family| {
                d.font_family(family)
            })
            .on_mouse_move(cx.listener(Self::on_drag_move))
            // 項目のドラッグがウィンドウの外へ出たら macOS のドラッグにする（R-134）
            .on_drag_move(cx.listener(Self::on_files_drag_move))
            .on_action(cx.listener(|this, _: &GetInfo, _, cx| this.show_info(cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_drag(cx)),
            )
            .on_action(cx.listener(|this, _: &ViewList, _, cx| {
                this.set_view_mode(crate::icon_view::ViewMode::List, cx)
            }))
            .on_action(cx.listener(|this, _: &ViewIcons, _, cx| {
                this.set_view_mode(crate::icon_view::ViewMode::Icons, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelJob, _, cx| this.cancel_job(cx)))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::cut_files))
            .on_action(cx.listener(Self::paste_files))
            .on_action(cx.listener(|this, _: &ShowVersion, _, cx| {
                this.set_message(
                    format!("file-classifier {}", env!("CARGO_PKG_VERSION")),
                    false,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if !this.jobs.is_empty() {
                    this.cancel_job(cx);
                } else if this.context_menu.is_some() {
                    this.close_context_menu(cx);
                } else if this.dialog.is_some() {
                    this.close_dialog(window, cx);
                } else if this.search.is_some() {
                    this.end_search(window, cx);
                }
            }))
            .size_full()
            .relative()
            .flex()
            .bg(theme.bg)
            .text_color(theme.fg)
            // Finder と同じく、左ペインはウィンドウの上端から下端まで（信号機のボタンは左ペインの上に載る）
            .child(self.render_sidebar(&theme, cx))
            .child(self.pane_resize_handle("resize-sidebar", DragTarget::Sidebar, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_toolbar(&theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .when(!icons, |d| d.child(self.render_header(&theme, cx)))
                                    .child(list),
                            )
                            .when_some(preview, |d, pane| {
                                d.child(self.pane_resize_handle(
                                    "resize-preview",
                                    DragTarget::Preview,
                                    cx,
                                ))
                                .child(pane)
                            }),
                    )
                    .child(self.render_status(&theme, cx)),
            )
            .when_some(self.render_context_menu(&theme, window, cx), |d, menu| {
                d.child(menu)
            })
            .when_some(self.render_dialog(&theme, cx), |d, dialog| d.child(dialog))
    }
}

/// タグの小さな札（R-051: 白地に、タグの色の枠と文字）。
pub(crate) fn tag_chip(tag: &TagName, vocab: &Vocabulary, _theme: &Theme) -> impl IntoElement {
    let color: Hsla = tag_color(vocab.get(tag).and_then(|i| i.color.as_deref()));
    // 両端が半円の形（R-054）
    div()
        .px_2()
        .rounded_full()
        .text_xs()
        .bg(gpui::white())
        .border_1()
        .border_color(color.opacity(0.7))
        .text_color(color)
        .flex_shrink_0()
        .child(SharedString::from(tag.to_string()))
}

/// 重ねきれなかったタグの数の札（「+2」）。
pub(crate) fn more_chip(n: usize, theme: &Theme) -> impl IntoElement {
    div()
        .px_1p5()
        .rounded_full()
        .text_xs()
        .bg(gpui::white())
        .border_1()
        .border_color(theme.border)
        .text_color(theme.fg_muted)
        .flex_shrink_0()
        .child(format!("+{n}"))
}

/// ツールバーの何も無い所でマウスを押したとき: ダブルクリックならウィンドウを拡大（システム設定どおり）、
/// それ以外はウィンドウの移動を始める（R-048。`fc_mac::window` の説明を参照）。
pub(crate) fn titlebar_mouse_down(e: &MouseDownEvent, window: &mut Window, _: &mut gpui::App) {
    if e.click_count >= 2 {
        window.titlebar_double_click();
    } else {
        fc_mac::window::drag_window();
    }
}

/// 登録されたショートカット（GPUI の書式）と押されたキーが一致するか。
/// 書式が不正なショートカットは一致しない。
pub(crate) fn shortcut_matches(binding: &str, pressed: &Keystroke) -> bool {
    Keystroke::parse(binding)
        .is_ok_and(|b| b.modifiers == pressed.modifiers && b.key.eq_ignore_ascii_case(&pressed.key))
}

/// 2つのショートカットの書式が同じキーを指すか（`Shift-A` と `shift-a` 等）。
pub(crate) fn shortcut_eq(a: &str, b: &str) -> bool {
    match (Keystroke::parse(a), Keystroke::parse(b)) {
        (Ok(x), Ok(y)) => x.modifiers == y.modifiers && x.key.eq_ignore_ascii_case(&y.key),
        _ => a == b,
    }
}

/// ショートカットを表示用の記号にする（`shift-i` → `⇧I`）。
pub(crate) fn shortcut_label(binding: &str) -> String {
    let Ok(k) = Keystroke::parse(binding) else {
        return binding.to_owned();
    };
    let mut s = String::new();
    for (on, sym) in [
        (k.modifiers.control, "⌃"),
        (k.modifiers.alt, "⌥"),
        (k.modifiers.shift, "⇧"),
        (k.modifiers.platform, "⌘"),
    ] {
        if on {
            s.push_str(sym);
        }
    }
    let key = match k.key.as_str() {
        "space" => "Space".to_owned(),
        "backspace" => "⌫".to_owned(),
        "delete" => "⌦".to_owned(),
        "tab" => "⇥".to_owned(),
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        other => other.to_uppercase(),
    };
    s + &key
}

/// 検索結果の項目の場所（検索範囲から見た親フォルダ）。検索中でなければ `None`。
fn search_location(
    entry: &Entry,
    search: Option<&SearchState>,
    locations: &[PathBuf],
) -> Option<String> {
    let search = search?;
    let parent = entry.path.parent()?;
    if search.tag.is_some() {
        // タグの一覧は索引の全体から集めるので、場所は一番近い Locations（追加した場所・ホーム）からの相対で示す
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut roots: Vec<(String, &Path)> = locations
            .iter()
            .map(|l| {
                (
                    l.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    l.as_path(),
                )
            })
            .collect();
        if let Some(h) = home.as_deref() {
            roots.push(("~".to_owned(), h));
        }
        let best = roots
            .iter()
            .filter(|(_, r)| parent.starts_with(r))
            .max_by_key(|(_, r)| r.as_os_str().len());
        return Some(match best {
            Some((label, root)) => {
                let rel = parent.strip_prefix(root).unwrap_or(parent);
                if rel.as_os_str().is_empty() {
                    format!("{label}/")
                } else {
                    format!("{label}/{}/", rel.display())
                }
            }
            None => parent.display().to_string(),
        });
    }
    let rel = parent.strip_prefix(&search.root).ok()?;
    Some(if rel.as_os_str().is_empty() {
        "./".to_owned()
    } else {
        format!("{}/", rel.display())
    })
}

/// リネームのうち、自動タグがオンのフォルダでタグが変わったもの（変更後のパス）。
fn retagged_auto_dirs(renames: &[(PathBuf, PathBuf)]) -> Vec<PathBuf> {
    let tags_of = |p: &Path| {
        let name = p.file_name()?.to_str()?.to_owned();
        fc_core::TaggedName::parse(&name, true).map(|t| t.tags)
    };
    renames
        .iter()
        .filter(|(_, to)| to.is_dir() && autotag::is_enabled(to))
        .filter(|(from, to)| {
            let (mut a, mut b) = (
                tags_of(from).unwrap_or_default(),
                tags_of(to).unwrap_or_default(),
            );
            a.sort();
            b.sort();
            a != b
        })
        .map(|(_, to)| to.clone())
        .collect()
}

/// 操作で変わったパスを、変更後のパスに読み替える。リネームは実行した順に当てはめる
/// （中の項目の後にフォルダの名前を変えたときも、両方の変更を反映するため）。
fn map_path(path: &Path, renames: &[(PathBuf, PathBuf)]) -> PathBuf {
    let mut path = path.to_owned();
    for (from, to) in renames {
        if let Ok(rest) = path.strip_prefix(from) {
            path = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
        }
    }
    path
}

/// 変更日を `2026/10/12 14:03` の形にする（ローカル時刻）。
fn format_time(time: Option<SystemTime>) -> String {
    time.map_or_else(
        || "--".to_owned(),
        |t| {
            chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y/%m/%d %H:%M")
                .to_string()
        },
    )
}

/// クリックで開けるフォルダ名（青字。R-125）。ファイルならそのフォルダの名前を出し、開いて選ぶ。
pub(crate) fn folder_link(
    id: impl Into<gpui::ElementId>,
    path: &Path,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let target = path.to_owned();
    let folder = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let name = folder.file_name().map_or_else(
        || folder.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    div()
        .id(id)
        .flex_shrink_0()
        .text_color(gpui::blue())
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(format!("📁 {name}"))
        .tooltip(crate::chrome::Tooltip::text(
            format!("クリックで開く: {}", path.display()),
            None,
        ))
        .on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.focus);
            this.reveal(&target, cx);
        }))
}

/// 計画の説明（「タグ付与 [wk]（10 件）」など）から、件数の括弧を除いた処理の名前。
fn plan_label(description: &str) -> String {
    description
        .split_once('（')
        .map_or(description, |(head, _)| head)
        .trim()
        .to_owned()
}

/// 進み具合を出す時間の掛かる処理（R-065）。処理の側が `permille` を更新し、`cancel` を見る。
pub(crate) struct Job {
    /// 処理の番号（[`Workspace::start_job`] が付ける）。
    pub id: u64,
    /// 「zip に圧縮」など。
    pub label: String,
    pub count: usize,
    /// 進み具合（0〜1000）。
    pub permille: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    /// 今の項目の説明（「3/10 名前」など。R-111）。空なら件数だけを出す。
    pub detail: Arc<std::sync::Mutex<String>>,
    /// 始めた時刻（経過時間を出す）。
    pub started: std::time::Instant,
}

impl Job {
    pub fn new(label: String, count: usize) -> Self {
        Self {
            id: 0,
            label,
            count,
            permille: Arc::default(),
            cancel: Arc::default(),
            detail: Arc::default(),
            started: std::time::Instant::now(),
        }
    }

    pub fn fraction(&self) -> f32 {
        (self.permille.load(Ordering::Relaxed) as f32 / 1000.0).clamp(0.0, 1.0)
    }

    fn status(&self) -> String {
        if self.cancel.load(Ordering::Relaxed) {
            format!("{}をキャンセルしています…", self.label)
        } else {
            let detail = self.detail.lock().map(|d| d.clone()).unwrap_or_default();
            let secs = self.started.elapsed().as_secs();
            let elapsed = if secs > 0 {
                format!("・{secs} 秒")
            } else {
                String::new()
            };
            if detail.is_empty() {
                format!(
                    "{}中… {}%（{} 件{elapsed}）",
                    self.label,
                    (self.fraction() * 100.0).floor() as u32,
                    self.count
                )
            } else {
                format!(
                    "{}中… {}%（{detail}{elapsed}）",
                    self.label,
                    (self.fraction() * 100.0).floor() as u32,
                )
            }
        }
    }
}

impl Workspace {
    /// 処理を始める。終わるまで、ステータスバーの進み具合を描き直し続ける。
    /// 処理の番号を返す（終わったら [`Self::end_job`] に渡す）。ほかの処理と同時に動かせる（R-132）。
    pub(crate) fn start_job(
        &mut self,
        mut job: Job,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_job_id;
        self.next_job_id += 1;
        job.id = id;
        let first = self.jobs.is_empty();
        self.jobs.push(job);
        self.message = None;
        cx.notify();
        // 描き直しのタイマーは1つで足りる
        if !first {
            return id;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let running = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        !this.jobs.is_empty()
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
        id
    }

    /// 処理が終わったとき。
    pub(crate) fn end_job(&mut self, id: u64) {
        self.jobs.retain(|j| j.id != id);
    }

    /// 実行中の処理の数。
    pub(crate) fn job_count(&self) -> usize {
        self.jobs.len()
    }

    /// 実行中の処理を止める（作りかけと、その処理で作った物は消して元に戻す）。
    /// 最後に始めた処理を止める（Esc・⌘.）。
    pub(crate) fn cancel_job(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.last() {
            job.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn cancel_job_id(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.iter().find(|j| j.id == id) {
            job.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// 処理の進み具合の棒とキャンセル。`compact` なら（複数の処理が動いているとき）短い棒と × にし、
    /// マウスを載せると処理の名前を出す（R-132）。
    fn render_job_controls(
        &self,
        job: &Job,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = *theme;
        let id = job.id;
        div()
            .id(("job", id as usize))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .when(compact, |d| {
                d.tooltip(crate::chrome::Tooltip::text(job.status(), None))
            })
            .child(
                div()
                    .w(px(if compact { 60.0 } else { 140.0 }))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(theme.border)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(theme.selection)
                            .w(gpui::relative(job.fraction())),
                    ),
            )
            .child(
                div()
                    .id(("cancel-job", id as usize))
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.button_bg)
                    .text_color(theme.fg)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(if compact { "×" } else { "キャンセル" })
                    .tooltip(crate::chrome::Tooltip::text(
                        format!(
                            "{}を止める（圧縮・解凍などは元に戻す。名前の変更・移動は実行済みの分を ⌘Z で戻せる）",
                            job.label
                        ),
                        Some("Esc・⌘.（最後に始めた処理）"),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_job_id(id, cx))),
            )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn map_paths() {
        let renames = vec![(PathBuf::from("/a/b"), PathBuf::from("/a/b{x}"))];
        assert_eq!(
            map_path(Path::new("/a/b"), &renames),
            PathBuf::from("/a/b{x}")
        );
        assert_eq!(
            map_path(Path::new("/a/b/c"), &renames),
            PathBuf::from("/a/b{x}/c")
        );
        assert_eq!(
            map_path(Path::new("/a/bc"), &renames),
            PathBuf::from("/a/bc")
        );
        // 中の項目、フォルダの順に変えたとき
        let renames = vec![
            (PathBuf::from("/a/b/c"), PathBuf::from("/a/b/c{x}")),
            (PathBuf::from("/a/b"), PathBuf::from("/a/b{x}")),
        ];
        assert_eq!(
            map_path(Path::new("/a/b/c/d"), &renames),
            PathBuf::from("/a/b{x}/c{x}/d")
        );
    }

    #[test]
    fn shortcuts() {
        let ks = |s| Keystroke::parse(s).unwrap();
        assert!(shortcut_matches("i", &ks("i")));
        assert!(shortcut_matches("shift-i", &ks("shift-i")));
        assert!(!shortcut_matches("i", &ks("shift-i")));
        assert!(!shortcut_matches("bad--", &ks("i")));
        assert_eq!(shortcut_label("shift-i"), "⇧I");
        assert_eq!(shortcut_label("cmd-1"), "⌘1");
        assert!(shortcut_eq("Shift-A", "shift-a"));
        assert!(!shortcut_eq("a", "shift-a"));
        // 組み込みのキーはすべて解釈できる
        for k in BUILTIN_KEYS {
            assert!(Keystroke::parse(k).is_ok(), "{k}");
        }
    }
}
