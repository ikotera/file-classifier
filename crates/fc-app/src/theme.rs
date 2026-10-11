//! 配色。macOS の外観（ライト・ダーク）に合わせて切り替える。

use gpui::{Hsla, WindowAppearance, hsla, rgb};

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub sidebar_bg: Hsla,
    pub toolbar_bg: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub border: Hsla,
    pub row_alt: Hsla,
    pub hover: Hsla,
    pub selection: Hsla,
    pub selection_fg: Hsla,
    pub selection_unfocused: Hsla,
    pub chip_fg: Hsla,
}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }

    fn dark() -> Self {
        Self {
            bg: rgb(0x1e1e1e).into(),
            sidebar_bg: rgb(0x262626).into(),
            toolbar_bg: rgb(0x2b2b2b).into(),
            fg: rgb(0xe6e6e6).into(),
            fg_muted: rgb(0x9a9a9a).into(),
            border: rgb(0x3a3a3a).into(),
            row_alt: rgb(0x232323).into(),
            hover: rgb(0x2e2e2e).into(),
            selection: rgb(0x2457c5).into(),
            selection_fg: rgb(0xffffff).into(),
            selection_unfocused: rgb(0x464646).into(),
            chip_fg: rgb(0xffffff).into(),
        }
    }

    fn light() -> Self {
        Self {
            bg: rgb(0xffffff).into(),
            sidebar_bg: rgb(0xf2f2f2).into(),
            toolbar_bg: rgb(0xebebeb).into(),
            fg: rgb(0x1f1f1f).into(),
            fg_muted: rgb(0x707070).into(),
            border: rgb(0xd6d6d6).into(),
            row_alt: rgb(0xf6f6f6).into(),
            hover: rgb(0xececec).into(),
            selection: rgb(0x2f6bdb).into(),
            selection_fg: rgb(0xffffff).into(),
            selection_unfocused: rgb(0xdcdcdc).into(),
            chip_fg: rgb(0xffffff).into(),
        }
    }
}

/// 語彙ファイルの `color` からタグの背景色を決める。未指定・不明は灰色。
pub fn tag_color(name: Option<&str>) -> Hsla {
    let hue = match name {
        Some("red") => 0.0,
        Some("orange") => 28.0,
        Some("yellow") => 48.0,
        Some("green") => 135.0,
        Some("teal") => 175.0,
        Some("blue") => 215.0,
        Some("purple") => 270.0,
        Some("pink") => 330.0,
        _ => return hsla(0.0, 0.0, 0.45, 1.0),
    };
    hsla(hue / 360.0, 0.55, 0.42, 1.0)
}
