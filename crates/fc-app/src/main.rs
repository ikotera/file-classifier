//! file-classifier の GUI 本体。
//!
//! 起動: `file-classifier [フォルダ]`（省略時はホーム）。`FC_MEASURE=1` で初回描画までの時間を表示する。

mod assets;
mod backup_view;
mod chrome;
mod context_menu;
mod dialog;
mod file_icons;
mod file_ops;
mod git_view;
mod icon_view;
mod index_view;
mod mount_view;
mod preview_pane;
mod rename_editor;
mod search_engines;
mod sidebar;
mod tags_editor;
mod tags_window;
mod text_input;
mod theme;
mod tree;
mod ui_state;
mod workspace;

use std::path::PathBuf;
use std::time::Instant;

use fc_core::config::DataDir;
use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, WindowBounds, WindowOptions,
    actions, px, size,
};

use workspace::Workspace;

actions!(fc_app, [Quit]);

fn main() {
    install_panic_log();
    let started = Instant::now();
    // Finder から起動したときに付くことがある `-psn_…` は、フォルダの指定ではない
    let start_dir = std::env::args_os()
        .skip(1)
        .find(|a| !a.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from)
        .and_then(|p| std::path::absolute(p).ok())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"));
    let data = DataDir::locate().unwrap_or_else(|| DataDir::at("/tmp/file-classifier"));
    let config = data
        .load_config()
        .map_err(|e| eprintln!("{e}"))
        .unwrap_or_default();
    let vocab = data
        .load_vocabulary()
        .map_err(|e| eprintln!("{e}"))
        .unwrap_or_default();

    measure(started, "args/vocab");
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            measure(started, "app run");
            bind_keys(cx);
            if std::env::var_os("FC_DEBUG_KEYS").is_some() {
                cx.observe_keystrokes(|e, _, _| {
                    eprintln!(
                        "key: {:?} action: {:?}",
                        e.keystroke,
                        e.action.as_ref().map(|a| a.name())
                    )
                })
                .detach();
            }
            cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
            cx.set_menus(vec![
                Menu {
                    name: "file-classifier".into(),
                    items: vec![
                        MenuItem::action("file-classifier について", workspace::ShowVersion),
                        MenuItem::separator(),
                        MenuItem::action("設定…", workspace::OpenSettings),
                        MenuItem::action("タグの管理…", workspace::OpenTags),
                        MenuItem::separator(),
                        MenuItem::action("終了", Quit),
                    ],
                },
                Menu {
                    name: "表示".into(),
                    items: vec![
                        MenuItem::action("一覧", workspace::ViewList),
                        MenuItem::action("アイコン", workspace::ViewIcons),
                        MenuItem::separator(),
                        MenuItem::action("Quick Look ペイン", workspace::TogglePreview),
                        MenuItem::action("隠しファイルの表示を切り替え", workspace::ToggleHidden),
                        MenuItem::separator(),
                        MenuItem::action("タグ索引を作り直す", workspace::RebuildIndex),
                    ],
                },
            ]);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Finder と同じく、タイトルバーとツールバーを一体にする（R-048）
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("file-classifier".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(px(18.0), px(19.0))),
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    measure(started, "window created");
                    let ws =
                        cx.new(|cx| Workspace::new(start_dir, config, vocab, data, window, cx));
                    measure(started, "workspace built");
                    // 起動直後からキー操作とメニューが効くよう、最初の描画の後で一覧にフォーカスを置く
                    // （描画前に置いたフォーカスは、一覧がまだ無いので外れてしまう）
                    let focus = ws.read(cx).focus.clone();
                    window.defer(cx, move |window, _| window.focus(&focus));
                    ws
                },
            );
            // ツールバーのボタンを続けて押したときに、macOS がウィンドウを拡大しないようにする（R-048）
            fc_mac::window::disable_native_move();
            if let Err(err) = opened {
                eprintln!("ウィンドウを開けませんでした: {err}");
                cx.quit();
            }
            cx.activate(true);
            measure(started, "window opened");
        });
}

/// パニックの内容と場所を `~/Library/Logs/file-classifier/panic.log` に追記する。
/// macOS からの呼び出し（IME など）の中でのパニックは即座に強制終了になり、クラッシュレポートには
/// 理由が残らないため。
fn install_panic_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(home) = std::env::var_os("HOME") {
            let dir = PathBuf::from(home).join("Library/Logs/file-classifier");
            let _ = std::fs::create_dir_all(&dir);
            let backtrace = std::backtrace::Backtrace::force_capture();
            let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            let text = format!("[{now}] {info}\n{backtrace}\n");
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("panic.log"))
            {
                use std::io::Write;
                let _ = f.write_all(text.as_bytes());
            }
        }
        default(info);
    }));
}

/// `FC_MEASURE=1` のとき、起動からの経過時間を表示する（PLAN.md §11 の計測用）。
fn measure(started: Instant, label: &str) {
    if std::env::var_os("FC_MEASURE").is_some() {
        eprintln!("{label}: {:?}", started.elapsed());
    }
}

fn bind_keys(cx: &mut App) {
    text_input::bind_keys(cx);
    workspace::bind_keys(cx);
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
}
