//! タグ名の検証と種類（PLAN.md §5.1・§5.4。R-027 で規則を変更）。
//!
//! | 種類 | 形 | 例 |
//! |---|---|---|
//! | 通常のタグ | 英小文字で始まる2文字（`a-z`・`0-9`） | `wk`、`iv`、`p1` |
//! | 日付タグ | 接頭辞1文字＋数字2文字の3文字。`y` は西暦の下2桁、`r`・`h`・`s` は令和・平成・昭和 | `y26`、`r08`、`h31`、`s64` |

use std::cmp::Ordering;
use std::fmt;

/// 和暦タグの接頭辞・元年の前年・最終年（Q8: 令和 `r`・平成 `h`・昭和 `s` に限定）。
/// 元号 N 年 = 西暦（元年の前年 + N）年。令和は継続中のため2桁の上限まで認める。
const ERAS: [(u8, u16, u16); 3] = [(b'r', 2018, 99), (b'h', 1988, 31), (b's', 1925, 64)];

/// 西暦の下2桁をどちらの世紀とみなすかの境目。00〜49 は 2000 年代、50〜99 は 1900 年代。
const CENTURY_PIVOT: u16 = 50;

/// 規則を満たすことが保証されたタグ名。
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
    /// 長さが合わない（通常のタグは2文字、日付タグは3文字）。
    BadLength(usize),
    /// 日付タグの形だが、元号の範囲外（`r00`、`h32` 等）。
    BadEra,
}

impl fmt::Display for TagNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "タグ名が空です"),
            Self::BadStart => write!(f, "タグ名は英小文字で始めてください"),
            Self::BadChar { ch, .. } => {
                write!(f, "タグ名に使えない文字 {ch:?} があります（a-z、0-9 のみ）")
            }
            Self::BadLength(n) => write!(
                f,
                "タグ名は2文字（日付は y26・r08 のように3文字）にしてください（{n} 文字です）"
            ),
            Self::BadEra => write!(f, "元号の範囲外です（令和 1〜99、平成 1〜31、昭和 1〜64）"),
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
        if let Some((index, ch)) = s
            .char_indices()
            .find(|(_, c)| !matches!(c, 'a'..='z' | '0'..='9'))
        {
            return Err(TagNameError::BadChar { index, ch });
        }
        match bytes.len() {
            // `r8` のような「日付の接頭辞＋数字1文字」は和暦と紛らわしいので認めない（日付は `r08` と書く）
            2 if ERAS.iter().any(|e| e.0 == first) && bytes[1].is_ascii_digit() => {
                Err(TagNameError::BadLength(2))
            }
            2 if first == b'y' && bytes[1].is_ascii_digit() => Err(TagNameError::BadLength(2)),
            2 => Ok(Self(s.to_owned())),
            3 if bytes[1..].iter().all(u8::is_ascii_digit) && year_of(bytes).is_some() => {
                Ok(Self(s.to_owned()))
            }
            3 if bytes[1..].iter().all(u8::is_ascii_digit) && ERAS.iter().any(|e| e.0 == first) => {
                Err(TagNameError::BadEra)
            }
            n => Err(TagNameError::BadLength(n)),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 日付タグなら西暦年を返す。`y26` → 2026、`y98` → 1998、`r08` → 2026、`h31` → 2019、`s64` → 1989（R-008）。
    pub fn year(&self) -> Option<u16> {
        year_of(self.0.as_bytes())
    }

    /// 日付タグか（3文字のタグは全て日付）。
    pub fn is_date(&self) -> bool {
        self.0.len() == 3
    }

    /// 検索・絞り込みで同じタグとみなすか。日付タグは西暦年で比べる（R-008）。
    pub fn matches(&self, other: &TagName) -> bool {
        match (self.year(), other.year()) {
            (Some(a), Some(b)) => a == b,
            _ => self == other,
        }
    }
}

/// 日付タグの形（接頭辞＋数字2文字）なら西暦年。
fn year_of(b: &[u8]) -> Option<u16> {
    if b.len() != 3 || !b[1].is_ascii_digit() || !b[2].is_ascii_digit() {
        return None;
    }
    let n = u16::from(b[1] - b'0') * 10 + u16::from(b[2] - b'0');
    if b[0] == b'y' {
        return Some(if n < CENTURY_PIVOT {
            2000 + n
        } else {
            1900 + n
        });
    }
    let &(_, offset, last) = ERAS.iter().find(|e| e.0 == b[0])?;
    (1..=last).contains(&n).then_some(offset + n)
}

