//! file-classifier の GUI 本体。S0 では空のウィンドウだけを開き、メモリ量と起動時間を計測する。

use std::sync::Once;
use std::time::Instant;

use gpui::{
    App, AppContext, Application, Bounds, Context, IntoElement, Render, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, rgb, size,
};

struct Root {
    started: Instant,
}

/// 初回描画までの時間を1回だけ表示する（S0 の起動時間計測用。PLAN.md §11）。
static FIRST_RENDER: Once = Once::new();

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        FIRST_RENDER.call_once(|| {
            if std::env::var_os("FC_MEASURE").is_some() {
                eprintln!("first render: {:?}", self.started.elapsed());
            }
        });
        div().size_full().bg(rgb(0x1e1e1e))
    }
}

fn main() {
    let started = Instant::now();
    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.0), px(700.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_window, cx| cx.new(|_cx| Root { started }),
        );
        if let Err(err) = opened {
            eprintln!("ウィンドウを開けませんでした: {err}");
            cx.quit();
        }
        cx.activate(true);
    });
}
