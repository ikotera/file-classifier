//! ファイル名に埋め込んだタグブロックの解釈と書式化（PLAN.md §4.1・§4.2）。
//!
//! 書式: `<元の名前>{<tag1>_<tag2>}.<拡張子>`

use crate::tag::{KindResolver, TagName, normalize};

/// 1つの拡張子として扱う複合拡張子（§4.2）。小文字で比較する。
const COMPOUND_EXTENSIONS: [&str; 4] = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"];

/// ファイル名を「元の名前・タグ・拡張子」に分けたもの。
/// `base` と `ext` は元のファイル名の部分文字列で、バイト列を変えない（§4.2 元の名前の保全）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedName<'a> {
    /// タグブロックと拡張子を除いた元の名前。
    pub base: &'a str,
    /// ファイル名に書かれている順のタグ。
    pub tags: Vec<TagName>,
    /// 先頭の `.` を含む拡張子。無ければ空文字列。
    pub ext: &'a str,
}

impl<'a> TaggedName<'a> {
    /// ファイル名を解釈する。タグ付けの対象外（ドットファイル等）なら `None`。
    /// フォルダ（`is_dir`）は拡張子を持たないものとして扱う。
    pub fn parse(name: &'a str, is_dir: bool) -> Option<Self> {
        if name.is_empty() || name.starts_with('.') {
            return None;
        }
        let ext_start = if is_dir {
            name.len()
        } else {
            extension_start(name)
        };
        let (stem, ext) = name.split_at(ext_start);
        let (base, tags) = split_tag_block(stem).unwrap_or((stem, Vec::new()));
        Some(Self { base, tags, ext })
    }

    /// タグを差し替えたファイル名を作る。タグは並べ替えと重複除去をしてから書く。
    pub fn with_tags(&self, mut tags: Vec<TagName>, resolver: &impl KindResolver) -> String {
        normalize(&mut tags, resolver);
        format_name(self.base, &tags, self.ext)
    }

    /// 拡張子だけを差し替えたファイル名を作る（圧縮・解凍で使う。R-019）。タグは保つ。
    /// 空文字列を渡すと拡張子を外す。
    pub fn with_ext(&self, ext: &str) -> String {
        format_name(self.base, &self.tags, ext)
    }

    /// 元の名前だけを差し替えたファイル名を作る（R-005）。タグと拡張子は保つ。
    pub fn with_base(&self, base: &str) -> String {
        format_name(base, &self.tags, self.ext)
    }
}

/// 元の名前・タグ・拡張子からファイル名を組み立てる。タグが空ならブロックを書かない。
pub fn format_name(base: &str, tags: &[TagName], ext: &str) -> String {
    if tags.is_empty() {
        return format!("{base}{ext}");
    }
    let joined: Vec<&str> = tags.iter().map(TagName::as_str).collect();
    format!("{base}{{{}}}{ext}", joined.join("_"))
}

/// 拡張子が始まるバイト位置。拡張子が無ければ `name.len()`。
fn extension_start(name: &str) -> usize {
    let lower = name.to_ascii_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        if lower.len() > compound.len() && lower.ends_with(compound) {
            return name.len() - compound.len();
        }
    }
    match name.rfind('.') {
        // 先頭の `.` は拡張子の区切りではない。`{}` や空白を含む部分も拡張子とみなさない。
        Some(dot) if dot > 0 => {
            let ext = &name[dot + 1..];
            if ext.is_empty() || ext.contains(['{', '}', ' ']) {
                name.len()
            } else {
                dot
            }
        }
        _ => name.len(),
    }
}

