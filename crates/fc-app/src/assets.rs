//! アプリに埋め込む画像（SVG）。GPUI の `svg()` から `icons/…` で参照する。

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Finder と同じ形の開閉の印（右向きの山形）。開いたときは 90 度回して下向きにする（R-024）。
const CHEVRON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

pub const CHEVRON_PATH: &str = "icons/chevron.svg";

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            CHEVRON_PATH => Some(Cow::Borrowed(CHEVRON.as_bytes())),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![CHEVRON_PATH.into()])
    }
}
