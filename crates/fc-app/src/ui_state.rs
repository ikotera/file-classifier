//! 画面の状態の記憶（R-029・R-030・R-032・R-040・R-047・R-050）。`~/.config/file-classifier/ui-state.toml` に保存する。
//!
//! 設定（`config.toml`）と違い、アプリが操作のたびに書き換える。失われても既定の表示に戻るだけ。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 記憶しておく開閉状態の上限（増え続けないように、古い物から捨てる代わりに上限で打ち切る）。
const MAX_EXPANDED: usize = 5000;
/// 選択を記憶しておくフォルダ数の上限。
const MAX_SELECTIONS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub columns: Columns,
    /// 一覧表示の列の並び（R-050。列名のドラッグで入れ替える）。
    pub column_order: Vec<Col>,
    /// 一覧の並び順（R-040。列名のクリックで変える）。
    pub sort: Sort,
    /// 左ペインとプレビューペインの幅（ピクセル。R-047）。
    pub sidebar_width: f32,
    pub preview_width: f32,
    /// アイコン表示のアイコンの大きさ（rem。R-058）。
    pub icon_size: f32,
    /// 開いているフォルダ（右ペインのツリー）。
    pub expanded: HashSet<PathBuf>,
    /// 隠し項目を表示するか。
    pub show_hidden: bool,
    /// フォルダごとに最後に選んでいた項目（R-032。戻ってきたときに選択を戻す）。
    pub selections: HashMap<PathBuf, Vec<PathBuf>>,
    /// 外観の設定（R-026）。
    pub appearance: Appearance,
    /// 名前で検索するときの検索エンジン（R-069）。
    pub search: SearchEngines,
    /// 移動・タグの編集などの前に確認画面を出すか（R-094。設定画面で変える）。`None` なら `config.toml` の
    /// `confirm` に従う。
    pub confirm: Option<bool>,
    /// Git 管理のフォルダも操作するか（R-136）。`None` なら `config.toml` の `git_folders` に従う。
    pub git_folders: Option<bool>,
    /// Git 管理のフォルダで変更したら自動で commit・push するか（R-136）。`None` なら `config.toml` の `git_sync`。
    pub git_sync: Option<bool>,
    /// 左ペインの Targets のツリーで開いているフォルダ（R-091）。
    pub targets_expanded: HashSet<PathBuf>,
    /// バックアップの設定（R-114。設定画面の「バックアップ」で変える）。
    pub backups: Vec<BackupJob>,
}

/// 1つのバックアップの設定（R-114）。元のフォルダを、名前に bu タグの付いた先のフォルダへ一方向に写す。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupJob {
    pub source: PathBuf,
    pub dest: PathBuf,
    /// 何時間ごとに行うか。
    pub interval_hours: u32,
    /// 定期的に行うか（オフでも「今すぐ」はできる）。
    pub enabled: bool,
    /// 最後に行った時刻（UNIX 時刻の秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<u64>,
    /// 最後の結果の説明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_result: Option<String>,
}

/// 選べるバックアップの間隔（時間）と表示名。
pub const BACKUP_INTERVALS: &[(u32, &str)] = &[
    (1, "1時間ごと"),
    (6, "6時間ごと"),
    (12, "12時間ごと"),
    (24, "毎日"),
    (168, "毎週"),
];

impl BackupJob {
    /// `now`（UNIX 時刻の秒）の時点で行う時期か。
    pub fn is_due(&self, now: u64) -> bool {
        self.enabled
            && self
                .last_run
                .is_none_or(|t| now >= t + u64::from(self.interval_hours) * 3600)
    }
}

/// 登録した検索エンジンと、そのうち既定のもの（R-069。設定画面で変える）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchEngines {
    pub engines: Vec<SearchEngine>,
    /// 既定の検索エンジンの名前。
    pub default: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchEngine {
    pub name: String,
    /// URL の型。`%s` に検索語が入る。
    pub url: String,
}

impl Default for SearchEngines {
    fn default() -> Self {
        let engine = |name: &str, url: &str| SearchEngine {
            name: name.to_owned(),
            url: url.to_owned(),
        };
        Self {
            engines: vec![
                engine("Google", fc_mac::finder_ext::GOOGLE_TEMPLATE),
                engine("Bing", "https://www.bing.com/search?q=%s"),
                engine("DuckDuckGo", "https://duckduckgo.com/?q=%s"),
            ],
            default: "Google".to_owned(),
        }
    }
}

impl SearchEngines {
    /// 既定の検索エンジン。名前が見つからなければ最初のもの、1つも無ければ Google。
    pub fn current(&self) -> SearchEngine {
        self.engines
            .iter()
            .find(|e| e.name == self.default)
            .or(self.engines.first())
            .cloned()
            .unwrap_or_else(|| SearchEngine {
                name: "Google".to_owned(),
                url: fc_mac::finder_ext::GOOGLE_TEMPLATE.to_owned(),
            })
    }

