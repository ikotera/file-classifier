//! タグ名の検証と種類（PLAN.md §5.1・§5.4）。

use std::cmp::Ordering;
use std::fmt;

/// 推奨するタグ名の最大文字数（R-014）。超えても使えるが注意を出す。
pub const RECOMMENDED_MAX_LEN: usize = 5;

/// 令和元年の前年。令和 N 年 = 西暦 `REIWA_OFFSET + N` 年。
const REIWA_OFFSET: u16 = 2018;

/// 規則（`^[a-z][a-z0-9]*(-[a-z0-9]+)*$`）を満たすことが保証されたタグ名。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TagName(String);

/// タグ名が規則に合わない理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagNameError {
    Empty,
    /// 先頭が英小文字でない。
    BadStart,
    /// 使えない文字（位置はバイト単位）。
    BadChar {
        index: usize,
        ch: char,
    },
    /// 末尾が `-`、または `-` が連続している。
    BadHyphen,
}

impl fmt::Display for TagNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "タグ名が空です"),
            Self::BadStart => write!(f, "タグ名は英小文字で始めてください"),
            Self::BadChar { ch, .. } => {
                write!(
                    f,
                    "タグ名に使えない文字 {ch:?} があります（a-z、0-9、- のみ）"
                )
            }
            Self::BadHyphen => write!(f, "- は末尾に置けず、連続もできません"),
        }
    }
}

impl std::error::Error for TagNameError {}

