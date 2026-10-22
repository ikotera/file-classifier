//! 名前のブロック編集（R-062〜R-064）。
//!
//! 名前（タグと拡張子を除いた部分）を、区切り記号（空白・アンダーバー・アットマーク）と括弧で囲まれた
//! 領域で「ブロック」に分ける。ブロックを並べ替え・編集し、区切り記号（空白かアンダーバー）でつなぎ直す。
//!
//! 複数の名前をまとめて変えるときは、同じ位置のブロックどうしを比べ、共通の前後を残して違う部分を
//! ワイルドカード（＊）で表した「型」にする（`報告書1`・`報告書2`・`報告書` → `報告書＊`）。
//! 型を `レポート＊` に変えると、それぞれの ＊ の部分（`1`・`2`・空）を引き継いで `レポート1` 等になる。

/// ブロックを囲む括弧の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bracket {
    /// ( )
    Paren,
    /// （ ）
    FullParen,
    /// [ ]
    Square,
    /// ［ ］
    FullSquare,
    /// 【 】
    Lenticular,
    /// 「 」
    Corner,
    /// 『 』
    WhiteCorner,
    /// 〈 〉
    Angle,
    /// 《 》
    DoubleAngle,
}

impl Bracket {
    pub const ALL: [Bracket; 9] = [
        Bracket::Paren,
        Bracket::FullParen,
        Bracket::Square,
        Bracket::FullSquare,
        Bracket::Lenticular,
        Bracket::Corner,
        Bracket::WhiteCorner,
        Bracket::Angle,
        Bracket::DoubleAngle,
    ];

    pub fn chars(self) -> (char, char) {
        match self {
            Bracket::Paren => ('(', ')'),
            Bracket::FullParen => ('（', '）'),
            Bracket::Square => ('[', ']'),
            Bracket::FullSquare => ('［', '］'),
            Bracket::Lenticular => ('【', '】'),
            Bracket::Corner => ('「', '」'),
            Bracket::WhiteCorner => ('『', '』'),
            Bracket::Angle => ('〈', '〉'),
            Bracket::DoubleAngle => ('《', '》'),
        }
    }

    /// 表示用（`()` 等）。
    pub fn label(self) -> String {
        let (open, close) = self.chars();
        format!("{open}{close}")
    }

    /// 名前を分けるときにブロックとみなす括弧の開き。鉤括弧「」は会話や題名の引用に使うことが多いので、
    /// ブロックとみなさない（R-130。ボタンで当てることはできる）。
    fn opening(c: char) -> Option<Bracket> {
        Self::ALL
            .into_iter()
            .filter(|b| *b != Bracket::Corner)
            .find(|b| b.chars().0 == c)
    }
}

/// ブロック1つ。`bracket` があれば、`text` はその括弧の中身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub text: String,
    pub bracket: Option<Bracket>,
}

impl Block {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bracket: None,
        }
    }

    fn render(&self) -> String {
        match self.bracket {
            Some(b) => {
                let (open, close) = b.chars();
                format!("{open}{}{close}", self.text)
            }
            None => self.text.clone(),
        }
    }
}

/// 名前全体の区切り記号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Separator {
    #[default]
    Space,
    Underscore,
}

impl Separator {
    pub fn as_str(self) -> &'static str {
        match self {
            Separator::Space => " ",
            Separator::Underscore => "_",
        }
    }

    /// 名前に多く使われている方（同じなら空白）。
    pub fn guess<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let (mut spaces, mut unders) = (0, 0);
        for n in names {
            spaces += n.matches([' ', '　']).count();
            unders += n.matches('_').count();
        }
        if unders > spaces {
            Separator::Underscore
        } else {
            Separator::Space
        }
    }
}

/// ブロックの区切り記号（空白・全角空白・アンダーバー・アットマーク）。
fn is_delimiter(c: char) -> bool {
    matches!(c, ' ' | '　' | '_' | '@' | '＠')
}