    /// 登録する。同じ名前があれば URL を置き換える。
    pub fn upsert(&mut self, name: &str, url: &str) {
        match self.engines.iter_mut().find(|e| e.name == name) {
            Some(e) => e.url = url.to_owned(),
            None => self.engines.push(SearchEngine {
                name: name.to_owned(),
                url: url.to_owned(),
            }),
        }
    }

    /// 消す。最後の1つは消さない。既定のものを消したら、最初のものを既定にする。
    pub fn remove(&mut self, name: &str) {
        if self.engines.len() <= 1 {
            return;
        }
        self.engines.retain(|e| e.name != name);
        if !self.engines.iter().any(|e| e.name == self.default) {
            self.default = self.engines[0].name.clone();
        }
    }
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
    /// フォルダをファイルより上に並べるか（R-041）。
    pub folders_first: bool,
}

/// 一覧表示の列（R-050）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Col {
    Tags,
    Name,
    Size,
    Date,
}

impl Col {
    pub const ALL: [Col; 4] = [Col::Tags, Col::Name, Col::Size, Col::Date];

    pub fn label(self) -> &'static str {
        match self {
            Col::Tags => "タグ",
            Col::Name => "名前",
            Col::Size => "サイズ",
            Col::Date => "変更日",
        }
    }
}

/// 並び順（R-040）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sort {
    pub col: Col,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            col: Col::Name,
            descending: false,
        }
    }
}

/// 左ペインとプレビューペインの幅の範囲（ピクセル）。
pub const SIDEBAR_WIDTH_RANGE: (f32, f32) = (150.0, 500.0);
pub const PREVIEW_WIDTH_RANGE: (f32, f32) = (200.0, 900.0);

impl Default for UiState {
    fn default() -> Self {
        Self {
            columns: Columns::default(),
            column_order: Col::ALL.to_vec(),
            sort: Sort::default(),
            sidebar_width: 230.0,
            preview_width: 320.0,
            icon_size: crate::icon_view::ICON_SIZE_DEFAULT,
            expanded: HashSet::new(),
            show_hidden: false,
            selections: HashMap::new(),
            appearance: Appearance::default(),
            search: SearchEngines::default(),
            confirm: None,
            git_folders: None,
            git_sync: None,
            targets_expanded: HashSet::new(),
            backups: Vec::new(),
        }
    }
}

/// 文字の大きさの範囲（ピクセル）。
pub const FONT_SIZE_RANGE: (f32, f32) = (11.0, 24.0);

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: None,
            font_size: 16.0,
            bold_folders: true,
            folders_first: true,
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
        let mut state: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        // 列の並びは、全ての列がちょうど1回ずつ現れるときだけ使う
        let mut order = state.column_order.clone();
        order.sort_by_key(|c| Col::ALL.iter().position(|a| a == c));
        if order != Col::ALL {
            state.column_order = Col::ALL.to_vec();
        }
        state
    }

    /// 列 `col` を、列 `target` の位置へ動かす（R-050）。
    pub fn move_column(&mut self, col: Col, target: Col) {
        let Some(to) = self.column_order.iter().position(|c| *c == target) else {
            return;
        };
        self.column_order.retain(|c| *c != col);
        self.column_order
            .insert(to.min(self.column_order.len()), col);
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
    fn move_columns() {
        let mut s = UiState::default();
        // 右へ動かすと対象の後ろ、左へ動かすと対象の前に入る
        s.move_column(Col::Tags, Col::Size);
        assert_eq!(s.column_order, [Col::Name, Col::Size, Col::Tags, Col::Date]);
        s.move_column(Col::Date, Col::Name);
        assert_eq!(s.column_order, [Col::Date, Col::Name, Col::Size, Col::Tags]);
    }

    #[test]
    fn search_engines() {
        let mut s = SearchEngines::default();
        assert_eq!(s.current().name, "Google");
        s.upsert("Bing", "https://www.bing.com/search?form=x&q=%s");
        s.upsert("Kagi", "https://kagi.com/search?q=%s");
        s.default = "Kagi".to_owned();
        assert_eq!(s.engines.len(), 4);
        assert_eq!(s.engines[1].url, "https://www.bing.com/search?form=x&q=%s");
        assert_eq!(s.current().url, "https://kagi.com/search?q=%s");
        // 既定のものを消すと最初のものが既定になる。最後の1つは消えない
        s.remove("Kagi");
        assert_eq!(s.default, "Google");
        for n in ["Google", "Bing", "DuckDuckGo"] {
            s.remove(n);
        }
        assert_eq!(s.engines.len(), 1);
        assert_eq!(s.current().name, "DuckDuckGo");
        // 保存と読み込み
        let text = toml::to_string(&UiState {
            search: s.clone(),
            ..UiState::default()
        })
        .unwrap();
        assert_eq!(toml::from_str::<UiState>(&text).unwrap().search, s);
    }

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
        assert_eq!(back.column_order, Col::ALL);
        // 列の並びが壊れていたら既定に戻す
        std::fs::write(&path, "column_order = [\"name\", \"name\"]").unwrap();
        assert_eq!(UiState::load(&path).column_order, Col::ALL);
        // 壊れたファイルは既定値
        std::fs::write(&path, "columns = ").unwrap();
        assert!(!UiState::load(&path).show_hidden);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
