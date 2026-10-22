//! タグの索引（R-033、Q11）。タグが付いた項目だけを記録し、タグから即座に一覧できるようにする。
//!
//! Spotlight の索引はネットワーク共有を対象にせず、更新も遅れることがあるため、アプリ内に持つ。
//! §1.2 の「常駐する索引を安易に持たない」の見直しにあたるため、次のように範囲を絞る。
//!
//! - 記録するのはタグの付いた項目（ファイル名にタグブロックがある物）だけ。
//! - データベースソフトは使わず、データフォルダの JSON ファイルに保存する。
//! - 最新に保つ方法は3つ: アプリ内の操作は記録から即座に反映（[`TagIndex::apply_renames`]）、
//!   表示したフォルダはその場で反映（[`TagIndex::update_dir`]）、全体は裏で定期的に走査（[`scan`]）。
//!   ファイル監視は持たない（nohrs のフィードバックループの教訓）。

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::autotag::FolderAliases;
use crate::exclude::Exclusions;
use crate::filename::TaggedName;
use crate::listing::Entry;
use crate::tag::TagName;

/// 索引の1件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub tags: Vec<TagName>,
    pub is_dir: bool,
}

/// タグの索引。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TagIndex {
    entries: BTreeMap<PathBuf, IndexEntry>,
    /// 走査の起点ごとの、最後に走査し終えた時刻（UNIX 秒）。
    scanned_at: HashMap<PathBuf, u64>,
}

impl TagIndex {
    /// 読み込む。無い・壊れている場合は空（作り直せばよいので起動は止めない）。
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// 一時ファイルに書いてから置き換える。
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 起点を最後に走査し終えた時刻。
    pub fn scanned_at(&self, root: &Path) -> Option<u64> {
        self.scanned_at.get(root).copied()
    }

    /// 走査の結果で、起点の下の記録を置き換える。
    pub fn replace_root(&mut self, root: &Path, found: Vec<(PathBuf, IndexEntry)>, now: u64) {
        self.entries.retain(|p, _| !p.starts_with(root));
        self.entries.extend(found);
        self.scanned_at.insert(root.to_owned(), now);
    }

    /// 表示したフォルダの一覧で、そのフォルダ直下の記録を置き換える（表示した物は常に最新にする）。
    pub fn update_dir(&mut self, dir: &Path, listing: &[Entry]) {
        self.entries.retain(|p, _| p.parent() != Some(dir));
        for e in listing.iter().filter(|e| !e.tags.is_empty()) {
            self.entries.insert(
                e.path.clone(),
                IndexEntry {
                    tags: e.tags.clone(),
                    is_dir: e.is_dir(),
                },
            );
        }
    }

    /// アプリ内のリネーム・移動・ゴミ箱への移動を反映する。名前が変わった項目はタグを読み直し、
    /// フォルダの中の項目はパスだけを付け替える。
    pub fn apply_renames(&mut self, renames: &[(PathBuf, PathBuf)]) {
        for (from, to) in renames {
            let moved: Vec<(PathBuf, IndexEntry)> = self
                .entries
                .range(from.clone()..)
                .take_while(|(p, _)| p.starts_with(from))
                .map(|(p, e)| (p.clone(), e.clone()))
                .collect();
            let was_dir = moved.iter().any(|(p, e)| p == from && e.is_dir) || moved.len() > 1;
            for (p, _) in &moved {
                self.entries.remove(p);
            }
            for (p, e) in moved {
                if p != *from
                    && let Ok(rest) = p.strip_prefix(from)
                {
                    self.entries.insert(to.join(rest), e);
                }
            }
            // 項目自身は新しい名前からタグを読み直す（タグの付与・削除を反映する）
            let is_dir = was_dir || to.is_dir();
            if let Some(tags) = tags_of(to, is_dir)
                && !tags.is_empty()
            {
                self.entries.insert(to.clone(), IndexEntry { tags, is_dir });
            }
        }
    }

    /// 見つからなくなった項目を索引から消す（タグで一覧したときに、消えていた物）。
    pub fn forget(&mut self, paths: &[PathBuf]) {
        for p in paths {
            self.entries.remove(p);
        }
    }

    /// タグの付いた項目を探す。日付タグは同じ年なら一致する（R-008）。`roots` の下だけを返す（空なら全て）。
    pub fn find(&self, tag: &TagName, roots: &[PathBuf]) -> Vec<(PathBuf, IndexEntry)> {
        self.entries
            .iter()
            .filter(|(p, e)| {
                e.tags.iter().any(|t| t.matches(tag))
                    && (roots.is_empty() || roots.iter().any(|r| p.starts_with(r)))
            })
            .map(|(p, e)| (p.clone(), e.clone()))
            .collect()
    }

