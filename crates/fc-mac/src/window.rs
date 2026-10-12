//! ウィンドウの移動とタイトルバーのダブルクリック（R-048）。
//!
//! ツールバーをタイトルバーと一体にすると（透明なタイトルバー）、macOS はウィンドウ上端の帯を
//! ボタンの上でもタイトルバーとして扱う。続けて押したボタンのクリックをダブルクリックとみなして
//! ウィンドウを拡大し、ボタンの上からのドラッグでウィンドウを動かしてしまう（この判定はアプリに
//! イベントが届く前に行われ、届くクリックは1回目のままなので、アプリ側では止められない）。
//!
//! そこでウィンドウを macOS には動かさせず（[`disable_native_move`]）、ツールバーの何も無い所でだけ、
//! 移動（[`drag_window`]）と拡大（GPUI の `titlebar_double_click`）をアプリから行う。

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// 開いているウィンドウを、macOS が上端の帯のドラッグやダブルクリックで動かさないようにする。
/// ウィンドウを開いた後に呼ぶ。
pub fn disable_native_move() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    for w in NSApplication::sharedApplication(mtm).windows() {
        w.setMovable(false);
    }
}

/// 今処理中のマウスを押した操作で、ウィンドウの移動を始める（マウスを離すまで続く）。
pub fn drag_window() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let (Some(event), Some(window)) = (app.currentEvent(), app.keyWindow()) else {
        return;
    };
    window.performWindowDragWithEvent(&event);
}