/// 名前をブロックに分ける。閉じていない括弧は普通の文字として扱う。
pub fn split(name: &str) -> Vec<Block> {
    let chars: Vec<char> = name.chars().collect();
    let mut blocks = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, blocks: &mut Vec<Block>| {
        if !word.is_empty() {
            blocks.push(Block::plain(std::mem::take(word)));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_delimiter(c) {
            flush(&mut word, &mut blocks);
            i += 1;
            continue;
        }
        if let Some(b) = Bracket::opening(c)
            && let Some(len) = chars[i + 1..].iter().position(|&x| x == b.chars().1)
        {
            flush(&mut word, &mut blocks);
            blocks.push(Block {
                text: chars[i + 1..i + 1 + len].iter().collect(),
                bracket: Some(b),
            });
            i += len + 2;
            continue;
        }
        word.push(c);
        i += 1;
    }
    flush(&mut word, &mut blocks);
    blocks
}

/// ブロックを区切り記号でつなぐ。中身の空なブロックは除く。
pub fn join(blocks: &[Block], sep: Separator) -> String {
    blocks
        .iter()
        .filter(|b| !b.text.is_empty())
        .map(Block::render)
        .collect::<Vec<_>>()
        .join(sep.as_str())
}

/// ワイルドカードの記号（表示用）。編集では半角の `*` も同じに扱う。
pub const WILDCARD: char = '＊';

fn is_wildcard(c: char) -> bool {
    c == WILDCARD || c == '*'
}

/// 括弧の指定。複数の名前で括弧が違うときは「そのまま」を選べる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BracketChoice {
    /// それぞれの名前の括弧を残す。
    Keep,
    Set(Option<Bracket>),
}

/// 同じ位置のブロックをまとめた列。`prefix ＊ suffix` の型で表す（全て同じなら ＊ は無い）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub prefix: String,
    pub suffix: String,
    pub wildcard: bool,
    pub bracket: BracketChoice,
}

impl Column {
    /// 表示する型（`報告書＊` 等）。
    pub fn pattern(&self) -> String {
        if self.wildcard {
            format!("{}{WILDCARD}{}", self.prefix, self.suffix)
        } else {
            self.prefix.clone()
        }
    }

    /// `text` の、この列の ＊ にあたる部分。
    fn variable<'a>(&self, text: &'a str) -> &'a str {
        if !self.wildcard {
            return "";
        }
        let start = self.prefix.len().min(text.len());
        let end = text.len().saturating_sub(self.suffix.len()).max(start);
        text.get(start..end).unwrap_or("")
    }
}

/// 複数の名前のブロックを、位置ごとの列にまとめる。
pub fn columns(names: &[Vec<Block>]) -> Vec<Column> {
    let width = names.iter().map(Vec::len).max().unwrap_or(0);
    (0..width)
        .map(|c| {
            let present: Vec<&Block> = names.iter().filter_map(|n| n.get(c)).collect();
            let texts: Vec<&str> = present.iter().map(|b| b.text.as_str()).collect();
            let first = texts.first().copied().unwrap_or("");
            let same = texts.iter().all(|t| *t == first);
            let brackets: Vec<Option<Bracket>> = present.iter().map(|b| b.bracket).collect();
            let bracket = if brackets.iter().all(|b| *b == brackets[0]) {
                BracketChoice::Set(brackets[0])
            } else {
                BracketChoice::Keep
            };
            if same {
                return Column {
                    prefix: first.to_owned(),
                    suffix: String::new(),
                    wildcard: false,
                    bracket,
                };
            }
            let prefix = common_prefix(&texts);
            // 前の共通部分と重ならないよう、残りの部分から後ろの共通部分を求める
            let rests: Vec<&str> = texts.iter().map(|t| &t[prefix.len()..]).collect();
            let suffix = common_suffix(&rests);
            Column {
                prefix,
                suffix,
                wildcard: true,
                bracket,
            }
        })
        .collect()
}

