//! 画面の状態の記憶（R-029・R-030・R-032）。`~/.config/file-classifier/ui-state.toml` に保存する。
//!
//! 設定（`config.toml`）と違い、アプリが操作のたびに書き換える。失われても既定の表示に戻るだけ。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 記憶しておく開閉状態の上限（増え続けないように、古い物から捨てる代わりに上限で打ち切る）。
const MAX_EXPANDED: usize = 5000;
/// 選択を記憶しておくフォルダ数の上限。
const MAX_SELECTIONS: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub columns: Columns,
    /// 開いているフォルダ（右ペインのツリー）。
    pub expanded: HashSet<PathBuf>,
    /// 隠し項目を表示するか。
    pub show_hidden: bool,
    /// フォルダごとに最後に選んでいた項目（R-032。戻ってきたときに選択を戻す）。
    pub selections: HashMap<PathBuf, Vec<PathBuf>>,
    /// 外観の設定（R-026）。
    pub appearance: Appearance,
}

/// 外観の設定（R-026。設定画面で変える）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// フォントのファミリー。`None` ならシステム標準。
    pub font_family: Option<String>,
    /// 文字の基準の大きさ（ピクセル）。行の高さなども、これに比例して変わる。
    pub font_size: f32,
    /// フォルダ名を太字にするか（R-025・R-035）。
    pub bold_folders: bool,
}

/// 文字の大きさの範囲（ピクセル）。
pub const FONT_SIZE_RANGE: (f32, f32) = (11.0, 24.0);

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size: 16.0,
            bold_folders: true,
        }
    }
}

/// 一覧表示の列の幅（ピクセル）。名前の列は残りの幅を使う（R-022）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Columns {
    pub tags: f32,
    pub size: f32,
    pub date: f32,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            tags: 220.0,
            size: 90.0,
            date: 130.0,
        }
    }
}

impl UiState {
    /// 読み込む。無い・壊れている場合は既定値（壊れていても起動は止めない）。
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// 保存する。一時ファイルに書いてから置き換える。失敗しても表示には影響しないので無視する。
    pub fn save(&self, path: &Path) {
        let Ok(text) = toml::to_string(self) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("toml.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }

    pub fn set_expanded(&mut self, dir: &Path, expanded: bool) {
        if expanded {
            if self.expanded.len() < MAX_EXPANDED {
                self.expanded.insert(dir.to_owned());
            }
        } else {
            self.expanded.remove(dir);
        }
    }

    pub fn remember_selection(&mut self, dir: &Path, selected: Vec<PathBuf>) {
        if selected.is_empty() {
            self.selections.remove(dir);
        } else if self.selections.len() < MAX_SELECTIONS || self.selections.contains_key(dir) {
            self.selections.insert(dir.to_owned(), selected);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("fc-ui-state-{}", std::process::id()));
        let path = dir.join("ui-state.toml");
        let mut s = UiState::default();
        s.columns.tags = 150.0;
        s.set_expanded(Path::new("/a/b"), true);
        s.show_hidden = true;
        s.remember_selection(Path::new("/a"), vec![PathBuf::from("/a/x")]);
        s.save(&path);
        let back = UiState::load(&path);
        assert_eq!(back.columns.tags, 150.0);
        assert!(back.expanded.contains(Path::new("/a/b")));
        assert!(back.show_hidden);
        assert_eq!(back.selections[Path::new("/a")], [PathBuf::from("/a/x")]);
        // 壊れたファイルは既定値
        std::fs::write(&path, "columns = ").unwrap();
        assert!(!UiState::load(&path).show_hidden);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