impl TagName {
    /// 規則を検証してタグ名を作る。
    pub fn new(s: &str) -> Result<Self, TagNameError> {
        let bytes = s.as_bytes();
        let Some(&first) = bytes.first() else {
            return Err(TagNameError::Empty);
        };
        if !first.is_ascii_lowercase() {
            return Err(TagNameError::BadStart);
        }
        let mut prev_hyphen = false;
        for (index, ch) in s.char_indices() {
            match ch {
                'a'..='z' | '0'..='9' => prev_hyphen = false,
                '-' if prev_hyphen => return Err(TagNameError::BadHyphen),
                '-' => prev_hyphen = true,
                _ => return Err(TagNameError::BadChar { index, ch }),
            }
        }
        if prev_hyphen {
            return Err(TagNameError::BadHyphen);
        }
        Ok(Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 推奨の長さ（5文字）を超えているか（R-014）。
    pub fn exceeds_recommended_len(&self) -> bool {
        self.0.len() > RECOMMENDED_MAX_LEN
    }

    /// 日付タグなら西暦年を返す。`y2026` → 2026、`r08` → 2026（R-008）。
    pub fn year(&self) -> Option<u16> {
        let (prefix, digits) = self.0.split_at(1);
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        match (prefix, digits.len()) {
            ("y", 4) => digits.parse().ok(),
            ("r", 1 | 2) => match digits.parse::<u16>() {
                Ok(n) if n >= 1 => Some(REIWA_OFFSET + n),
                _ => None,
            },
            _ => None,
        }
    }

    /// 日付タグか（書式で自動判定。§5.4）。
    pub fn is_date(&self) -> bool {
        self.year().is_some()
    }

    /// 検索・絞り込みで同じタグとみなすか。日付タグは西暦年で比べる（R-008）。
    pub fn matches(&self, other: &TagName) -> bool {
        match (self.year(), other.year()) {
            (Some(a), Some(b)) => a == b,
            _ => self == other,
        }
    }
}

impl fmt::Display for TagName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for TagName {
    type Err = TagNameError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// タグの種類。ファイル名にはこの宣言順で並べる（R-011）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TagKind {
    Date,
    Major,
    Middle,
    Minor,
    /// 語彙に未登録、または種類が未指定。
    Unclassified,
}

/// タグ名から種類を引く仕組み。語彙ファイル（S2）が実装する。
/// 日付タグは書式で決まるため、実装側で判定する必要はない（[`kind_of`] が先に判定する）。
pub trait KindResolver {
    fn resolve(&self, tag: &TagName) -> TagKind;
}

/// 語彙を持たないときの既定。日付以外はすべて未分類。
pub struct NoVocabulary;

impl KindResolver for NoVocabulary {
    fn resolve(&self, _tag: &TagName) -> TagKind {
        TagKind::Unclassified
    }
}

/// 日付タグを優先して種類を決める。
pub fn kind_of(tag: &TagName, resolver: &impl KindResolver) -> TagKind {
    if tag.is_date() {
        TagKind::Date
    } else {
        resolver.resolve(tag)
    }
}

/// ファイル名に書く順序。種類順、同じ種類の中はアルファベット順（R-011・R-012）。
pub fn compare(a: &TagName, b: &TagName, resolver: &impl KindResolver) -> Ordering {
    kind_of(a, resolver)
        .cmp(&kind_of(b, resolver))
        .then_with(|| a.cmp(b))
}

/// 並べ替えと重複除去を行い、ファイル名に書く順のタグ列にする。
pub fn normalize(tags: &mut Vec<TagName>, resolver: &impl KindResolver) {
    tags.sort_by(|a, b| compare(a, b, resolver));
    tags.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TagName {
        TagName::new(s).unwrap()
    }

    #[test]
    fn valid_names() {
        for s in ["a", "inv", "pj-alpha", "y2026", "r08", "a1-b2-c3"] {
            assert!(TagName::new(s).is_ok(), "{s}");
        }
    }

    #[test]
    fn invalid_names() {
        assert_eq!(TagName::new(""), Err(TagNameError::Empty));
        assert_eq!(TagName::new("1abc"), Err(TagNameError::BadStart));
        assert_eq!(TagName::new("-abc"), Err(TagNameError::BadStart));
        assert_eq!(TagName::new("Abc"), Err(TagNameError::BadStart));
        assert_eq!(TagName::new("ab-"), Err(TagNameError::BadHyphen));
        assert_eq!(TagName::new("a--b"), Err(TagNameError::BadHyphen));
        assert!(matches!(
            TagName::new("a_b"),
            Err(TagNameError::BadChar { ch: '_', .. })
        ));
        assert!(matches!(
            TagName::new("aB"),
            Err(TagNameError::BadChar { ch: 'B', .. })
        ));
        assert!(matches!(TagName::new("請求"), Err(TagNameError::BadStart)));
        assert!(matches!(
            TagName::new("a請"),
            Err(TagNameError::BadChar { ch: '請', .. })
        ));
    }

    #[test]
    fn recommended_len() {
        assert!(!t("abcde").exceeds_recommended_len());
        assert!(t("abcdef").exceeds_recommended_len());
    }

    #[test]
    fn years() {
        assert_eq!(t("y2026").year(), Some(2026));
        assert_eq!(t("r08").year(), Some(2026));
        assert_eq!(t("r8").year(), Some(2026));
        assert_eq!(t("r1").year(), Some(2019));
        assert_eq!(t("r0").year(), None);
        assert_eq!(t("r00").year(), None);
        assert_eq!(t("r123").year(), None);
        assert_eq!(t("y26").year(), None);
        assert_eq!(t("y2026a").year(), None);
        assert_eq!(t("h30").year(), None);
    }

    #[test]
    fn matching_by_year() {
        assert!(t("y2026").matches(&t("r08")));
        assert!(t("r8").matches(&t("r08")));
        assert!(!t("y2025").matches(&t("r08")));
        assert!(t("inv").matches(&t("inv")));
        assert!(!t("inv").matches(&t("pj")));
    }

    struct Vocab;
    impl KindResolver for Vocab {
        fn resolve(&self, tag: &TagName) -> TagKind {
            match tag.as_str() {
                "pj-b" | "pj-a" => TagKind::Major,
                "inv" => TagKind::Middle,
                "draft" => TagKind::Minor,
                _ => TagKind::Unclassified,
            }
        }
    }

    #[test]
    fn ordering() {
        let mut tags = vec![
            t("zz"),
            t("draft"),
            t("inv"),
            t("pj-b"),
            t("y2026"),
            t("pj-a"),
            t("aa"),
            t("inv"),
        ];
        normalize(&mut tags, &Vocab);
        let names: Vec<_> = tags.iter().map(TagName::as_str).collect();
        assert_eq!(names, ["y2026", "pj-a", "pj-b", "inv", "draft", "aa", "zz"]);
    }

    #[test]
    fn ordering_without_vocabulary() {
        let mut tags = vec![t("inv"), t("r08"), t("abc")];
        normalize(&mut tags, &NoVocabulary);
        let names: Vec<_> = tags.iter().map(TagName::as_str).collect();
        assert_eq!(names, ["r08", "abc", "inv"]);
    }
}
