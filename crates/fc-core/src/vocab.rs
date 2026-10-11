//! 語彙ファイル（PLAN.md §5.3・§5.4）。タグの表示名・色・別名・種類を持つ。
//! 語彙は表示用の補助情報で、失われてもタグ自体（ファイル名）は残る。

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use crate::tag::{KindResolver, TagKind, TagName};

/// `vocabulary.toml` をそのまま読んだ形。
#[derive(Debug, Default, Deserialize)]
pub struct RawVocabulary {
    #[serde(default)]
    tags: BTreeMap<String, TagInfo>,
}

/// 1つのタグの表示情報。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TagInfo {
    pub label: Option<String>,
    pub color: Option<String>,
    pub aliases: Vec<String>,
    pub kind: Option<KindName>,
}

/// 語彙ファイルで指定できる種類。日付は書式で決まるため指定できない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KindName {
    Major,
    Middle,
    Minor,
}

impl From<KindName> for TagKind {
    fn from(k: KindName) -> Self {
        match k {
            KindName::Major => TagKind::Major,
            KindName::Middle => TagKind::Middle,
            KindName::Minor => TagKind::Minor,
        }
    }
}

/// 検証済みの語彙。
#[derive(Debug, Clone, Default)]
pub struct Vocabulary {
    tags: HashMap<TagName, TagInfo>,
    aliases: HashMap<String, TagName>,
}

impl Vocabulary {
    /// 読んだ内容を検証する。タグ名の規則違反、日付タグへの種類指定、別名の重複はエラー。
    pub fn from_raw(raw: RawVocabulary) -> Result<Self, String> {
        let mut vocab = Self::default();
        for (key, info) in raw.tags {
            let tag = TagName::new(&key).map_err(|e| format!("タグ {key:?}: {e}"))?;
            if tag.is_date() && info.kind.is_some() {
                return Err(format!(
                    "タグ {key:?} は日付タグのため kind を指定できません"
                ));
            }
            for alias in &info.aliases {
                if let Some(other) = vocab.aliases.insert(alias.clone(), tag.clone()) {
                    return Err(format!(
                        "別名 {alias:?} が {other} と {tag} で重複しています"
                    ));
                }
            }
            vocab.tags.insert(tag, info);
        }
        Ok(vocab)
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub fn get(&self, tag: &TagName) -> Option<&TagInfo> {
        self.tags.get(tag)
    }

    /// 入力された語をタグ名に解決する。登録済みのタグ名 → 別名 → 未登録のタグ名の順に調べる。
    /// 別名を優先しないと、規則に合う別名（`invoice` 等）が未登録のタグとして扱われてしまう。
    pub fn resolve_input(&self, input: &str) -> Option<TagName> {
        let as_tag = TagName::new(input).ok();
        if let Some(tag) = as_tag.as_ref().filter(|t| self.tags.contains_key(*t)) {
            return Some(tag.clone());
        }
        self.aliases.get(input).cloned().or(as_tag)
    }
}

impl KindResolver for Vocabulary {
    fn resolve(&self, tag: &TagName) -> TagKind {
        self.tags
            .get(tag)
            .and_then(|info| info.kind)
            .map_or(TagKind::Unclassified, TagKind::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag::kind_of;

    fn load(text: &str) -> Result<Vocabulary, String> {
        Vocabulary::from_raw(toml::from_str(text).unwrap())
    }

    #[test]
    fn kinds_and_aliases() {
        let v = load(
            r#"
[tags.pj-alpha]
label = "プロジェクト α"
kind = "major"

[tags.inv]
label = "請求書"
kind = "middle"
aliases = ["invoice", "請求書"]
"#,
        )
        .unwrap();
        let t = |s| TagName::new(s).unwrap();
        assert_eq!(kind_of(&t("pj-alpha"), &v), TagKind::Major);
        assert_eq!(kind_of(&t("inv"), &v), TagKind::Middle);
        assert_eq!(kind_of(&t("other"), &v), TagKind::Unclassified);
        assert_eq!(kind_of(&t("y2026"), &v), TagKind::Date);
        assert_eq!(v.resolve_input("請求書"), Some(t("inv")));
        assert_eq!(v.resolve_input("invoice"), Some(t("inv")));
        assert_eq!(v.resolve_input("inv"), Some(t("inv")));
        assert_eq!(v.resolve_input("new-tag"), Some(t("new-tag")));
        assert_eq!(v.resolve_input("Bad"), None);
        assert_eq!(v.get(&t("inv")).unwrap().label.as_deref(), Some("請求書"));
    }

    #[test]
    fn rejects_bad_entries() {
        assert!(load("[tags.Bad]\n").is_err());
        assert!(load("[tags.r08]\nkind = \"major\"\n").is_err());
        assert!(load("[tags.a]\naliases=[\"x\"]\n[tags.b]\naliases=[\"x\"]\n").is_err());
        assert!(toml::from_str::<RawVocabulary>("[tags.a]\nkind = \"date\"\n").is_err());
    }
}