    /// 索引の中の自動タグのフォルダ名（タグの別名。R-027・R-028）。
    pub fn aliases(&self) -> FolderAliases {
        self.aliases_except(|_| false)
    }

    /// [`Self::aliases`] と同じだが、`skip` の項目（ゴミ箱の中など。R-126）を除く。
    pub fn aliases_except(&self, skip: impl Fn(&Path) -> bool) -> FolderAliases {
        let mut a = FolderAliases::default();
        for (p, e) in &self.entries {
            if e.is_dir && e.tags.len() == 1 && !skip(p) {
                a.add_folder(p);
            }
        }
        a
    }

    /// タグが1つだけのフォルダを、タグごとに（フォルダ名をタグの別名にする候補。R-120）。
    pub fn single_tag_folders(&self) -> BTreeMap<TagName, Vec<PathBuf>> {
        let mut map: BTreeMap<TagName, Vec<PathBuf>> = BTreeMap::new();
        for (p, e) in &self.entries {
            if let (true, [tag]) = (e.is_dir, e.tags.as_slice()) {
                map.entry(tag.clone()).or_default().push(p.clone());
            }
        }
        map
    }

    /// `tag` がそのまま（日付の年の一致ではなく）付いている項目。
    pub fn exact(&self, tag: &TagName) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|(_, e)| e.tags.contains(tag))
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// 記録されているタグと、その項目数（タグ順）。
    pub fn tag_counts(&self) -> BTreeMap<TagName, usize> {
        let mut counts = BTreeMap::new();
        for e in self.entries.values() {
            for t in &e.tags {
                *counts.entry(t.clone()).or_insert(0) += 1;
            }
        }
        counts
    }
}

/// ゴミ箱の中のパスか（macOS の `.Trash`・`.Trashes`、ネットワークドライブのゴミ箱フォルダ `trash_name`）。
/// ゴミ箱に移した物はタグの矛盾の判定に入れない（R-126）。
pub fn in_trash(path: &Path, trash_name: &str) -> bool {
    path.components().any(|c| {
        let c = c.as_os_str().to_string_lossy();
        c == ".Trash" || c == ".Trashes" || (!trash_name.is_empty() && c == trash_name)
    })
}

/// 既定の走査の起点と、走査しない場所。起点はホームと iCloud Drive（あれば）に、追加の場所を加える。
/// ホームの `~/Library` は巨大で対象外の物がほとんどなので走査しない（iCloud Drive はそれ自体を起点にする）。
pub fn default_roots(extra: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut roots = Vec::new();
    let mut skip = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
        skip.push(home.join("Library"));
        roots.push(home);
        if icloud.is_dir() {
            roots.push(icloud);
        }
    }
    for p in extra {
        // 既に起点の下にある場所は重ねて走査しない（`~/Library` の下は別扱い）
        let covered = roots
            .iter()
            .any(|r| p.starts_with(r) && !skip.iter().any(|s| p.starts_with(s)));
        if !covered && p.is_dir() {
            roots.push(p.clone());
        }
    }
    (roots, skip)
}

fn tags_of(path: &Path, is_dir: bool) -> Option<Vec<TagName>> {
    let name = path.file_name()?.to_str()?;
    TaggedName::parse(name, is_dir).map(|t| t.tags)
}

/// 走査の進み具合（別のスレッドから読む）。
#[derive(Debug, Default)]
pub struct ScanProgress {
    pub dirs: AtomicUsize,
    pub found: AtomicUsize,
}

