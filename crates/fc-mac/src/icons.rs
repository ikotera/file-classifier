//! Finder と同じアイコンを PNG にする（R-036）。
//!
//! - ファイル・フォルダのアイコンは NSWorkspace の `iconForFile`（Finder と同じ。既定で開くアプリの
//!   書類アイコンが反映される）。
//! - アプリが専用の書類アイコンを持たず汎用の書類アイコンになる種類は、既定で開くアプリのアイコンを使う
//!   （ご要望「既定で開くアプリのアイコンを優先」）。
//! - タグの仮想フォルダには、Finder のスマートフォルダのアイコンを使う（R-039）。
//!
//! AppKit の描画を使うため、メインスレッドから呼ぶこと。

use std::path::Path;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSGraphicsContext, NSImage, NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

/// 存在しない、どのアプリにも結び付かない拡張子のパス。汎用の書類アイコンを得るために使う。
const GENERIC_FILE: &str = "/nonexistent/file-classifier.fc-generic-document";

/// `path` のアイコンを、一辺 `px` ピクセルの PNG にする。
/// ファイルのアイコンが汎用の書類アイコンなら、既定で開くアプリのアイコンにする。
pub fn icon_png(path: &Path, px: u32) -> Option<Vec<u8>> {
    let workspace = NSWorkspace::sharedWorkspace();
    let path_str = NSString::from_str(&path.to_string_lossy());
    let png = render_png(&workspace.iconForFile(&path_str), px)?;
    if !path.is_dir() {
        let generic = render_png(
            &workspace.iconForFile(&NSString::from_str(GENERIC_FILE)),
            px,
        );
        if generic.as_ref() == Some(&png)
            && let Some(app) = default_app(path)
        {
            return render_png(&workspace.iconForFile(&NSString::from_str(&app)), px).or(Some(png));
        }
    }
    Some(png)
}

/// タグの仮想フォルダのアイコン（Finder のスマートフォルダ）。
/// 存在しないパスでは汎用アイコンになるため、`work_dir` に空の `.savedSearch` ファイルを置いて調べる。
pub fn smart_folder_png(px: u32, work_dir: &Path) -> Option<Vec<u8>> {
    std::fs::create_dir_all(work_dir).ok()?;
    let sample = work_dir.join("仮想フォルダ.savedSearch");
    if !sample.exists() {
        std::fs::write(&sample, b"").ok()?;
    }
    let workspace = NSWorkspace::sharedWorkspace();
    render_png(
        &workspace.iconForFile(&NSString::from_str(&sample.to_string_lossy())),
        px,
    )
}

fn default_app(path: &Path) -> Option<String> {
    use objc2_foundation::NSURL;
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenURL(&url)
        .and_then(|u| u.path())
        .map(|p| p.to_string())
}

/// NSImage を一辺 `px` のビットマップに描いて PNG にする。
#[allow(unsafe_code)]
fn render_png(image: &NSImage, px: u32) -> Option<Vec<u8>> {
    let side = px as isize;
    // SAFETY: planes に null を渡すと、AppKit がビットマップの領域を自分で確保する（API の仕様）。
    // 他の引数は 8 ビット × RGBA の非プレーナー形式として整合している。
    let rep: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            side,
            side,
            8,
            4,
            true,
            false,
            &NSString::from_str("NSDeviceRGBColorSpace"),
            0,
            0,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(f64::from(px), f64::from(px)),
    ));
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: 空の辞書は、プロパティの型の条件（キーと値の型）を満たす。
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(data.to_vec())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn renders_icons() {
        let dir = std::env::temp_dir().join(format!("fc-icon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let folder_png = icon_png(&dir, 64).unwrap();
        let file_png = icon_png(&file, 64).unwrap();
        assert!(folder_png.starts_with(b"\x89PNG"));
        assert_ne!(folder_png, file_png);
        let smart = smart_folder_png(64, &dir.join("work")).unwrap();
        assert!(smart.starts_with(b"\x89PNG"));
        // スマートフォルダのアイコンは、普通の書類のアイコンとは違う
        assert_ne!(smart, icon_png(Path::new(GENERIC_FILE), 64).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
