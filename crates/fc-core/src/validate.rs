//! リネーム前の名前の検証（PLAN.md §4.4）。
//!
//! 変更で新たに生じる問題は実行を止める「エラー」、元の名前に既にある問題は「警告」にする。
//! 元の名前に問題があるだけでタグ付けできなくなるのを避けるため。
//! 名前の衝突とパス全体の長さはファイルシステムと設定に依存するため、リネーム計画（S2）で検証する。

use std::fmt;

/// APFS のファイル名の上限（UTF-8 のバイト数）。
pub const MAX_NAME_UTF8_BYTES: usize = 255;
/// NTFS のファイル名の上限（UTF-16 の単位数）。
pub const MAX_NAME_UTF16_UNITS: usize = 255;

/// Windows で使えない文字（制御文字は別に判定する）。
const FORBIDDEN_CHARS: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Windows の予約名。拡張子付き（`CON.txt`）も予約される。
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 名前に使えない文字か（Windows で使えない記号と制御文字。macOS でも `/` と `:` は使えない。R-127）。
pub fn is_forbidden_char(c: char) -> bool {
    FORBIDDEN_CHARS.contains(&c) || c.is_control()
}

/// 名前の問題の種類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    TooLongUtf8(usize),
    TooLongUtf16(usize),
    ForbiddenChar(char),
    ControlChar,
    TrailingSpaceOrDot,
    Reserved,
    /// Windows から見たパス全体が長すぎる（UTF-16 単位）。リネーム計画で付ける警告。
    PathTooLong(usize),
}

impl fmt::Display for NameProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "名前が空です"),
            Self::TooLongUtf8(n) => {
                write!(
                    f,
                    "名前が長すぎます（UTF-8 で {n} バイト。上限 {MAX_NAME_UTF8_BYTES}）"
                )
            }
            Self::TooLongUtf16(n) => {
                write!(
                    f,
                    "名前が長すぎます（UTF-16 で {n} 単位。上限 {MAX_NAME_UTF16_UNITS}）"
                )
            }
            Self::ForbiddenChar(c @ ('/' | ':')) => {
                write!(f, "macOS・Windows で使えない文字 {c:?} を含みます")
            }
            Self::ForbiddenChar(c) => write!(f, "Windows で使えない文字 {c:?} を含みます"),
            Self::ControlChar => write!(f, "制御文字を含みます"),
            Self::TrailingSpaceOrDot => write!(f, "スペースかピリオドで終わっています"),
            Self::Reserved => write!(f, "Windows の予約名です"),
            Self::PathTooLong(n) => {
                write!(f, "Windows から見たパスが長すぎます（{n} 文字。上限 260）")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// 変更で新たに生じる問題。実行しない。
    Error,
    /// 元の名前に既にある問題。実行はできる。
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub problem: NameProblem,
    pub severity: Severity,
}

/// 変更前と変更後の名前を比べて問題を列挙する。
pub fn check_rename(old: &str, new: &str) -> Vec<Issue> {
    let before = problems(old);
    problems(new)
        .into_iter()
        .map(|problem| {
            // 長さは値が変わるので種類だけで比べる
            let existed = before
                .iter()
                .any(|b| std::mem::discriminant(b) == std::mem::discriminant(&problem));
            let severity = if existed {
                Severity::Warning
            } else {
                Severity::Error
            };
            Issue { problem, severity }
        })
        .collect()
}

/// 実行を止めるエラーがあるか。
pub fn has_error(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.severity == Severity::Error)
}

/// 1つの名前の問題を列挙する。
pub fn problems(name: &str) -> Vec<NameProblem> {
    let mut found = Vec::new();
    if name.is_empty() {
        found.push(NameProblem::Empty);
        return found;
    }
    if name.len() > MAX_NAME_UTF8_BYTES {
        found.push(NameProblem::TooLongUtf8(name.len()));
    }
    let utf16 = name.encode_utf16().count();
    if utf16 > MAX_NAME_UTF16_UNITS {
        found.push(NameProblem::TooLongUtf16(utf16));
    }
    for c in FORBIDDEN_CHARS {
        if name.contains(c) {
            found.push(NameProblem::ForbiddenChar(c));
        }
    }
    if name.chars().any(char::is_control) {
        found.push(NameProblem::ControlChar);
    }
    if name.ends_with([' ', '.']) {
        found.push(NameProblem::TrailingSpaceOrDot);
    }
    if is_reserved(name) {
        found.push(NameProblem::Reserved);
    }
    found
}

fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_rename_has_no_issues() {
        assert!(check_rename("memo.txt", "memo{iv}.txt").is_empty());
    }

    #[test]
    fn length_limits() {
        // ASCII 250 文字 + `{iv}` で 255 を超える
        let base = "a".repeat(250);
        let issues = check_rename(&format!("{base}.txt"), &format!("{base}{{iv}}.txt"));
        assert!(
            issues
                .iter()
                .any(|i| i.problem == NameProblem::TooLongUtf8(258))
        );
        assert!(has_error(&issues));

        // 日本語は UTF-8 で 3 バイト、UTF-16 で 1 単位
        let jp = "あ".repeat(84); // 252 バイト
        let issues = check_rename(&jp, &format!("{jp}{{iv}}"));
        assert!(matches!(
            issues[..],
            [Issue {
                problem: NameProblem::TooLongUtf8(256),
                severity: Severity::Error
            }]
        ));
    }

    #[test]
    fn utf16_limit() {
        // 絵文字は UTF-16 で 2 単位、UTF-8 で 4 バイト。UTF-8 側が先に超えるため両方出る
        let name = "😀".repeat(128);
        let p = problems(&name);
        assert!(p.contains(&NameProblem::TooLongUtf16(256)));
    }

    #[test]
    fn existing_problems_are_warnings() {
        let issues = check_rename("a:b.txt", "a:b{iv}.txt");
        assert_eq!(
            issues,
            vec![Issue {
                problem: NameProblem::ForbiddenChar(':'),
                severity: Severity::Warning
            }]
        );
        assert!(!has_error(&issues));
    }

    #[test]
    fn reserved_names() {
        assert!(problems("CON").contains(&NameProblem::Reserved));
        assert!(problems("con.txt").contains(&NameProblem::Reserved));
        assert!(problems("Lpt9.tar.gz").contains(&NameProblem::Reserved));
        assert!(!problems("CONSOLE.txt").contains(&NameProblem::Reserved));
        assert!(!problems("CON{iv}.txt").contains(&NameProblem::Reserved));
        // タグを外して予約名になる場合はエラー
        assert!(has_error(&check_rename("CON{iv}.txt", "CON.txt")));
    }

    #[test]
    fn trailing_space_or_dot() {
        assert!(has_error(&check_rename("a {iv}", "a ")));
        assert!(!has_error(&check_rename("a ", "a {iv}")));
    }

    #[test]
    fn control_chars() {
        assert!(problems("a\u{7}b").contains(&NameProblem::ControlChar));
    }
}