impl fmt::Display for TagName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl serde::Serialize for TagName {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for TagName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(&s).map_err(|e| serde::de::Error::custom(format!("タグ {s:?}: {e}")))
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
        for s in [
            "wk", "iv", "p1", "a9", "y26", "y99", "r08", "h31", "s64", "r99",
        ] {
            assert!(TagName::new(s).is_ok(), "{s}");
        }
    }

    #[test]
    fn invalid_names() {
        assert_eq!(TagName::new(""), Err(TagNameError::Empty));
        assert_eq!(TagName::new("1a"), Err(TagNameError::BadStart));
        assert_eq!(TagName::new("Ab"), Err(TagNameError::BadStart));
        assert_eq!(TagName::new("a"), Err(TagNameError::BadLength(1)));
        assert_eq!(TagName::new("inv"), Err(TagNameError::BadLength(3)));
        assert_eq!(TagName::new("work"), Err(TagNameError::BadLength(4)));
        assert_eq!(TagName::new("y2026"), Err(TagNameError::BadLength(5)));
        // 「日付の接頭辞＋数字1文字」は和暦・西暦と紛らわしいので認めない
        assert_eq!(TagName::new("r8"), Err(TagNameError::BadLength(2)));
        assert_eq!(TagName::new("y6"), Err(TagNameError::BadLength(2)));
        assert!(TagName::new("ra").is_ok());
        assert_eq!(TagName::new("r00"), Err(TagNameError::BadEra));
        assert_eq!(TagName::new("h32"), Err(TagNameError::BadEra));
        assert_eq!(TagName::new("s65"), Err(TagNameError::BadEra));
        assert_eq!(TagName::new("t10"), Err(TagNameError::BadLength(3)));
        assert!(matches!(
            TagName::new("a-"),
            Err(TagNameError::BadChar { ch: '-', .. })
        ));
        assert!(matches!(
            TagName::new("aB"),
            Err(TagNameError::BadChar { ch: 'B', .. })
        ));
        assert!(matches!(
            TagName::new("a請"),
            Err(TagNameError::BadChar { ch: '請', .. })
        ));
    }

    #[test]
    fn years() {
        assert_eq!(t("y26").year(), Some(2026));
        assert_eq!(t("y00").year(), Some(2000));
        assert_eq!(t("y49").year(), Some(2049));
        assert_eq!(t("y50").year(), Some(1950));
        assert_eq!(t("y98").year(), Some(1998));
        assert_eq!(t("r08").year(), Some(2026));
        assert_eq!(t("r01").year(), Some(2019));
        assert_eq!(t("h01").year(), Some(1989));
        assert_eq!(t("h31").year(), Some(2019));
        assert_eq!(t("s64").year(), Some(1989));
        assert_eq!(t("s01").year(), Some(1926));
        assert_eq!(t("wk").year(), None);
        assert!(t("y26").is_date() && !t("wk").is_date());
    }

    #[test]
    fn matching_by_year() {
        assert!(t("y26").matches(&t("r08")));
        assert!(!t("y25").matches(&t("r08")));
        assert!(t("h31").matches(&t("r01")));
        assert!(t("s64").matches(&t("h01")));
        assert!(t("y89").matches(&t("s64")));
        assert!(t("iv").matches(&t("iv")));
        assert!(!t("iv").matches(&t("pj")));
    }

    struct Vocab;
    impl KindResolver for Vocab {
        fn resolve(&self, tag: &TagName) -> TagKind {
            match tag.as_str() {
                "pb" | "pa" => TagKind::Major,
                "iv" => TagKind::Middle,
                "dr" => TagKind::Minor,
                _ => TagKind::Unclassified,
            }
        }
    }

    #[test]
    fn ordering() {
        let mut tags = vec![
            t("zz"),
            t("dr"),
            t("iv"),
            t("pb"),
            t("y26"),
            t("pa"),
            t("aa"),
            t("iv"),
        ];
        normalize(&mut tags, &Vocab);
        let names: Vec<_> = tags.iter().map(TagName::as_str).collect();
        assert_eq!(names, ["y26", "pa", "pb", "iv", "dr", "aa", "zz"]);
    }

    #[test]
    fn ordering_without_vocabulary() {
        let mut tags = vec![t("iv"), t("r08"), t("ab")];
        normalize(&mut tags, &NoVocabulary);
        let names: Vec<_> = tags.iter().map(TagName::as_str).collect();
        assert_eq!(names, ["r08", "ab", "iv"]);
    }
}
