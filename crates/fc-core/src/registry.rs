//! 左ペインに登録する移動先フォルダとタグ、そのショートカット（R-002〜R-004）。
//!
//! アプリが書き換えるため、手で編集する `config.toml` とは別の `sidebar.toml` に保存する。
//! ショートカットは GPUI の書式（`1`、`shift-i`、`cmd-1` 等）の文字列で持ち、解釈は GUI 側で行う。

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::LoadError;
use crate::tag::TagName;

/// 移動先フォルダのショートカットの既定の割り当て順。
const FOLDER_KEYS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
/// タグのショートカットの既定の割り当て順。削除は `shift-` を付ける（Q7: 付与と削除は別のキー）。
const TAG_KEYS: &str = "asdfghjklqwertyuiopzxcvbnm";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    /// Targets（移動先フォルダ。R-032）。
    #[serde(default)]
    pub folders: Vec<FolderEntry>,
    #[serde(default)]
    pub tags: Vec<TagEntry>,
    /// Locations に追加した場所（既定のホーム・iCloud Drive・Macintosh HD 以外。R-031）。
    /// タグの索引の走査対象にもなる。
    #[serde(default)]
    pub locations: Vec<PathBuf>,
    /// Locations の並び（既定の場所も含む。ドラッグで並べ替えたとき。R-080）。無い場所は後ろに元の順で並ぶ。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub location_order: Vec<PathBuf>,
    /// 左ペインの Locations（R-123。Targets と Locations を1つにした並び）。空なら、従来の Locations
    /// （既定の場所＋追加した場所、並べ替えた順）と Targets から作る（[`Registry::migrate_places`]）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderEntry {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagEntry {
    pub name: TagName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_key: Option<String>,
    /// エイリアス（タグの表示名。入力にも使える。R-089・R-090）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| LoadError::Toml(path.to_owned(), e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(LoadError::Io(path.to_owned(), e)),
        }
    }

    /// 一時ファイルに書いてから置き換える（書き込み途中で壊れないように）。
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    /// フォルダを登録する。登録済みなら何もしない。空いているキーを割り当てる。
    pub fn add_folder(&mut self, path: PathBuf) -> bool {
        if self.folders.iter().any(|f| f.path == path) {
            return false;
        }
        let key = FOLDER_KEYS
            .iter()
            .find(|k| !self.key_in_use(k))
            .map(|k| (*k).to_owned());
        self.folders.push(FolderEntry { path, key });
        true
    }

    /// タグを登録する。登録済みなら何もしない。空いている英字を付与、`shift-` 付きを削除に割り当てる。
    pub fn add_tag(&mut self, name: TagName) -> bool {
        if self.tags.iter().any(|t| t.name == name) {
            return false;
        }
        let free = TAG_KEYS
            .chars()
            .map(String::from)
            .find(|k| !self.key_in_use(k) && !self.key_in_use(&format!("shift-{k}")));
        let (add_key, remove_key) = match free {
            Some(k) => (Some(k.clone()), Some(format!("shift-{k}"))),
            None => (None, None),
        };
        self.tags.push(TagEntry {
            name,
            add_key,
            remove_key,
            alias: None,
        });
        true
    }

    /// 登録済みのタグのエイリアス（空なら外す）。登録されていなければ何もしない。
    pub fn set_alias(&mut self, tag: &TagName, alias: Option<&str>) -> bool {
        let Some(entry) = self.tags.iter_mut().find(|t| t.name == *tag) else {
            return false;
        };
        entry.alias = alias
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_owned);
        true
    }

    /// 登録済みのタグのエイリアス。
    pub fn alias_of(&self, tag: &TagName) -> Option<&str> {
        self.tags
            .iter()
            .find(|t| t.name == *tag)
            .and_then(|t| t.alias.as_deref())
    }

    /// エイリアスからタグを引く（入力の解決用）。
    pub fn tag_for_alias(&self, alias: &str) -> Option<TagName> {
        let alias = alias.trim();
        self.tags
            .iter()
            .find(|t| t.alias.as_deref() == Some(alias))
            .map(|t| t.name.clone())
    }

    /// タグの一覧をまとめて差し替える（タグの管理の画面の保存。R-089）。
    /// `rows` は（変更前のタグ名（新しく足した行なら `None`）、タグ名、エイリアス）。ショートカットは
    /// 変更前のタグ名の物を引き継ぎ、新しいタグには空いているキーを割り当てる。
    /// タグ名の重なり・エイリアスの重なりはエラー（何も変えない）。
    pub fn replace_tags(
        &mut self,
        rows: &[(Option<TagName>, TagName, Option<String>)],
    ) -> Result<(), String> {
        let mut names = std::collections::HashSet::new();
        let mut aliases = std::collections::HashSet::new();
        for (_, name, alias) in rows {
            if !names.insert(name.clone()) {
                return Err(format!("タグ {name} が重なっています"));
            }
            if let Some(a) = alias.as_deref().map(str::trim).filter(|a| !a.is_empty())
                && !aliases.insert(a.to_owned())
            {
                return Err(format!("エイリアス「{a}」が重なっています"));
            }
        }
        let old = std::mem::take(&mut self.tags);
        // 先に引き継ぐ行を入れてから新しい行を足す（新しいタグに、引き継ぐタグのキーを割り当てないため）
        for (before, name, _) in rows {
            if let Some(prev) = before
                .as_ref()
                .and_then(|b| old.iter().find(|t| t.name == *b))
            {
                self.tags.push(TagEntry {
                    name: name.clone(),
                    ..prev.clone()
                });
            }
        }
        for (_, name, _) in rows {
            self.add_tag(name.clone());
        }
        // 画面の並びに揃える
        self.tags
            .sort_by_key(|t| rows.iter().position(|(_, n, _)| *n == t.name));
        for (_, name, alias) in rows {
            self.set_alias(name, alias.as_deref());
        }
        Ok(())
    }

    /// Locations に場所を追加する。登録済みなら何もしない。
    pub fn add_location(&mut self, path: PathBuf) -> bool {
        if self.locations.contains(&path) {
            return false;
        }
        self.locations.push(path);
        true
    }

    /// Locations を表示する並びにする（`all` は既定の場所＋追加した場所の元の並び。R-080）。
    pub fn ordered_locations<T>(&self, mut all: Vec<(T, PathBuf)>) -> Vec<(T, PathBuf)> {
        all.sort_by_key(|(_, p)| {
            self.location_order
                .iter()
                .position(|o| o == p)
                .unwrap_or(usize::MAX)
        });
        all
    }

    /// Targets と Locations を1つの Locations にする（R-123）。`defaults` は既定の場所。作ったら `true`。
    /// 並びは従来の Locations（並べ替えた順）の後に、Locations に無い Targets を元の順で続ける。
    /// Targets のショートカット（`folders` の `key`）はそのまま残す（キーでの移動は引き続き使える）。
    pub fn migrate_places(&mut self, defaults: &[PathBuf]) -> bool {
        if !self.places.is_empty() {
            return false;
        }
        let all: Vec<((), PathBuf)> = defaults
            .iter()
            .chain(self.locations.iter())
            .map(|p| ((), p.clone()))
            .collect();
        let mut places: Vec<PathBuf> = self
            .ordered_locations(all)
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        for f in &self.folders {
            if !places.contains(&f.path) {
                places.push(f.path.clone());
            }
        }
        places.dedup();
        self.places = places;
        true
    }

    /// Locations に場所を足す（R-123）。登録済みなら何もしない。
    pub fn add_place(&mut self, path: PathBuf) -> bool {
        if self.places.contains(&path) {
            return false;
        }
        self.places.push(path);
        true
    }

    /// Locations から場所を外す（その場所のショートカットも外す。R-123）。
    pub fn remove_place(&mut self, path: &Path) {
        self.places.retain(|p| p != path);
        self.folders.retain(|f| f.path != path);
        self.locations.retain(|p| p != path);
    }

    /// `items` の `from` 番目を `to` 番目へ動かす（ドラッグでの並べ替え。R-080）。範囲外なら何もしない。
    pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
        if from == to || from >= items.len() || to >= items.len() {
            return false;
        }
        let item = items.remove(from);
        items.insert(to, item);
        true
    }

    pub fn key_in_use(&self, key: &str) -> bool {
        self.folders.iter().any(|f| f.key.as_deref() == Some(key))
            || self
                .tags
                .iter()
                .any(|t| t.add_key.as_deref() == Some(key) || t.remove_key.as_deref() == Some(key))
    }

    /// リネーム・移動の結果に合わせて登録済フォルダのパスを直す。変わったら `true`。
    /// 登録済フォルダ自身やその祖先にタグを付けるとパスが変わるため。
    pub fn apply_renames(&mut self, renames: &[(PathBuf, PathBuf)]) -> bool {
        let mut changed = false;
        for (from, to) in renames {
            for f in &mut self.folders {
                if let Ok(rest) = f.path.strip_prefix(from) {
                    f.path = if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    };
                    changed = true;
                }
            }
            for l in self
                .locations
                .iter_mut()
                .chain(self.location_order.iter_mut())
                .chain(self.places.iter_mut())
            {
                if let Ok(rest) = l.strip_prefix(from) {
                    *l = if rest.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(rest)
                    };
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;

    fn t(s: &str) -> TagName {
        TagName::new(s).unwrap()
    }

    #[test]
    fn assigns_free_keys() {
        let mut r = Registry::default();
        assert!(r.add_folder("/a".into()));
        assert!(!r.add_folder("/a".into()));
        r.add_folder("/b".into());
        assert_eq!(r.folders[1].key.as_deref(), Some("2"));
        r.add_tag(t("iv"));
        // 手で変えたキーは避ける
        r.tags[0].add_key = Some("s".into());
        r.tags[0].remove_key = Some("shift-s".into());
        r.add_tag(t("pj"));
        assert_eq!(
            (
                r.tags[1].add_key.as_deref(),
                r.tags[1].remove_key.as_deref()
            ),
            (Some("a"), Some("shift-a"))
        );
        r.add_tag(t("tx"));
        assert_eq!(r.tags[2].add_key.as_deref(), Some("d"));
    }

    #[test]
    fn save_and_load() {
        let tmp = tempdir();
        let path = tmp.path().join("sub/sidebar.toml");
        assert_eq!(Registry::load(&path).unwrap(), Registry::default());
        let mut r = Registry::default();
        r.add_folder("/x/作業".into());
        r.add_tag(t("iv"));
        r.save(&path).unwrap();
        assert_eq!(Registry::load(&path).unwrap(), r);
        std::fs::write(&path, "[[tags]]\nname = \"Bad\"\n").unwrap();
        assert!(Registry::load(&path).is_err());
    }

    #[test]
    fn follows_renames() {
        let mut r = Registry::default();
        r.add_folder("/w/wk/tx".into());
        r.add_folder("/w/other".into());
        assert!(r.apply_renames(&[("/w/wk".into(), "/w/wk{wk}".into())]));
        assert_eq!(r.folders[0].path, PathBuf::from("/w/wk{wk}/tx"));
        assert!(r.apply_renames(&[("/w/other".into(), "/w/other{x}".into())]));
        assert_eq!(r.folders[1].path, PathBuf::from("/w/other{x}"));
        assert!(!r.apply_renames(&[("/zzz".into(), "/yyy".into())]));
    }

    #[test]
    fn reorder_items_and_locations() {
        let mut v = vec!["a", "b", "c", "d"];
        assert!(Registry::move_item(&mut v, 0, 2));
        assert_eq!(v, ["b", "c", "a", "d"]);
        assert!(Registry::move_item(&mut v, 3, 0));
        assert_eq!(v, ["d", "b", "c", "a"]);
        assert!(!Registry::move_item(&mut v, 1, 9));
        let mut r = Registry::default();
        let all = |names: &[&str]| -> Vec<(String, PathBuf)> {
            names
                .iter()
                .map(|n| (n.to_string(), PathBuf::from(format!("/{n}"))))
                .collect()
        };
        // 並びが無ければ元の順。並びにある物を先に、無い物は後ろに元の順で
        assert_eq!(
            r.ordered_locations(all(&["h", "i", "m"])),
            all(&["h", "i", "m"])
        );
        r.location_order = vec![PathBuf::from("/m"), PathBuf::from("/h")];
        assert_eq!(
            r.ordered_locations(all(&["h", "i", "m", "x"])),
            all(&["m", "h", "i", "x"])
        );
    }

    #[test]
    fn aliases_and_replacing_tags() {
        let mut r = Registry::default();
        r.add_tag(t("wk"));
        r.add_tag(t("ag"));
        assert!(r.set_alias(&t("wk"), Some(" work ")));
        assert_eq!(r.alias_of(&t("wk")), Some("work"));
        assert_eq!(r.tag_for_alias("work"), Some(t("wk")));
        assert!(!r.set_alias(&t("zz"), Some("x")));
        let wk_key = r.tags[0].add_key.clone();
        // 名前を変え、エイリアスを付け替え、1つ消して1つ足す。ショートカットは引き継ぐ
        r.replace_tags(&[
            (None, t("tx"), None),
            (Some(t("wk")), t("wo"), Some("仕事".into())),
        ])
        .unwrap();
        assert_eq!(r.tags.len(), 2);
        assert_eq!(r.tags[1].name, t("wo"));
        assert_eq!(r.tags[1].add_key, wk_key);
        assert_eq!(r.alias_of(&t("wo")), Some("仕事"));
        assert_eq!(r.tags[0].name, t("tx"));
        // 新しいタグには、引き継いだタグと違うキーが付く
        assert!(r.tags[0].add_key.is_some() && r.tags[0].add_key != wk_key);
        // 重なりはエラーで、何も変えない
        assert!(
            r.replace_tags(&[
                (None, t("aa"), Some("x".into())),
                (None, t("bb"), Some("x".into()))
            ])
            .is_err()
        );
        assert!(
            r.replace_tags(&[(None, t("aa"), None), (None, t("aa"), None)])
                .is_err()
        );
        assert_eq!(r.tags.len(), 2);
    }

    #[test]
    fn migrate_places_merges_targets() {
        let mut r = Registry {
            folders: vec![
                FolderEntry {
                    path: PathBuf::from("/a"),
                    key: Some("1".into()),
                },
                FolderEntry {
                    path: PathBuf::from("/home"),
                    key: None,
                },
            ],
            locations: vec![PathBuf::from("/v")],
            location_order: vec![PathBuf::from("/v"), PathBuf::from("/home")],
            ..Registry::default()
        };
        assert!(r.migrate_places(&[PathBuf::from("/home"), PathBuf::from("/")]));
        assert_eq!(
            r.places,
            ["/v", "/home", "/", "/a"].map(PathBuf::from).to_vec()
        );
        // 2回目は何もしない
        assert!(!r.migrate_places(&[]));
        r.remove_place(Path::new("/a"));
        assert!(r.folders.iter().all(|f| f.path != Path::new("/a")));
        assert!(r.add_place(PathBuf::from("/b")));
        assert!(!r.add_place(PathBuf::from("/b")));
    }
}
