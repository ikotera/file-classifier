//! Finder・デスクトップ・他のアプリへ、ファイルをドラッグで持ち出す（R-134）。
//!
//! GPUI 0.2 には外向きのドラッグの API が無い（ウィンドウの中のドラッグと、外から落とされたファイルの
//! 受け入れ（`ExternalPaths`）だけ）。そこでアプリの中のドラッグがウィンドウの外へ出た時点で、
//! AppKit の `-[NSView beginDraggingSessionWithItems:event:source:]` で macOS の標準のドラッグを始める。
//! 運ぶ物はファイルの URL（`NSURL` は `NSPasteboardWriting` を満たし、`public.file-url` と
//! 旧来の `NSFilenamesPboardType` の両方で読める）。置き先（Finder 等）が、同じボリュームなら移動・
//! 別のボリュームならコピー・⌥ でコピーを決める（Finder どうしのドラッグと同じ）。
//!
//! ドラッグがこのアプリのウィンドウへ戻ってきたときは、GPUI が外からのドロップ（`ExternalPaths`）
//! として受けるので、アプリ側は外からのドロップと同じ処理で受ければよい。
//!
//! 注意: AppKit のドラッグが始まると、元のマウスの押下に対する mouseUp がビューに届かない。GPUI は
//! ボタンを押したままのマウス移動を 16 ms ごとに繰り返し送り続ける（スクロールしながらの範囲選択用）ので、
//! ドラッグの終わりに、ウィンドウへ mouseUp を1つ送って止める。

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSWindow, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};

/// ドラッグの状態（[`take_finished_drag`] で読む）。
const IDLE: u8 = 0;
const DRAGGING: u8 = 1;
/// 終わった（置き先が移動した、または不明）。
const ENDED_MOVED: u8 = 2;
/// 終わった（コピー・取り消しなど、元は変わっていない）。
const ENDED_KEPT: u8 = 3;

static STATE: AtomicU8 = AtomicU8::new(IDLE);

/// ドラッグ中の source とウィンドウ（終わるまで保持する）。
struct ActiveDrag {
    _source: Retained<FileDragSource>,
    window: Retained<NSWindow>,
    /// 始めたマウスのイベントの時刻（終わりに送る mouseUp に使う）。
    timestamp: f64,
}

thread_local! {
    static ACTIVE: RefCell<Option<ActiveDrag>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject には派生の条件が無く、Drop も実装しない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "FCFileDragSource"]
    struct FileDragSource;

    // SAFETY: NSObjectProtocol に条件は無い。
    unsafe impl NSObjectProtocol for FileDragSource {}

    // SAFETY: シグネチャは AppKit の定義どおり。
    unsafe impl NSDraggingSource for FileDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(
            &self,
            _session: &NSDraggingSession,
            context: NSDraggingContext,
        ) -> NSDragOperation {
            operation_mask_for(context == NSDraggingContext::OutsideApplication)
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, point: NSPoint, operation: NSDragOperation) {
            finish(point, operation);
        }
    }
);

impl FileDragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject の init を呼ぶだけ。
        unsafe { msg_send![super(this), init] }
    }
}

/// 置き先に許す操作。アプリの外へは、コピー・移動・エイリアス（⌘⌥）と、置き先任せ（Generic。
/// Finder は同じボリュームなら移動、別なら複製にする）を許す。
fn operation_mask_for(outside: bool) -> NSDragOperation {
    let base = NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic;
    if outside {
        base | NSDragOperation::Link
    } else {
        base
    }
}

fn finish(point: NSPoint, operation: NSDragOperation) {
    // Move（移動）と、ゴミ箱への Delete では元が無くなる。Generic は置き先次第なので、読み直す側に倒す
    let moved = operation
        .intersects(NSDragOperation::Move | NSDragOperation::Delete | NSDragOperation::Generic);
    STATE.store(
        if moved { ENDED_MOVED } else { ENDED_KEPT },
        Ordering::SeqCst,
    );
    let Some(ActiveDrag {
        window, timestamp, ..
    }) = ACTIVE.with(|a| a.borrow_mut().take())
    else {
        return;
    };
    // GPUI に届かなかった mouseUp を送り、押したままのマウス移動の繰り返しを止める
    let location = window.convertPointFromScreen(point);
    if let Some(up) = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp,
        location,
        NSEventModifierFlags::empty(),
        timestamp,
        window.windowNumber(),
        None,
        0,
        1,
        0.0,
    ) {
        window.postEvent_atStart(&up, false);
    }
}

