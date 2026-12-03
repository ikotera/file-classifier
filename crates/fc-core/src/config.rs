//! 設定ファイルとデータフォルダ（PLAN.md §9.1、Q4）。
//!
//! `~/.config/file-classifier/`（`XDG_CONFIG_HOME` があればその下）に次を置く。
//!
//! | ファイル | 内容 |
//! |---|---|
//! | `config.toml` | 設定（[`Config`]） |
//! | `vocabulary.toml` | 語彙（[`crate::vocab::Vocabulary`]） |
//! | `journal.jsonl` | リネーム記録（[`crate::journal::Journal`]） |
//! | `errors.jsonl` | エラーの記録（[`crate::errlog::ErrorLog`]。アプリが書き足す） |
//! | `sidebar.toml` | 左ペインの登録とショートカット（[`crate::registry::Registry`]。アプリが書き換える） |

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::vocab::Vocabulary;

/// 設定。項目が無いファイルや、ファイル自体が無い場合は既定値になる。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 走査もタグ付けもしないフォルダ（§6.1）。
    pub exclude: Vec<PathBuf>,
    /// 一括操作の前にプレビューを表示して確認するか（§6.2）。
    pub confirm: bool,
    /// 1回に実行するリネームの上限（§6.2 分割実行）。`None` なら全件。
    pub batch_size: Option<usize>,
    /// Windows から使う SMB 上のルート。パス全体の長さの警告に使う（§4.4）。
    pub windows_roots: Vec<WindowsRoot>,
    /// 右ペインにフォルダの合計サイズを表示するか（R-018）。中を全て数えるため、
    /// ネットワーク越しの共有では重くなりうる。
    pub folder_sizes: bool,
    /// ゴミ箱を持たない場所（ネットワークドライブなど）で、ゴミ箱の代わりに使うフォルダの名前（R-076）。
    /// そのボリュームのルートに置き、無ければ作る。
    pub network_trash: String,
    /// SMB の共有のルートの、サーバー（Ubuntu など）での実パス（R-103）。NFD の名前を NFC に直す
    /// convmv のコマンドで、マウント先（ボリュームのルート）をこのパスに置き換える。
    pub server_root: String,
    /// Git 管理のフォルダ（`.git` を含むフォルダの中）も操作するか（R-136・Q14）。オフなら §6.1 の従来どおり除外する。
    pub git_folders: bool,
    /// Git 管理のフォルダで変更したら、触った項目だけを自動で commit し、上流へ push するか（R-136・Q15）。
    pub git_sync: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            exclude: Vec::new(),
            confirm: true,
            batch_size: None,
            windows_roots: Vec::new(),
            folder_sizes: true,
            network_trash: "ゴミ箱".to_owned(),
            server_root: "/srv/samba/SG16TB".to_owned(),
            git_folders: true,
            git_sync: true,
        }
    }
}

/// Mac 上のマウント先と、Windows から見たときの共有パスの対応。
#[derive(Debug, Clone, Deserialize)]
pub struct WindowsRoot {
    /// Mac 上のパス（例: `/Volumes/share`）。
    pub path: PathBuf,
    /// Windows から見たパス（例: `\\server\share`）。
    pub share_path: String,
}

/// データフォルダの場所。
#[derive(Debug, Clone)]
pub struct DataDir(PathBuf);

impl DataDir {
    /// 環境変数から場所を決める。`HOME` も無ければ `None`。
    pub fn locate() -> Option<Self> {
        let base = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
        };
        Some(Self(base.join("file-classifier")))
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn config_file(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    pub fn vocabulary_file(&self) -> PathBuf {
        self.0.join("vocabulary.toml")
    }

    /// タグの索引（R-033。アプリが書き換える）。
    pub fn index_file(&self) -> PathBuf {
        self.0.join("tag-index.json")
    }

    /// 画面の状態（列幅・開閉状態など。アプリが書き換える）。
    pub fn ui_state_file(&self) -> PathBuf {
        self.0.join("ui-state.toml")
    }

    pub fn registry_file(&self) -> PathBuf {
        self.0.join("sidebar.toml")
    }

    pub fn journal_file(&self) -> PathBuf {
        self.0.join("journal.jsonl")
    }

    /// エラーの記録（R-112。アプリが書き足す）。
    pub fn error_log_file(&self) -> PathBuf {
        self.0.join("errors.jsonl")
    }

    /// ネットワークドライブの接続先の記録（R-133）。
    pub fn mounts_file(&self) -> PathBuf {
        self.0.join("mounts.toml")
    }

    pub fn load_config(&self) -> Result<Config, LoadError> {
        Ok(read_toml(&self.config_file())?.unwrap_or_default())
    }

    pub fn load_vocabulary(&self) -> Result<Vocabulary, LoadError> {
        let path = self.vocabulary_file();
        match read_toml(&path)? {
            Some(raw) => Vocabulary::from_raw(raw).map_err(|msg| LoadError::Invalid(path, msg)),
            None => Ok(Vocabulary::default()),
        }
    }
}

/// TOML ファイルを読む。ファイルが無ければ `None`。
fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, LoadError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(LoadError::Io(path.to_owned(), e)),
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| LoadError::Toml(path.to_owned(), e))
}

#[derive(Debug)]
pub enum LoadError {
    Io(PathBuf, io::Error),
    Toml(PathBuf, toml::de::Error),
    Invalid(PathBuf, String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(p, e) => write!(f, "{} を読めません: {e}", p.display()),
            Self::Toml(p, e) => write!(f, "{} の書式が正しくありません: {e}", p.display()),
            Self::Invalid(p, msg) => write!(f, "{}: {msg}", p.display()),
        }
    }
}

impl std::error::Error for LoadError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_give_defaults() {
        let dir = crate::test_util::tempdir();
        let data = DataDir::at(dir.path());
        let config = data.load_config().unwrap();
        assert!(config.confirm);
        assert!(config.exclude.is_empty());
        assert!(data.load_vocabulary().unwrap().is_empty());
    }

    #[test]
    fn reads_config() {
        let dir = crate::test_util::tempdir();
        std::fs::write(
            dir.path().join("config.toml"),
            r#"
exclude = ["/Users/me/Private"]
confirm = false
batch_size = 200

[[windows_roots]]
path = "/Volumes/share"
share_path = '\\server\share'
"#,
        )
        .unwrap();
        let config = DataDir::at(dir.path()).load_config().unwrap();
        assert!(!config.confirm);
        assert_eq!(config.batch_size, Some(200));
        assert_eq!(config.exclude, [PathBuf::from("/Users/me/Private")]);
        assert_eq!(config.windows_roots[0].share_path, r"\\server\share");
    }

    #[test]
    fn broken_toml_is_an_error() {
        let dir = crate::test_util::tempdir();
        std::fs::write(dir.path().join("config.toml"), "confirm = ").unwrap();
        assert!(matches!(
            DataDir::at(dir.path()).load_config(),
            Err(LoadError::Toml(..))
        ));
    }
}
