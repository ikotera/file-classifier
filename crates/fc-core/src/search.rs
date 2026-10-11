//! ファイル名の検索（R-017）。
//!
//! 検索語は空白区切り。`#` で始まる語はタグの条件、それ以外は名前の条件で、すべてを満たす項目を返す。
//!
//! | 語 | 条件 |
//! |---|---|
//! | `報告` | タグを除いた名前（拡張子を含む）に含む。大文字小文字と Unicode の正規化の違いは無視する |
//! | `#inv` | タグ `inv` を持つ。日付タグは同じ年なら一致（`#y2026` で `r08` も見つかる。R-008） |
//!
//! 範囲は指定したフォルダの下全体。浅い階層から順に探すので、件数の上限に達しても近いものが残る。
//! 対象外のフォルダ（§6.1）には立ち入らない。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use unicode_normalization::UnicodeNormalization;

use crate::exclude::Exclusions;
use crate::listing::{Entry, list_dir};
use crate::tag::TagName;

/// 解釈済みの検索語。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// 名前の条件（NFC・小文字にしたもの）。
    words: Vec<String>,
    tags: Vec<TagName>,
}

impl Query {
    /// 検索語を解釈する。`#` の後ろがタグ名の規則に合わなければエラー。
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut query = Self::default();
        for word in input.split_whitespace() {
            match word.strip_prefix('#').or_else(|| word.strip_prefix('＃')) {
                Some("") => {}
                Some(tag) => {
                    let tag = TagName::new(tag).map_err(|e| format!("#{tag}: {e}"))?;
                    query.tags.push(tag);
                }
                None => query.words.push(normalize(word)),
            }
        }
        Ok(query)
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.tags.is_empty()
    }

    /// 名前の条件の語（`#タグ` を除く）。Spotlight の内容検索に渡す（R-021）。
    pub fn text_terms(input: &str) -> String {
        input
            .split_whitespace()
            .filter(|w| !w.starts_with('#') && !w.starts_with('＃'))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// タグの条件だけを満たすか（内容検索の結果を絞り込むのに使う）。
    pub fn matches_tags(&self, entry: &Entry) -> bool {
        self.tags
            .iter()
            .all(|q| entry.tags.iter().any(|t| t.matches(q)))
    }

    pub fn matches(&self, entry: &Entry) -> bool {
        if !self.matches_tags(entry) {
            return false;
        }
        if self.words.is_empty() {
            return true;
        }
        let name = normalize(&entry.display_name);
        self.words.iter().all(|w| name.contains(w.as_str()))
    }
}

/// 比較用に NFC へ正規化して小文字にする（macOS のファイル名は分解形のことがあるため）。
fn normalize(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

/// 検索結果。
#[derive(Debug, Default)]
pub struct SearchResult {
    pub entries: Vec<Entry>,
    /// 件数の上限に達して打ち切ったか。
    pub truncated: bool,
    /// 中止されたか（新しい検索が始まった等）。
    pub cancelled: bool,
    /// 調べたフォルダの数。
    pub dirs_scanned: usize,
}

/// `root` の下から `query` に合う項目を探す。`cancel` が立ったら途中で止める。
pub fn search(
    root: &Path,
    query: &Query,
    exclusions: &mut Exclusions,
    cancel: &AtomicBool,
    limit: usize,
) -> SearchResult {
    let mut result = SearchResult::default();
    let mut queue = VecDeque::from([root.to_owned()]);
    while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
        let Ok(entries) = list_dir(&dir) else {
            continue;
        };
        result.dirs_scanned += 1;
        for entry in entries {
            if entry.is_dir() && exclusions.check_dir_entry(&entry.path).is_none() {
                queue.push_back(entry.path.clone());
            }
            if query.matches(&entry) {
                if result.entries.len() >= limit {
                    result.truncated = true;
                    return result;
                }
                result.entries.push(entry);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    fn names(r: &SearchResult) -> Vec<String> {
        r.entries.iter().map(|e| e.name.clone()).collect()
    }

    fn run(root: &Path, q: &str, limit: usize) -> SearchResult {
        let mut ex = Exclusions::new(Vec::new(), root.join("data"));
        search(
            root,
            &Query::parse(q).unwrap(),
            &mut ex,
            &AtomicBool::new(false),
            limit,
        )
    }

    #[test]
    fn parse_query() {
        let q = Query::parse("報告 #inv  #y2026 PDF").unwrap();
        assert_eq!(q.words, ["報告", "pdf"]);
        assert_eq!(q.tags.len(), 2);
        assert!(Query::parse("#Bad").is_err());
        assert!(Query::parse("  # ").unwrap().is_empty());
        assert_eq!(Query::text_terms("請求 #inv 2026 ＃r08"), "請求 2026");
    }

    #[test]
    fn finds_by_name_and_tag() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("a/b")).unwrap();
        fs::create_dir_all(r.join("repo/.git")).unwrap();
        fs::write(r.join("報告書{inv_r08}.pdf"), "").unwrap();
        fs::write(r.join("a/b/月次報告{inv}.xlsx"), "").unwrap();
        fs::write(r.join("a/memo.txt"), "").unwrap();
        fs::write(r.join("repo/報告.txt"), "").unwrap(); // Git 管理下は探さない
        // 分解形（NFD）の名前も見つかる
        fs::write(r.join("か\u{3099}いド報告.txt"), "").unwrap();

        assert_eq!(names(&run(r, "報告", 100)).len(), 3);
        assert_eq!(
            names(&run(r, "報告 #inv", 100)),
            ["報告書{inv_r08}.pdf", "月次報告{inv}.xlsx"]
        );
        assert_eq!(names(&run(r, "#y2026", 100)), ["報告書{inv_r08}.pdf"]);
        assert_eq!(names(&run(r, "がいド", 100)), ["か\u{3099}いド報告.txt"]);
        assert_eq!(names(&run(r, "MEMO", 100)), ["memo.txt"]);
        // フォルダ名も対象
        assert_eq!(names(&run(r, "b", 100)), ["b"]);
    }

    #[test]
    fn limit_and_cancel() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir(r.join("deep")).unwrap();
        fs::write(r.join("deep/x1.txt"), "").unwrap();
        fs::write(r.join("x2.txt"), "").unwrap();
        fs::write(r.join("x3.txt"), "").unwrap();
        let res = run(r, "x", 2);
        assert!(res.truncated);
        // 浅い階層が先
        assert_eq!(names(&res), ["x2.txt", "x3.txt"]);
        let mut ex = Exclusions::new(Vec::new(), r.join("data"));
        let res = search(
            r,
            &Query::parse("x").unwrap(),
            &mut ex,
            &AtomicBool::new(true),
            10,
        );
        assert!(res.cancelled && res.entries.is_empty());
    }
}