/// 今処理中のマウスのドラッグ（ボタンを押したままの移動）で、`paths` を運ぶ macOS のドラッグを始める。
/// メインスレッドで、マウスのイベントの処理の中から呼ぶこと。始められたら true。
///
/// 終わったかどうかは [`take_finished_drag`] で調べる。
pub fn begin_file_drag(paths: &[PathBuf]) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    if paths.is_empty() || STATE.load(Ordering::SeqCst) == DRAGGING {
        return false;
    }
    let app = NSApplication::sharedApplication(mtm);
    let Some(event) = app.currentEvent() else {
        return false;
    };
    if !matches!(
        event.r#type(),
        NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown
    ) {
        return false;
    }
    let Some(window) = event.window(mtm) else {
        return false;
    };
    let Some(view) = window.contentView() else {
        return false;
    };
    let at = view.convertPoint_fromView(event.locationInWindow(), None);
    let workspace = NSWorkspace::sharedWorkspace();
    const ICON: f64 = 32.0;
    let items: Vec<Retained<NSDraggingItem>> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let path = NSString::from_str(&p.to_string_lossy());
            let url = NSURL::fileURLWithPath(&path);
            let item = NSDraggingItem::initWithPasteboardWriter(
                NSDraggingItem::alloc(),
                ProtocolObject::from_ref(&*url),
            );
            // Finder と同じく、アイコンを少しずつずらして重ねる（多いときは最初の数個だけずらす）
            let shift = (i.min(4) as f64) * 6.0;
            let frame = NSRect::new(
                NSPoint::new(at.x - ICON / 2.0 + shift, at.y - ICON / 2.0 + shift),
                NSSize::new(ICON, ICON),
            );
            let icon = workspace.iconForFile(&path);
            let contents: &AnyObject = icon.as_ref();
            // SAFETY: contents には NSImage を渡す（AppKit の求める型）。
            unsafe { item.setDraggingFrame_contents(frame, Some(contents)) };
            item
        })
        .collect();
    let source = FileDragSource::new(mtm);
    let session = view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(&items),
        &event,
        ProtocolObject::from_ref(&*source),
    );
    session.setAnimatesToStartingPositionsOnCancelOrFail(true);
    STATE.store(DRAGGING, Ordering::SeqCst);
    ACTIVE.with(|a| {
        *a.borrow_mut() = Some(ActiveDrag {
            _source: source,
            window,
            timestamp: event.timestamp(),
        })
    });
    true
}

/// [`begin_file_drag`] で始めたドラッグが終わっていれば、`Some(元が動いたかもしれないか)` を返して
/// 状態を戻す。まだ続いている・始めていないなら `None`。
pub fn take_finished_drag() -> Option<bool> {
    match STATE.load(Ordering::SeqCst) {
        ENDED_MOVED | ENDED_KEPT => {
            let moved = STATE.swap(IDLE, Ordering::SeqCst) == ENDED_MOVED;
            Some(moved)
        }
        _ => None,
    }
}

/// ⌥（Option）キーを今押しているか（外から落とされたときに、移動でなくコピーにするかの判定。Finder と同じ）。
pub fn option_key_down() -> bool {
    NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use objc2_app_kit::NSPasteboard;
    use unicode_normalization::UnicodeNormalization;

    #[test]
    fn operation_mask() {
        assert!(operation_mask_for(true).contains(NSDragOperation::Link));
        assert!(!operation_mask_for(false).contains(NSDragOperation::Link));
        assert!(operation_mask_for(false).contains(NSDragOperation::Move));
        assert!(!operation_mask_for(true).contains(NSDragOperation::Delete));
    }

    /// ドラッグで運ぶ NSURL は、GPUI が外からのドロップで読む旧来の `NSFilenamesPboardType` でも
    /// 読める（ドラッグがこのアプリのウィンドウへ戻ったとき、`ExternalPaths` として受けられる）。
    /// なお読めるパスはファイルシステムの表現（NFD）になる。
    #[test]
    fn file_urls_are_readable_as_filenames() {
        let dir = std::env::temp_dir().join(format!("fc-drag-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("ドラッグ a.txt");
        let b = dir.join("b \"q\".txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let urls: Vec<_> = [&a, &b]
            .iter()
            .map(|p| {
                ProtocolObject::from_retained(NSURL::fileURLWithPath(&NSString::from_str(
                    &p.to_string_lossy(),
                )))
            })
            .collect();
        assert!(board.writeObjects(&NSArray::from_retained_slice(&urls)));
        let list = board
            .propertyListForType(&NSString::from_str("NSFilenamesPboardType"))
            .unwrap();
        let list = list.downcast::<NSArray>().unwrap();
        let got: Vec<String> = list
            .iter()
            .map(|s| {
                s.downcast::<NSString>()
                    .unwrap()
                    .to_string()
                    .nfc()
                    .collect()
            })
            .collect();
        assert_eq!(
            got,
            vec![
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_drag_without_event() {
        // テストのスレッドはメインスレッドでないか、マウスのイベントが無いので始めない
        assert!(!begin_file_drag(&[PathBuf::from("/tmp")]));
        assert_eq!(take_finished_drag(), None);
    }
}
