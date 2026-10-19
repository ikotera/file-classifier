//! `fc`: fc-core を操作するコマンドラインツール。
//!
//! 変更を伴うコマンドは、計画（変更前 → 変更後）を表示して確認してから実行する。
//! 確認は設定 `confirm = false` か `--yes` で省ける。

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use fc_core::TaggedName;
use fc_core::autotag;
use fc_core::config::{Config, DataDir};
use fc_core::exec::{self, Outcome};
use fc_core::journal::Journal;
use fc_core::plan::{Plan, Planner, Request};
use fc_core::tag::{TagName, kind_of};
use fc_core::validate::Severity;
use fc_core::vocab::Vocabulary;

#[derive(Parser)]
#[command(
    name = "fc",
    version,
    about = "ファイル名のタグを操作する（file-classifier）"
)]
struct Cli {
    /// 確認せずに実行する
    #[arg(short, long, global = true)]
    yes: bool,
    /// 計画を表示するだけで実行しない
    #[arg(short = 'n', long, global = true)]
    dry_run: bool,
    /// 1回に実行するリネームの上限（設定 batch_size より優先）
    #[arg(long, global = true)]
    limit: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 名前を解釈して元の名前・タグ・拡張子を表示する
    Parse {
        /// フォルダ名として解釈する（拡張子を持たない）
        #[arg(long)]
        dir: bool,
        names: Vec<String>,
    },
    /// タグを付ける（タグはカンマ区切り。語彙の別名も使える）
    Add {
        tags: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// タグを外す
    Rm {
        tags: String,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// タグと拡張子を除いた元の名前を変える
    Rename { path: PathBuf, base: String },
    /// フォルダへ移動する（移動先の自動タグも付ける）
    Mv {
        dest: PathBuf,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// フォルダの自動タグを操作する
    Auto {
        #[command(subcommand)]
        action: AutoAction,
    },
    /// 操作を取り消す（省略時は最後の操作）
    Undo { op: Option<String> },
    /// 操作で失敗した件を再試行する（省略時は最後に失敗があった操作）
    Retry { op: Option<String> },
    /// 名前で検索する（`#タグ` でタグの条件。範囲は指定フォルダの下、省略時は現在のフォルダ）
    Search { query: String, dir: Option<PathBuf> },
    /// タグの索引を作り直す（引数なしでホーム・iCloud Drive・登録した場所を走査）、または引く
    Index {
        /// 指定したタグの項目を索引から一覧する（作り直しはしない）
        #[arg(long)]
        find: Option<String>,
        /// 走査する場所（省略時は既定の起点）
        roots: Vec<PathBuf>,
    },
    /// 操作の記録を表示する
    Log {
        /// 表示する件数
        #[arg(short = 'c', long, default_value_t = 20)]
        count: usize,
    },
}

#[derive(Subcommand)]
enum AutoAction {
    /// 自動タグのフォルダ（名前{tg}）のタグを中の項目に付ける（既定は直下のファイル）
    Apply {
        dir: PathBuf,
        /// 継承させる範囲
        #[arg(short, long, value_enum, default_value_t = Scope::Files)]
        scope: Scope,
    },
    /// オンかどうかと、中のファイルに付くタグを表示する
    Status { dir: PathBuf },
}

/// タグを継承させる範囲（R-043〜R-046）。
#[derive(Clone, Copy, clap::ValueEnum)]
enum Scope {
    /// 直下のファイル
    Files,
    /// 1階層下のサブフォルダ
    Subfolders,
    /// 全階層のサブフォルダ
    AllSubfolders,
    /// 全階層のサブフォルダとファイル
    All,
}

impl Scope {
    fn to_core(self) -> autotag::InheritScope {
        match self {
            Self::Files => autotag::InheritScope::Files,
            Self::Subfolders => autotag::InheritScope::Subfolders,
            Self::AllSubfolders => autotag::InheritScope::AllSubfolders,
            Self::All => autotag::InheritScope::Everything,
        }
    }
}

/// 設定・語彙・ジャーナルをまとめたもの。
struct Env {
    data: DataDir,
    config: Config,
    vocab: Vocabulary,
    journal: Journal,
}

impl Env {
    fn load() -> Result<Self, String> {
        let data = DataDir::locate().ok_or("HOME が設定されていません")?;
        let config = data.load_config().map_err(|e| e.to_string())?;
        let vocab = data.load_vocabulary().map_err(|e| e.to_string())?;
        let journal = Journal::new(data.journal_file());
        Ok(Self {
            data,
            config,
            vocab,
            journal,
        })
    }

    fn planner(&self) -> Planner<'_> {
        Planner::new(&self.config, &self.vocab, self.data.path())
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("エラー: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<ExitCode, String> {
    if let Command::Parse { dir, names } = &cli.command {
        parse(names, *dir);
        return Ok(ExitCode::SUCCESS);
    }
    let env = Env::load()?;
    let request = match &cli.command {
        Command::Parse { .. } => unreachable!("処理済み"),
        Command::Add { tags, paths } => {
            let tags = parse_tags(tags, &env.vocab)?;
            Request::AddTags {
                targets: absolute_all(paths)?,
                tags,
            }
        }
        Command::Rm { tags, paths } => Request::RemoveTags {
            targets: absolute_all(paths)?,
            tags: parse_tags(tags, &env.vocab)?,
        },
        Command::Rename { path, base } => Request::Rename {
            target: absolute(path)?,
            base: base.clone(),
        },
        Command::Mv { dest, paths } => Request::Move {
            targets: absolute_all(paths)?,
            dest: absolute(dest)?,
        },
        Command::Auto { action } => match action {
            AutoAction::Apply { dir, scope } => Request::ApplyAutoTags {
                dirs: vec![absolute(dir)?],
                scope: scope.to_core(),
            },
            AutoAction::Status { dir } => {
                let dir = absolute(dir)?;
                let tags = autotag::auto_tags_of(&dir);
                if tags.is_empty() {
                    println!(
                        "{}: 自動タグのフォルダではありません（タグの付いたフォルダが対象）",
                        dir.display()
                    );
                } else {
                    let list: Vec<&str> = tags.iter().map(|t| t.as_str()).collect();
                    println!(
                        "{}: 自動タグのフォルダ（直下のファイルに {} を付ける）",
                        dir.display(),
                        list.join(", ")
                    );
                }
                return Ok(ExitCode::SUCCESS);
            }
        },
        Command::Undo { op } => {
            let (plan, _) =
                exec::plan_undo(&env.journal, op.as_deref()).map_err(|e| e.to_string())?;
            if !preview_and_confirm(cli, &env, &plan)? {
                return Ok(ExitCode::SUCCESS);
            }
            let (_, outcome) =
                exec::undo(&env.journal, op.as_deref()).map_err(|e| e.to_string())?;
            return Ok(report(&outcome));
        }
        Command::Retry { op } => {
            let (plan, _) =
                exec::plan_retry(&env.journal, op.as_deref()).map_err(|e| e.to_string())?;
            if !preview_and_confirm(cli, &env, &plan)? {
                return Ok(ExitCode::SUCCESS);
            }
            let limit = cli.limit.or(env.config.batch_size);
            let (_, outcome) =
                exec::retry(&env.journal, op.as_deref(), limit).map_err(|e| e.to_string())?;
            return Ok(report(&outcome));
        }
        Command::Search { query, dir } => {
            let query = fc_core::search::Query::parse(query)?;
            let root = absolute(dir.as_deref().unwrap_or(Path::new(".")))?;
            let mut ex = fc_core::exclude::Exclusions::new(
                env.config.exclude.clone(),
                env.data.path().to_owned(),
            );
            let started = std::time::Instant::now();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let result = fc_core::search::search(&root, &query, &mut ex, &cancel, 5000);
            for e in &result.entries {
                println!("{}", shown(&e.path));
            }
            let more = if result.truncated {
                "（上限で打ち切り）"
            } else {
                ""
            };
            eprintln!(
                "{} 件{more}、{} フォルダを {:.0?} で検索",
                result.entries.len(),
                result.dirs_scanned,
                started.elapsed()
            );
            return Ok(ExitCode::SUCCESS);
        }
        Command::Index { find, roots } => {
            return index_command(&env, find.as_deref(), roots);
        }
        Command::Log { count } => {
            log(&env.journal, *count)?;
            return Ok(ExitCode::SUCCESS);
        }
    };

    let plan = env.planner().plan(&request);
    if !preview_and_confirm(cli, &env, &plan)? {
        return Ok(ExitCode::SUCCESS);
    }
    let limit = cli.limit.or(env.config.batch_size);
    let outcome = exec::execute(&plan, &env.journal, limit).map_err(|e| e.to_string())?;
    Ok(report(&outcome))
}

/// 計画を表示し、実行してよいかを返す。
fn preview_and_confirm(cli: &Cli, env: &Env, plan: &Plan) -> Result<bool, String> {
    print_plan(plan);
    let ready = plan.ready_count();
    if ready == 0 || cli.dry_run {
        return Ok(false);
    }
    if !env.config.confirm || cli.yes {
        return Ok(true);
    }
    print!("{ready} 件を実行しますか？ [y/N] ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

fn print_plan(plan: &Plan) {
    println!("{}", plan.description);
    for item in &plan.items {
        let mark = if item.is_ready() { "  " } else { "× " };
        println!(
            "{mark}{} → {}",
            shown(&item.from),
            display_to(&item.from, &item.to)
        );
        if let Some(reason) = &item.skip {
            println!("      理由: {reason}");
        }
        for issue in &item.issues {
            let label = match issue.severity {
                Severity::Error => "エラー",
                Severity::Warning => "警告",
            };
            println!("      {label}: {}", issue.problem);
        }
    }
    println!(
        "実行可能 {} 件、スキップ {} 件、変更不要 {} 件",
        plan.ready_count(),
        plan.items.len() - plan.ready_count(),
        plan.unchanged
    );
}

/// 同じフォルダ内のリネームなら名前だけを表示する。
fn display_to(from: &Path, to: &Path) -> String {
    match (from.parent(), to.parent(), to.file_name()) {
        (Some(a), Some(b), Some(name)) if a == b => name.to_string_lossy().into_owned(),
        _ => shown(to),
    }
}

/// 現在のフォルダの下なら相対パスで表示する。
fn shown(path: &Path) -> String {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(|p| p.display().to_string()))
        .unwrap_or_else(|| path.display().to_string())
}

fn report(outcome: &Outcome) -> ExitCode {
    for (item, err) in &outcome.failed {
        eprintln!("失敗: {} → {}: {err}", shown(&item.from), shown(&item.to));
    }
    print!(
        "完了 {} 件、失敗 {} 件",
        outcome.done.len(),
        outcome.failed.len()
    );
    if outcome.remaining > 0 {
        print!(
            "、未実行 {} 件（同じコマンドを再実行すると続きを実行します）",
            outcome.remaining
        );
    }
    println!();
    if let Some(id) = &outcome.op_id {
        println!("操作 ID: {id}（取り消し: fc undo {id}）");
    }
    if outcome.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn log(journal: &Journal, count: usize) -> Result<(), String> {
    let ops = journal.ops().map_err(|e| e.to_string())?;
    for op in ops.iter().rev().take(count) {
        let undone = ops.iter().any(|o| o.undo_of.as_deref() == Some(&op.id));
        let mark = if undone {
            "（取り消し済み）"
        } else {
            ""
        };
        println!(
            "{}  成功 {:>4}  失敗 {:>3}  {}{mark}",
            op.id,
            op.succeeded.len(),
            op.failed.len(),
            op.description
        );
    }
    Ok(())
}

/// `fc index`: 索引を作り直すか、タグで引く。
fn index_command(env: &Env, find: Option<&str>, roots: &[PathBuf]) -> Result<ExitCode, String> {
    use fc_core::index::{self, ScanProgress, TagIndex};
    let path = env.data.index_file();
    let mut idx = TagIndex::load(&path);
    if let Some(tag) = find {
        let tag = TagName::new(tag).map_err(|e| e.to_string())?;
        let started = std::time::Instant::now();
        let hits = idx.find(&tag, &[]);
        for (p, _) in &hits {
            println!("{}", p.display());
        }
        eprintln!(
            "{} 件（索引 {} 件から {:.1?}）",
            hits.len(),
            idx.len(),
            started.elapsed()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let (roots, skip) = if roots.is_empty() {
        index::default_roots(&[])
    } else {
        (absolute_all(roots)?, Vec::new())
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for root in roots {
        let started = std::time::Instant::now();
        let progress = ScanProgress::default();
        let mut ex = fc_core::exclude::Exclusions::new(
            env.config.exclude.clone(),
            env.data.path().to_owned(),
        );
        if let Some(found) = index::scan(&root, &mut ex, &skip, &cancel, &progress) {
            let n = found.len();
            idx.replace_root(&root, found, fc_core::journal::now_secs());
            eprintln!(
                "{}: {} フォルダを走査、タグ付き {} 件、{:.1?}",
                root.display(),
                progress.dirs.load(std::sync::atomic::Ordering::Relaxed),
                n,
                started.elapsed()
            );
        }
    }
    idx.save(&path).map_err(|e| e.to_string())?;
    eprintln!("索引: {} 件 → {}", idx.len(), path.display());
    Ok(ExitCode::SUCCESS)
}

/// カンマ区切りのタグを解決する。語彙の別名も受け付ける。
fn parse_tags(input: &str, vocab: &Vocabulary) -> Result<Vec<TagName>, String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            vocab.resolve_input(s).ok_or_else(|| match TagName::new(s) {
                Err(e) => format!("タグ {s:?}: {e}"),
                Ok(_) => unreachable!("規則に合う名前は resolve_input で解決される"),
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(|tags| {
            if tags.is_empty() {
                Err("タグを指定してください".into())
            } else {
                Ok(tags)
            }
        })
}

/// 見えているパスを保つため、シンボリックリンクは解決せず絶対パスにだけする。
fn absolute(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn absolute_all(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    paths.iter().map(|p| absolute(p)).collect()
}

/// 名前を解釈して表示する（S1 の確認用）。
fn parse(names: &[String], is_dir: bool) {
    let vocab = DataDir::locate()
        .and_then(|d| d.load_vocabulary().ok())
        .unwrap_or_default();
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
            let label = vocab
                .get(tag)
                .and_then(|i| i.label.clone())
                .map(|l| format!("「{l}」"))
                .unwrap_or_default();
            println!("  タグ:     {tag} [{:?}]{label}{year}", kind_of(tag));
        }
    }
}