/// `root` の下を走査して、タグの付いた項目を集める。対象外のフォルダと隠し項目には立ち入らない。
/// `skip` の下（ホームの `~/Library` など）も走査しない。`cancel` が立ったら `None`。
pub fn scan(
    root: &Path,
    exclusions: &mut Exclusions,
    skip: &[PathBuf],
    cancel: &AtomicBool,
    progress: &ScanProgress,
) -> Option<Vec<(PathBuf, IndexEntry)>> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        progress.dirs.fetch_add(1, Ordering::Relaxed);
        let Ok(items) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in items.flatten() {
            let Ok(ft) = item.file_type() else { continue };
            let path = item.path();
            let is_dir = ft.is_dir();
            if let Some(tags) = item
                .file_name()
                .to_str()
                .and_then(|n| TaggedName::parse(n, is_dir))
                .map(|t| t.tags)
                && !tags.is_empty()
            {
                found.push((path.clone(), IndexEntry { tags, is_dir }));
                progress.found.fetch_add(1, Ordering::Relaxed);
            }
            if is_dir
                && !skip.iter().any(|s| path.starts_with(s))
                && exclusions.check_dir_entry(&path).is_none()
            {
                stack.push(path);
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::list_dir;
    use crate::test_util::tempdir;
    use std::fs;

    fn t(s: &str) -> TagName {
        TagName::new(s).unwrap()
    }

    fn build(root: &Path) -> TagIndex {
        let mut ex = Exclusions::new(Vec::new(), root.join("data"));
        let found = scan(
            root,
            &mut ex,
            &[root.join("skip")],
            &AtomicBool::new(false),
            &ScanProgress::default(),
        )
        .unwrap();
        let mut idx = TagIndex::default();
        idx.replace_root(root, found, 1);
        idx
    }

    fn sample() -> tempfile::TempDir {
        let tmp = tempdir();
        let r = tmp.path();
        for d in ["仕事{wk}/sub", "repo/.git", "skip", "plain"] {
            fs::create_dir_all(r.join(d)).unwrap();
        }
        for f in [
            "仕事{wk}/a{wk}.pdf",
            "仕事{wk}/sub/b{wk_r08}.pdf",
            "plain/c.txt",
            "plain/d{y26}.txt",
            "repo/e{wk}.txt",
            "skip/f{wk}.txt",
        ] {
            fs::write(r.join(f), "").unwrap();
        }
        tmp
    }

    #[test]
    fn scan_and_find() {
        let tmp = sample();
        let r = tmp.path();
        let idx = build(r);
        // Git 管理下と skip の下は走査しない。タグの無い項目は記録しない
        assert_eq!(idx.len(), 4);
        let wk: Vec<_> = idx
            .find(&t("wk"), &[])
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(
            wk,
            [
                r.join("仕事{wk}"),
                r.join("仕事{wk}/a{wk}.pdf"),
                r.join("仕事{wk}/sub/b{wk_r08}.pdf")
            ]
        );
        // 日付は同じ年なら一致（y26 で r08 も）
        assert_eq!(idx.find(&t("y26"), &[]).len(), 2);
        // 範囲を絞る
        assert_eq!(idx.find(&t("wk"), &[r.join("plain")]).len(), 0);
        assert_eq!(idx.aliases().label(&t("wk")), Some("仕事"));
        assert_eq!(idx.tag_counts()[&t("wk")], 3);
    }

    #[test]
    fn follows_renames_and_listings() {
        let tmp = sample();
        let r = tmp.path();
        let mut idx = build(r);
        // フォルダのリネーム: 中の項目はパスを付け替え、フォルダ自身はタグを読み直す
        fs::rename(r.join("仕事{wk}"), r.join("仕事{tx}")).unwrap();
        idx.apply_renames(&[(r.join("仕事{wk}"), r.join("仕事{tx}"))]);
        assert!(
            idx.find(&t("tx"), &[])
                .iter()
                .any(|(p, e)| *p == r.join("仕事{tx}") && e.is_dir)
        );
        assert_eq!(idx.find(&t("wk"), &[]).len(), 2);
        // タグを外したファイルは索引から消える
        fs::rename(r.join("plain/d{y26}.txt"), r.join("plain/d.txt")).unwrap();
        idx.apply_renames(&[(r.join("plain/d{y26}.txt"), r.join("plain/d.txt"))]);
        assert!(
            idx.find(&t("y26"), &[])
                .iter()
                .all(|(p, _)| !p.ends_with("d{y26}.txt"))
        );
        // アプリ外で付けたタグも、フォルダを表示すれば反映される
        fs::write(r.join("plain/g{nw}.txt"), "").unwrap();
        idx.update_dir(&r.join("plain"), &list_dir(&r.join("plain")).unwrap());
        assert_eq!(idx.find(&t("nw"), &[]).len(), 1);
    }

    #[test]
    fn save_and_load() {
        let tmp = sample();
        let r = tmp.path();
        let idx = build(r);
        let path = r.join("data/tag-index.json");
        idx.save(&path).unwrap();
        let back = TagIndex::load(&path);
        assert_eq!(back.len(), idx.len());
        assert_eq!(back.scanned_at(r), Some(1));
        fs::write(&path, "{broken").unwrap();
        assert!(TagIndex::load(&path).is_empty());
    }

    #[test]
    fn trash_paths() {
        // ゴミ箱の中の物はタグの矛盾の判定に入れない（R-126）
        assert!(in_trash(Path::new("/Volumes/r/ゴミ箱/a{wk}"), "ゴミ箱"));
        assert!(in_trash(Path::new("/Users/me/.Trash/a"), "ゴミ箱"));
        assert!(in_trash(Path::new("/Volumes/x/.Trashes/501/a"), ""));
        assert!(!in_trash(Path::new("/Volumes/r/書籍/a"), "ゴミ箱"));
    }
}
