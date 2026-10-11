//! file-classifier の GUI 本体。
//!
//! 起動: `file-classifier [フォルダ]`（省略時はホーム）。`FC_MEASURE=1` で初回描画までの時間を表示する。

mod dialog;
mod sidebar;
mod text_input;
mod theme;
mod tree;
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
    let started = Instant::now();
    let start_dir = std::env::args_os()
        .nth(1)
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
    Application::new().run(move |cx: &mut App| {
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
        cx.set_menus(vec![Menu {
            name: "file-classifier".into(),
            items: vec![MenuItem::action("終了", Quit)],
        }]);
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
                ..Default::default()
            },
            move |window, cx| {
                measure(started, "window created");
                let ws = cx.new(|cx| Workspace::new(start_dir, config, vocab, data, window, cx));
                measure(started, "workspace built");
                ws
            },
        );
        if let Err(err) = opened {
            eprintln!("ウィンドウを開けませんでした: {err}");
            cx.quit();
        }
        cx.activate(true);
        measure(started, "window opened");
    });
}

/// `FC_MEASURE=1` のとき、起動からの経過時間を表示する（PLAN.md §11 の計測用）。
fn measure(started: Instant, label: &str) {
    if std::env::var_os("FC_MEASURE").is_some() {
        eprintln!("{label}: {:?}", started.elapsed());
    }
}

fn bind_keys(cx: &mut App) {
    use workspace::*;
    text_input::bind_keys(cx);
    let dialog = Some(DIALOG_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, dialog),
        KeyBinding::new("escape", Dismiss, dialog),
    ]);
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("up", MoveUp, ctx),
        KeyBinding::new("down", MoveDown, ctx),
        KeyBinding::new("shift-up", ExtendUp, ctx),
        KeyBinding::new("shift-down", ExtendDown, ctx),
        KeyBinding::new("right", Expand, ctx),
        KeyBinding::new("left", Collapse, ctx),
        KeyBinding::new("cmd-down", OpenSelected, ctx),
        KeyBinding::new("cmd-o", OpenSelected, ctx),
        KeyBinding::new("cmd-[", GoBack, ctx),
        KeyBinding::new("cmd-]", GoForward, ctx),
        KeyBinding::new("cmd-up", GoParent, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("cmd-r", Refresh, ctx),
        KeyBinding::new("cmd-z", Undo, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("escape", Dismiss, ctx),
    ]);
}