/// 末尾の `{...}` がタグブロックなら「元の名前」とタグに分ける。
/// ブロック内のトークンがすべてタグ名規則に合うときだけタグとみなす（§4.2 解釈の条件）。
fn split_tag_block(stem: &str) -> Option<(&str, Vec<TagName>)> {
    let inner_end = stem.strip_suffix('}')?.len();
    let open = stem[..inner_end].rfind('{')?;
    if open == 0 {
        return None; // 元の名前が空になる名前（`{inv}.txt`）はタグとして扱わない
    }
    let inner = &stem[open + 1..inner_end];
    let tags = inner
        .split('_')
        .map(TagName::new)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some((&stem[..open], tags))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag::{NoVocabulary, TagKind};

    fn tags(names: &[&str]) -> Vec<TagName> {
        names.iter().map(|s| TagName::new(s).unwrap()).collect()
    }

    fn parse(name: &str) -> TaggedName<'_> {
        TaggedName::parse(name, false).unwrap()
    }

    #[test]
    fn parse_basic() {
        let p = parse("報告書{pj-alpha_inv_y2026}.pdf");
        assert_eq!(p.base, "報告書");
        assert_eq!(p.tags, tags(&["pj-alpha", "inv", "y2026"]));
        assert_eq!(p.ext, ".pdf");
    }

    #[test]
    fn parse_without_extension() {
        let p = parse("README{draft}");
        assert_eq!((p.base, p.ext), ("README", ""));
        assert_eq!(p.tags, tags(&["draft"]));
    }

    #[test]
    fn parse_untagged() {
        let p = parse("memo.txt");
        assert_eq!((p.base, p.ext), ("memo", ".txt"));
        assert!(p.tags.is_empty());
    }

    #[test]
    fn non_tag_block_is_part_of_name() {
        for name in [
            "資料{最終版}.pdf",
            "a{}.txt",
            "a{Inv}.txt",
            "a{inv_}.txt",
            "a{1st}.txt",
        ] {
            let p = parse(name);
            assert!(p.tags.is_empty(), "{name}");
            assert_eq!(format!("{}{}", p.base, p.ext), name);
        }
    }

    #[test]
    fn last_block_wins() {
        let p = parse("a{x}b{inv}.txt");
        assert_eq!(p.base, "a{x}b");
        assert_eq!(p.tags, tags(&["inv"]));
    }

    #[test]
    fn block_must_be_right_before_extension() {
        let p = parse("a{inv} copy.txt");
        assert!(p.tags.is_empty());
        assert_eq!(p.base, "a{inv} copy");
    }

    #[test]
    fn empty_base_is_not_tagged() {
        let p = parse("{inv}.txt");
        assert!(p.tags.is_empty());
        assert_eq!(p.base, "{inv}");
    }

    #[test]
    fn dotfiles_are_excluded() {
        assert_eq!(TaggedName::parse(".bashrc", false), None);
        assert_eq!(TaggedName::parse(".config", true), None);
        assert_eq!(TaggedName::parse("", false), None);
    }

    #[test]
    fn compound_extension() {
        let p = parse("backup{y2026}.tar.gz");
        assert_eq!((p.base, p.ext), ("backup", ".tar.gz"));
        assert_eq!(parse("backup.TAR.ZST").ext, ".TAR.ZST");
        assert_eq!(
            parse("x.tar.bz2").with_tags(tags(&["inv"]), &NoVocabulary),
            "x{inv}.tar.bz2"
        );
        // `.tar.gz` そのものはドットファイル
        assert_eq!(TaggedName::parse(".tar.gz", false), None);
    }

    #[test]
    fn dot_inside_name() {
        let p = parse("v1.2{inv}");
        assert_eq!((p.base, p.ext), ("v1.2", ""));
        assert_eq!(parse("v1.2 final").ext, "");
    }

    #[test]
    fn directories_have_no_extension() {
        let p = TaggedName::parse("project.2024{pj-a}", true).unwrap();
        assert_eq!((p.base, p.ext), ("project.2024", ""));
        assert_eq!(p.tags, tags(&["pj-a"]));
        let d = TaggedName::parse("photos.v2", true).unwrap();
        assert_eq!(d.with_tags(tags(&["inv"]), &NoVocabulary), "photos.v2{inv}");
    }

    #[test]
    fn add_and_remove_tags() {
        let p = parse("memo.txt");
        assert_eq!(
            p.with_tags(tags(&["inv", "abc", "inv"]), &NoVocabulary),
            "memo{abc_inv}.txt"
        );
        let p = parse("memo{inv}.txt");
        assert_eq!(p.with_tags(Vec::new(), &NoVocabulary), "memo.txt");
    }

    #[test]
    fn ordering_follows_kind() {
        struct V;
        impl KindResolver for V {
            fn resolve(&self, tag: &TagName) -> TagKind {
                if tag.as_str() == "pj" {
                    TagKind::Major
                } else {
                    TagKind::Unclassified
                }
            }
        }
        let p = parse("a.pdf");
        assert_eq!(
            p.with_tags(tags(&["aaa", "pj", "r08"]), &V),
            "a{r08_pj_aaa}.pdf"
        );
    }

    #[test]
    fn base_bytes_are_preserved() {
        // 「が」を分解形（NFD）で持つ名前も、そのまま保つ
        let nfd = "か\u{3099}いド.pdf";
        let p = parse(nfd);
        let renamed = p.with_tags(tags(&["inv"]), &NoVocabulary);
        assert_eq!(renamed, "か\u{3099}いド{inv}.pdf");
        assert_eq!(parse(&renamed).with_tags(Vec::new(), &NoVocabulary), nfd);
    }

    #[test]
    fn replace_extension() {
        assert_eq!(parse("a{inv}.pdf").with_ext(".zip"), "a{inv}.zip");
        assert_eq!(parse("a{inv}.zip").with_ext(""), "a{inv}");
        let d = TaggedName::parse("フォルダ{pj}", true).unwrap();
        assert_eq!(d.with_ext(".rar"), "フォルダ{pj}.rar");
    }

    #[test]
    fn rename_base_keeps_tags() {
        let p = parse("old{inv_y2026}.pdf");
        assert_eq!(p.with_base("new"), "new{inv_y2026}.pdf");
    }

    #[test]
    fn round_trip() {
        for name in [
            "a{inv}.pdf",
            "README{draft_x}",
            "x{y2026}.tar.xz",
            "plain.txt",
            "資料{最終版}.pdf",
        ] {
            let p = parse(name);
            assert_eq!(format_name(p.base, &p.tags, p.ext), name);
        }
    }
}
