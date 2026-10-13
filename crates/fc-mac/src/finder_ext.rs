//! finder_extension（同作者の Finder 右クリック拡張）の Copy Name・Copy Path・Search Name の移植（R-006）。
//!
//! 仕様は finder_extension の SPEC.md §1 に合わせる。ただし Search Name は、タグも除いた名前で検索する
//! （タグは検索の邪魔になるため）。ここは文字列の組み立てだけを行い、クリップボードやブラウザは呼び出し側で扱う。

use std::path::Path;

use fc_core::TaggedName;

/// Copy Name: 拡張子を含む名前を、1行1件で連結する。
pub fn names_text<P: AsRef<Path>>(paths: &[P]) -> String {
    paths
        .iter()
        .map(|p| {
            p.as_ref()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Copy Path: 絶対パスを二重引用符で囲み、`"` `\` `$` `` ` `` の前に `\` を付けて、1行1件で連結する。
/// ターミナルに貼っても空白で区切られないようにするため。
pub fn paths_text<P: AsRef<Path>>(paths: &[P]) -> String {
    paths
        .iter()
        .map(|p| {
            let mut quoted = String::from("\"");
            for c in p.as_ref().to_string_lossy().chars() {
                if matches!(c, '"' | '\\' | '$' | '`') {
                    quoted.push('\\');
                }
                quoted.push(c);
            }
            quoted.push('"');
            quoted
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Search Name で検索する語: タグと拡張子を除いた名前。
pub fn search_term(path: &Path, is_dir: bool) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match TaggedName::parse(&name, is_dir) {
        Some(parsed) => parsed.base.to_owned(),
        None => name,
    }
}

/// Google 検索の URL。
pub fn google_search_url(term: &str) -> String {
    search_url(GOOGLE_TEMPLATE, term)
}

/// 既定の検索エンジン（Google）の URL の型。
pub const GOOGLE_TEMPLATE: &str = "https://www.google.com/search?q=%s";

/// 検索エンジンの URL の型（`%s` に検索語が入る）から、検索の URL を作る。`%s` が複数あれば全てを置き換える。
pub fn search_url(template: &str, term: &str) -> String {
    template.replace("%s", &percent_encode(term))
}

/// 検索エンジンの URL の型として使えるか。使えなければ理由を返す。
pub fn check_search_template(template: &str) -> Result<(), &'static str> {
    let t = template.trim();
    if !(t.starts_with("https://") || t.starts_with("http://")) {
        Err("URL は https:// か http:// で始めてください")
    } else if !t.contains("%s") {
        Err("検索語を入れる位置に %s を書いてください")
    } else if t.chars().any(char::is_whitespace) {
        Err("URL に空白は使えません")
    } else {
        Ok(())
    }
}

/// URL のクエリ用に符号化する（英数字と `-_.~` 以外を `%XX` に。空白は `+`）。
fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn copy_name_and_path() {
        let paths = [
            PathBuf::from("/Users/me/Docs/report.txt"),
            PathBuf::from("/Users/me/Docs"),
        ];
        assert_eq!(names_text(&paths), "report.txt\nDocs");
        assert_eq!(
            paths_text(&paths),
            "\"/Users/me/Docs/report.txt\"\n\"/Users/me/Docs\""
        );
        assert_eq!(
            paths_text(&[PathBuf::from("/a/x\"$`\\ y")]),
            r#""/a/x\"\$\`\\ y""#
        );
    }

    #[test]
    fn search() {
        assert_eq!(
            search_term(Path::new("/x/報告書{iv_r08}.pdf"), false),
            "報告書"
        );
        assert_eq!(
            search_term(Path::new("/x/project.v2{pj}"), true),
            "project.v2"
        );
        assert_eq!(
            google_search_url("a b&c"),
            "https://www.google.com/search?q=a+b%26c"
        );
        assert_eq!(
            google_search_url("報"),
            "https://www.google.com/search?q=%E5%A0%B1"
        );
        assert_eq!(
            search_url("https://www.bing.com/search?q=%s", "a b"),
            "https://www.bing.com/search?q=a+b"
        );
        assert_eq!(
            search_url("https://duckduckgo.com/?q=%s&ia=%s", "報"),
            "https://duckduckgo.com/?q=%E5%A0%B1&ia=%E5%A0%B1"
        );
        assert!(check_search_template("https://duckduckgo.com/?q=%s").is_ok());
        assert!(check_search_template("duckduckgo.com/?q=%s").is_err());
        assert!(check_search_template("https://duckduckgo.com/").is_err());
        assert!(check_search_template("https://a.com/?q=%s x").is_err());
    }
}