/// 全ての文字列に共通する前の部分。文字単位で比べる（バイト位置で切ると、日本語などの複数バイトの文字の
/// 途中で切れて panic する）。
fn common_prefix(texts: &[&str]) -> String {
    let Some(first) = texts.first() else {
        return String::new();
    };
    let mut iters: Vec<_> = texts[1..].iter().map(|t| t.chars()).collect();
    first
        .chars()
        .take_while(|c| iters.iter_mut().all(|it| it.next() == Some(*c)))
        .collect()
}

/// 全ての文字列に共通する後ろの部分（文字単位で比べる）。
fn common_suffix(texts: &[&str]) -> String {
    let Some(first) = texts.first() else {
        return String::new();
    };
    let mut iters: Vec<_> = texts[1..].iter().map(|t| t.chars().rev()).collect();
    let mut out: Vec<char> = first
        .chars()
        .rev()
        .take_while(|c| iters.iter_mut().all(|it| it.next() == Some(*c)))
        .collect();
    out.reverse();
    out.into_iter().collect()
}

/// 編集後のブロック1つ。`origins` は元の列（新しく足したブロックなら空。融合したブロックは複数。R-129）。
/// 型の ＊ は、＊ を持つ元の列の ＊ にあたる部分に、前から順に置き換わる（余った ＊ は最後の物）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub origins: Vec<usize>,
    /// 編集後の型。＊ はそれぞれの名前の、元の列の ＊ にあたる部分に置き換わる。
    pub pattern: String,
    pub bracket: BracketChoice,
}

/// 編集をそれぞれの名前に当てはめ、新しい名前を返す。
pub fn apply(names: &[Vec<Block>], cols: &[Column], edits: &[Edit], sep: Separator) -> Vec<String> {
    names
        .iter()
        .map(|blocks| {
            let out: Vec<Block> = edits
                .iter()
                .filter_map(|e| {
                    // 元の列のブロックがこの名前に1つも無ければ、そのブロックは作らない
                    let present: Vec<&Block> =
                        e.origins.iter().filter_map(|c| blocks.get(*c)).collect();
                    if !e.origins.is_empty() && present.is_empty() {
                        return None;
                    }
                    let own_bracket = present.first().and_then(|b| b.bracket);
                    let variables: Vec<&str> = e
                        .origins
                        .iter()
                        .filter(|c| cols.get(**c).is_some_and(|col| col.wildcard))
                        .map(|c| {
                            blocks
                                .get(*c)
                                .zip(cols.get(*c))
                                .map_or("", |(b, col)| col.variable(&b.text))
                        })
                        .collect();
                    let mut k = 0;
                    let text: String = e
                        .pattern
                        .chars()
                        .map(|ch| {
                            if is_wildcard(ch) {
                                let v = variables
                                    .get(k.min(variables.len().saturating_sub(1)))
                                    .copied()
                                    .unwrap_or("");
                                k += 1;
                                v.to_owned()
                            } else {
                                ch.to_string()
                            }
                        })
                        .collect();
                    let bracket = match e.bracket {
                        BracketChoice::Keep => own_bracket,
                        BracketChoice::Set(b) => b,
                    };
                    Some(Block { text, bracket })
                })
                .collect();
            join(&out, sep)
        })
        .collect()
}

/// 2つのブロックを1つにした型（R-129・R-131）。括弧は文字としてそのまま残し、区切り記号は入れない。
/// 括弧が名前ごとに違う（「元のまま」）ブロックは文字にできないので `None`。
pub fn fuse(left: (&str, BracketChoice), right: (&str, BracketChoice)) -> Option<String> {
    let render = |(text, bracket): (&str, BracketChoice)| match bracket {
        BracketChoice::Set(Some(b)) => {
            let (open, close) = b.chars();
            Some(format!("{open}{text}{close}"))
        }
        BracketChoice::Set(None) => Some(text.to_owned()),
        BracketChoice::Keep => None,
    };
    Some(render(left)? + &render(right)?)
}

