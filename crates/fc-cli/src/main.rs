//! `fc`: fc-core を操作するコマンドラインツール。

use std::process::ExitCode;

use fc_core::TaggedName;
use fc_core::tag::{NoVocabulary, kind_of};

const USAGE: &str = "使い方: fc parse [--dir] <名前>...";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((cmd, rest)) if cmd == "parse" => parse(rest),
        Some((cmd, _)) if cmd == "--version" => {
            println!("fc {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// 名前を解釈して「元の名前・タグ・拡張子」を表示する（S1 の確認用）。
fn parse(args: &[String]) -> ExitCode {
    let is_dir = args.first().is_some_and(|a| a == "--dir");
    let names = if is_dir { &args[1..] } else { args };
    if names.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    for name in names {
        println!("{name}");
        let Some(parsed) = TaggedName::parse(name, is_dir) else {
            println!("  タグ付け対象外（ドットファイル等）");
            continue;
        };
        println!("  元の名前: {}", parsed.base);
        println!(
            "  拡張子:   {}",
            if parsed.ext.is_empty() {
                "（なし）"
            } else {
                parsed.ext
            }
        );
        for tag in &parsed.tags {
            let year = tag
                .year()
                .map(|y| format!("（西暦 {y} 年）"))
                .unwrap_or_default();
            println!(
                "  タグ:     {tag} [{:?}]{year}",
                kind_of(tag, &NoVocabulary)
            );
        }
    }
    ExitCode::SUCCESS
}
