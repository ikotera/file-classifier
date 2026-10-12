//! 配色。macOS の外観（ライト・ダーク）に合わせて切り替える。色は Finder に合わせる（R-048）。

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
    /// バルーンやメニューの背景。
    pub popover_bg: Hsla,
    /// ツールバーの押されている（選ばれている）ボタンの背景。
    pub button_active: Hsla,
    /// ツールバーのボタンと検索欄の背景。
    pub button_bg: Hsla,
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
            sidebar_bg: rgb(0x2a2a2c).into(),
            toolbar_bg: rgb(0x262628).into(),
            fg: rgb(0xe8e8e8).into(),
            fg_muted: rgb(0x9a9a9e).into(),
            border: rgb(0x3a3a3c).into(),
            row_alt: rgb(0x252527).into(),
            hover: rgb(0x38383a).into(),
            selection: rgb(0x0a5bd8).into(),
            selection_fg: rgb(0xffffff).into(),
            selection_unfocused: rgb(0x48484a).into(),
            popover_bg: rgb(0x323234).into(),
            button_active: rgb(0x48484a).into(),
            button_bg: rgb(0x2f2f31).into(),
        }
    }

    fn light() -> Self {
        Self {
            bg: rgb(0xffffff).into(),
            sidebar_bg: rgb(0xededef).into(),
            toolbar_bg: rgb(0xfbfbfb).into(),
            fg: rgb(0x1d1d1f).into(),
            fg_muted: rgb(0x86868b).into(),
            border: rgb(0xdcdcde).into(),
            row_alt: rgb(0xf4f5f5).into(),
            hover: rgb(0xe3e3e5).into(),
            selection: rgb(0x0064e1).into(),
            selection_fg: rgb(0xffffff).into(),
            selection_unfocused: rgb(0xdcdcde).into(),
            popover_bg: rgb(0xffffff).into(),
            button_active: rgb(0xe3e3e6).into(),
            button_bg: rgb(0xffffff).into(),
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
