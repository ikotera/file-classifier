//! アプリに埋め込む画像（SVG）。GPUI の `svg()` から `icons/…` で参照する。
//!
//! ツールバーのアイコンは、Finder（SF Symbols）と同じ形を線で描いたもの（R-048）。
//! 色は `svg()` の `text_color` で付けるので、ここでは黒で描く。

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Finder と同じ形の開閉の印（右向きの山形）。開いたときは 90 度回して下向きにする（R-024）。
pub const CHEVRON_PATH: &str = "icons/chevron.svg";

/// 線で描くアイコンの共通部分。
macro_rules! stroke_svg {
    ($body:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
    };
}

/// パスと SVG の対応。
const ICONS: &[(&str, &str)] = &[
    (
        CHEVRON_PATH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    // 左ペインの下の設定・タグの管理のボタン（R-117。SF Symbols の gearshape・tag と同じ形）
    (
        "icons/gear.svg",
        stroke_svg!(
            r#"<circle cx="8" cy="8" r="2.2"/><path d="M8 1.6v1.7M8 12.7v1.7M1.6 8h1.7M12.7 8h1.7M3.5 3.5l1.2 1.2M11.3 11.3l1.2 1.2M3.5 12.5l1.2-1.2M11.3 4.7l1.2-1.2"/><circle cx="8" cy="8" r="4.6"/>"#
        ),
    ),
    (
        "icons/tag.svg",
        stroke_svg!(
            r#"<path d="M2.5 2.5h5.2l5.8 5.8-5.2 5.2-5.8-5.8z"/><circle cx="5.3" cy="5.3" r="1"/>"#
        ),
    ),
    (
        "icons/back.svg",
        stroke_svg!(r#"<path d="M10.5 2.5 5 8l5.5 5.5" stroke-width="1.8"/>"#),
    ),
    (
        "icons/forward.svg",
        stroke_svg!(r#"<path d="M5.5 2.5 11 8l-5.5 5.5" stroke-width="1.8"/>"#),
    ),
    (
        "icons/parent.svg",
        stroke_svg!(r#"<path d="M8 13.5V3M3.5 7.5 8 3l4.5 4.5"/>"#),
    ),
    (
        "icons/refresh.svg",
        stroke_svg!(r#"<path d="M13 8.5A5 5 0 1 1 11.3 4.4"/><path d="M11.8 1.6v3.2H8.6"/>"#),
    ),
    (
        "icons/undo.svg",
        stroke_svg!(
            r#"<path d="M5.5 2.8 2.5 5.8l3 3"/><path d="M2.8 5.8h7a3.6 3.6 0 0 1 0 7.2H7"/>"#
        ),
    ),
    (
        "icons/rename.svg",
        stroke_svg!(
            r#"<path d="M2.8 13.2l.6-2.7 7.4-7.4a1.4 1.4 0 0 1 2 2l-7.4 7.4z"/><path d="M9.6 4.3l2 2"/>"#
        ),
    ),
    (
        "icons/list.svg",
        stroke_svg!(
            r#"<path d="M6 4h7.5M6 8h7.5M6 12h7.5"/><path d="M2.6 4h.01M2.6 8h.01M2.6 12h.01" stroke-width="2.2"/>"#
        ),
    ),
    (
        "icons/grid.svg",
        stroke_svg!(
            r#"<rect x="2.2" y="2.2" width="4.8" height="4.8" rx="1.1"/><rect x="9" y="2.2" width="4.8" height="4.8" rx="1.1"/><rect x="2.2" y="9" width="4.8" height="4.8" rx="1.1"/><rect x="9" y="9" width="4.8" height="4.8" rx="1.1"/>"#
        ),
    ),
    (
        "icons/preview.svg",
        stroke_svg!(
            r#"<rect x="1.6" y="2.6" width="12.8" height="10.8" rx="2"/><path d="M10 2.6v10.8"/>"#
        ),
    ),
    (
        // 隠しファイルの表示（目。R-093）
        "icons/eye.svg",
        stroke_svg!(
            r#"<path d="M1.5 8s2.4-4.6 6.5-4.6S14.5 8 14.5 8 12.1 12.6 8 12.6 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/>"#
        ),
    ),
    (
        "icons/trash.svg",
        stroke_svg!(
            r#"<path d="M2.5 4.3h11M6 4.3V2.8h4v1.5"/><path d="M3.9 4.3l.7 8.6a1 1 0 0 0 1 .9h4.8a1 1 0 0 0 1-.9l.7-8.6"/><path d="M6.7 6.8v4.6M9.3 6.8v4.6"/>"#
        ),
    ),
    (
        "icons/search.svg",
        stroke_svg!(r#"<circle cx="7" cy="7" r="4.6"/><path d="M10.4 10.4 14 14"/>"#),
    ),
    (
        "icons/sort-up.svg",
        stroke_svg!(r#"<path d="M4 10 8 6l4 4" stroke-width="1.6"/>"#),
    ),
    (
        "icons/sort-down.svg",
        stroke_svg!(r#"<path d="M4 6l4 4 4-4" stroke-width="1.6"/>"#),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(p, _)| (*p).into()).collect())
    }
}