/// 列をそのままの編集にする（編集画面の初期状態）。
pub fn initial_edits(cols: &[Column]) -> Vec<Edit> {
    cols.iter()
        .enumerate()
        .map(|(i, c)| Edit {
            origins: vec![i],
            pattern: c.pattern(),
            bracket: c.bracket,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(blocks: &[Block]) -> Vec<String> {
        blocks.iter().map(Block::render).collect()
    }

    #[test]
    fn splits_by_delimiters_and_brackets() {
        let b = split("confidential 令和8年_報告書1@営業2課(ドラフト)");
        assert_eq!(
            texts(&b),
            [
                "confidential",
                "令和8年",
                "報告書1",
                "営業2課",
                "(ドラフト)"
            ]
        );
        assert_eq!(b[4].text, "ドラフト");
        assert_eq!(b[4].bracket, Some(Bracket::Paren));
        // 閉じていない括弧は普通の文字
        assert_eq!(texts(&split("a(b c")), ["a(b", "c"]);
        assert_eq!(texts(&split("【案】報告　書")), ["【案】", "報告", "書"]);
        assert!(split("").is_empty());
    }

    #[test]
    fn single_name_edit() {
        // R-062 の例: 並べ替え・編集・前後に追加
        let names = vec![split("confidential 令和8年_報告書1@営業2課(ドラフト)")];
        let cols = columns(&names);
        let e = |source: Option<usize>, pattern: &str, bracket| Edit {
            origins: source.into_iter().collect(),
            pattern: pattern.to_owned(),
            bracket,
        };
        let keep = BracketChoice::Set(None);
        let edits = vec![
            e(None, "", keep),
            e(Some(0), "取扱注意", keep),
            e(Some(1), "2026年", keep),
            e(Some(3), "営業2課", keep),
            e(Some(2), "報告書1", keep),
            e(
                Some(4),
                "ドラフト",
                BracketChoice::Set(Some(Bracket::Paren)),
            ),
            e(None, "確認済", keep),
        ];
        assert_eq!(
            apply(&names, &cols, &edits, Separator::Space),
            ["取扱注意 2026年 営業2課 報告書1 (ドラフト) 確認済"]
        );
        // 何も変えなければ区切り記号だけが揃う
        assert_eq!(
            apply(&names, &cols, &initial_edits(&cols), Separator::Underscore),
            ["confidential_令和8年_報告書1_営業2課_(ドラフト)"]
        );
    }

    #[test]
    fn wildcards_for_many_names() {
        // R-064 の例
        let names: Vec<Vec<Block>> = [
            "confidential 令和8年_報告書1@営業2課(ドラフト)",
            "confidential 令和8年_報告書2@営業2課(ドラフト)",
            "Confidential 令和8年 報告書 経理 【ドラフト】",
        ]
        .iter()
        .map(|n| split(n))
        .collect();
        let cols = columns(&names);
        let patterns: Vec<String> = cols.iter().map(Column::pattern).collect();
        assert_eq!(
            patterns,
            ["＊onfidential", "令和8年", "報告書＊", "＊", "ドラフト"]
        );
        assert_eq!(cols[4].bracket, BracketChoice::Keep);
        let mut edits = initial_edits(&cols);
        edits[0].pattern.clear();
        edits[2].pattern = "レポート＊".to_owned();
        edits[4].bracket = BracketChoice::Set(None);
        assert_eq!(
            apply(&names, &cols, &edits, Separator::Underscore),
            [
                "令和8年_レポート1_営業2課_ドラフト",
                "令和8年_レポート2_営業2課_ドラフト",
                "令和8年_レポート_経理_ドラフト",
            ]
        );
        // 括弧を「そのまま」にすれば、それぞれの括弧が残る
        edits[4].bracket = BracketChoice::Keep;
        let out = apply(&names, &cols, &edits, Separator::Space);
        assert_eq!(out[0], "令和8年 レポート1 営業2課 (ドラフト)");
        assert_eq!(out[2], "令和8年 レポート 経理 【ドラフト】");
    }

    #[test]
    fn corner_brackets_are_not_blocks() {
        // 「」はブロックとみなさない（R-130）
        assert_eq!(texts(&split("題名「春」_2026")), ["題名「春」", "2026"]);
    }

    #[test]
    fn fused_blocks_keep_each_wildcard() {
        // 融合したブロックは、元の列それぞれの ＊ を前から順に引き継ぐ（R-129）
        let names = vec![split("a1_b1"), split("a2_b2")];
        let cols = columns(&names);
        let pattern = fuse(
            (&cols[0].pattern(), cols[0].bracket),
            (&cols[1].pattern(), cols[1].bracket),
        )
        .unwrap();
        assert_eq!(pattern, "a＊b＊");
        let edits = vec![Edit {
            origins: vec![0, 1],
            pattern,
            bracket: BracketChoice::Set(None),
        }];
        assert_eq!(
            apply(&names, &cols, &edits, Separator::Space),
            ["a1b1", "a2b2"]
        );
        // 括弧は文字として残る（非ブロック化。R-131）
        assert_eq!(
            fuse(
                ("報告書", BracketChoice::Set(None)),
                ("2024", BracketChoice::Set(Some(Bracket::Paren)))
            ),
            Some("報告書(2024)".to_owned())
        );
        assert_eq!(
            fuse(("a", BracketChoice::Keep), ("b", BracketChoice::Set(None))),
            None
        );
    }

    #[test]
    fn prefix_and_suffix_do_not_overlap() {
        let names = vec![split("ab"), split("abab")];
        let cols = columns(&names);
        assert_eq!(cols[0].pattern(), "ab＊");
        let mut edits = initial_edits(&cols);
        edits[0].pattern = "x*".to_owned();
        assert_eq!(apply(&names, &cols, &edits, Separator::Space), ["x", "xab"]);
    }

    #[test]
    fn missing_blocks_are_skipped() {
        let names = vec![split("a b c"), split("a b")];
        let cols = columns(&names);
        assert_eq!(cols[2].pattern(), "c");
        let edits = initial_edits(&cols);
        assert_eq!(
            apply(&names, &cols, &edits, Separator::Space),
            ["a b c", "a b"]
        );
    }

    #[test]
    fn guess_separator() {
        assert_eq!(Separator::guess(["a_b_c d"]), Separator::Underscore);
        assert_eq!(Separator::guess(["a b", "c"]), Separator::Space);
    }

    #[test]
    fn mixed_scripts_do_not_split_characters() {
        // 同じ位置のブロックに英字と日本語が並ぶと、以前はバイト位置で切って panic していた（v1.2.0 の不具合）
        let names: Vec<Vec<Block>> = ["20221116_Watanabe Yuko_1", "20221214_PSC提示スライド"]
            .iter()
            .map(|n| split(n))
            .collect();
        let cols = columns(&names);
        assert_eq!(cols[0].pattern(), "20221＊");
        assert_eq!(cols[1].pattern(), "＊");
        let edits = initial_edits(&cols);
        assert_eq!(
            apply(&names, &cols, &edits, Separator::Underscore),
            ["20221116_Watanabe_Yuko_1", "20221214_PSC提示スライド"]
        );
        // 共通の前後が日本語でも、文字の途中で切らない
        assert_eq!(common_prefix(&["報告書1", "報告書2", "報告"]), "報告");
        assert_eq!(common_suffix(&["第1課", "第2課", "経理課"]), "課");
        assert_eq!(common_suffix(&["a", "提示"]), "");
        assert_eq!(common_prefix(&["e", "é"]), "");
    }
}
