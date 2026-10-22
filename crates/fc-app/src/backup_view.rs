//! バックアップの定期実行と設定画面（R-114）、エラーの記録の表示（R-112）。
//!
//! - 設定画面の「バックアップ」で、元のフォルダ・先のフォルダ（名前に {bu} タグ）・間隔を組にして、
//!   いくつでも登録できる。登録は `ui-state.toml` の `[[backups]]`。
//! - アプリを開いている間、1分ごとに時期の来た物を1つずつ行う（起動の少し後に最初に調べる）。
//!   写し方は [`fc_core::backup`]。元で消えた物は、先でゴミ箱（ネットワークドライブではゴミ箱フォルダ）へ移す。
//! - 進み具合はステータスバーの右に出し、「中止」で止められる。失敗はエラーの記録に残す。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fc_core::backup;
use fc_core::errlog::LogEntry;
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;
use crate::ui_state::{BACKUP_INTERVALS, BackupJob};
use crate::workspace::Workspace;

/// 最初に時期を調べるまでの待ち時間と、その後の間隔。
const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// 「エラー」のタブに出す件数の上限。
const MAX_ERRORS_SHOWN: usize = 500;

/// 実行中のバックアップ。
pub(crate) struct BackupRun {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub cancel: Arc<AtomicBool>,
    /// ステータスバーに出す説明。
    pub status: Arc<Mutex<String>>,
}

/// 設定画面のバックアップの追加欄。
pub(crate) struct BackupForm {
    source: Entity<TextInput>,
    dest: Entity<TextInput>,
    interval: u32,
    error: Option<String>,
}

impl Workspace {
    pub(crate) fn new_backup_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BackupForm {
        let current = self.current.display().to_string();
        let source = self.backup_input(
            "元のフォルダ（例: /Users/me/Documents）",
            &current,
            window,
            cx,
        );
        let dest = self.backup_input(
            "先のフォルダ（例: /Volumes/8TB/Documents{bu}）",
            "",
            window,
            cx,
        );
        BackupForm {
            source,
            dest,
            interval: 24,
            error: None,
        }
    }

    fn backup_input(
        &mut self,
        placeholder: &'static str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let theme = Theme::for_appearance(window.appearance());
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.colors = (
                theme.fg,
                theme.fg_muted,
                theme.selection,
                theme.selection.opacity(0.35),
            );
            input.set_content(text, text.len()..text.len(), cx);
            input
        });
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.add_backup(cx),
                TextInputEvent::Cancel => this.close_dialog(window, cx),
                TextInputEvent::Changed | TextInputEvent::Vertical { .. } => {}
            },
        )
        .detach();
        input
    }

    fn backup_form_mut(&mut self) -> Option<&mut BackupForm> {
        self.settings_state_mut().map(|s| &mut s.backup)
    }

    /// 追加欄の内容でバックアップを登録する。
    fn add_backup(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.backup_form_mut() else {
            return;
        };
        let source = PathBuf::from(form.source.read(cx).content().trim());
        let dest = PathBuf::from(form.dest.read(cx).content().trim());
        let interval = form.interval;
        let duplicate = self
            .ui
            .backups
            .iter()
            .any(|b| b.source == source && b.dest == dest);
        let check = if duplicate {
            Err("同じ元と先の組は登録済みです".to_owned())
        } else {
            backup::validate(&source, &dest)
        };
        let Some(form) = self.backup_form_mut() else {
            return;
        };
        if let Err(e) = check {
            form.error = Some(e);
            return cx.notify();
        }
        form.error = None;
        form.dest.update(cx, |i, cx| i.set_content("", 0..0, cx));
        self.ui.backups.push(BackupJob {
            source,
            dest,
            interval_hours: interval,
            enabled: true,
            last_run: None,
            last_result: None,
        });
        self.save_ui();
        cx.notify();
    }

    fn set_form_interval(&mut self, hours: u32, cx: &mut Context<Self>) {
        if let Some(form) = self.backup_form_mut() {
            form.interval = hours;
            cx.notify();
        }
    }

    fn update_backup(&mut self, ix: usize, f: impl FnOnce(&mut BackupJob), cx: &mut Context<Self>) {
        if let Some(job) = self.ui.backups.get_mut(ix) {
            f(job);
            self.save_ui();
            cx.notify();
        }
    }

    // ---- 定期実行 ----

    /// 1分ごとに時期の来たバックアップを調べる。
    pub(crate) fn start_backup_scheduler(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = FIRST_CHECK;
            loop {
                cx.background_executor().timer(wait).await;
                wait = CHECK_EVERY;
                let alive = this
                    .update(cx, |this, cx| {
                        let now = fc_core::journal::now_secs();
                        if this.backup.is_none()
                            // 先のディスクがつながっていない物は、記録も残さずに飛ばす（つながったら行う）
                            && let Some(ix) = this.ui.backups.iter().position(|b| {
                                b.is_due(now) && b.dest.parent().is_some_and(|p| p.is_dir())
                            })
                        {
                            this.run_backup(ix, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// バックアップを1つ行う（バックグラウンド）。
    pub(crate) fn run_backup(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(job) = self.ui.backups.get(ix).cloned() else {
            return;
        };
        if self.backup.is_some() {
            return self.set_message("ほかのバックアップを実行中です", true, cx);
        }
        let label = job.source.file_name().map_or_else(
            || job.source.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let run = BackupRun {
            source: job.source.clone(),
            dest: job.dest.clone(),
            cancel: Arc::default(),
            status: Arc::new(Mutex::new(format!("バックアップ（{label}）: 準備中…"))),
        };
        let (cancel, status) = (run.cancel.clone(), run.status.clone());
        self.backup = Some(run);
        cx.notify();
        let trash_folder = self.config.network_trash.clone();
        // 進み具合を描き直す
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let running = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.backup.is_some()
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (source, dest) = (job.source.clone(), job.dest.clone());
            let report = cx
                .background_executor()
                .spawn(async move {
                    let mover = |p: &std::path::Path| fc_mac::trash::trash(p, &trash_folder);
                    // 先がボリュームのルートのときに、ゴミ箱フォルダ自体を消さない
                    let keep = vec![fc_mac::trash::mount_root(&dest).join(&trash_folder)];
                    let progress = |r: &backup::Report, path: &std::path::Path| {
                        if let Ok(mut s) = status.lock() {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            *s = format!(
                                "バックアップ（{label}）: {} 件目 {name}（新規 {}・上書き {}）",
                                r.scanned, r.copied, r.updated
                            );
                        }
                    };
                    backup::run(
                        &source,
                        &dest,
                        &backup::Options {
                            trash: &mover,
                            progress: Some(&progress),
                            cancel: Some(&cancel),
                            keep: &keep,
                        },
                    )
                })
                .await;
            this.update(cx, |this, cx| this.finish_backup(&job, report, cx))
                .ok();
        })
        .detach();
    }

    fn finish_backup(&mut self, job: &BackupJob, report: backup::Report, cx: &mut Context<Self>) {
        self.backup = None;
        let summary = report.summary();
        let now = fc_core::journal::now_secs();
        // 並べ替え・削除されていても、元と先の組で探して結果を残す
        if let Some(saved) = self
            .ui
            .backups
            .iter_mut()
            .find(|b| b.source == job.source && b.dest == job.dest)
        {
            // 中止したときは、次の時期を遅らせない
            if !report.cancelled {
                saved.last_run = Some(now);
            }
            saved.last_result = Some(summary.clone());
            self.save_ui();
        }
        self.log_errors(
            report
                .errors
                .iter()
                .map(|(path, e)| LogEntry::new("バックアップ", Some(path), e))
                .collect(),
        );
        let name = job
            .source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = format!("バックアップ（{name}）: {summary}");
        if report.errors.is_empty() {
            self.set_message(text, false, cx);
        } else {
            // 個々の失敗は記録済みなので、まとめの行は記録に足さない
            self.message = Some((format!("{text}。詳しくは設定の「エラー」"), true));
            self.message_link = report.errors.first().map(|(p, _)| p.clone());
            cx.notify();
        }
    }

    pub(crate) fn cancel_backup(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.backup {
            run.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// ステータスバーの右に出す、実行中のバックアップの説明と「中止」。
    pub(crate) fn render_backup_status(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let run = self.backup.as_ref()?;
        let text = if run.cancel.load(Ordering::Relaxed) {
            "バックアップを止めています…".to_owned()
        } else {
            run.status.lock().map(|s| s.clone()).unwrap_or_default()
        };
        let theme = *theme;
        Some(
            div()
                .flex_shrink()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .child(div().truncate().max_w(px(360.0)).child(text))
                .child(
                    div()
                        .id("cancel-backup")
                        .flex_shrink_0()
                        .px_2()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.button_bg)
                        .text_color(theme.fg)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .child("中止")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_backup(cx))),
                ),
        )
    }

    // ---- 設定画面 ----

    /// 設定画面の「バックアップ」のタブ。
    pub(crate) fn render_backup_settings(
        &self,
        form: &BackupForm,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
        let button = |id: (&'static str, usize), label: SharedString, primary: bool| {
            div()
                .id(id)
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(primary, |d| {
                    d.bg(theme.selection).text_color(theme.selection_fg)
                })
                .when(!primary, |d| {
                    d.border_1()
                        .border_color(theme.border)
                        .bg(theme.button_bg)
                        .hover(|s| s.bg(theme.hover))
                })
                .child(label)
        };
        let field = |input: &Entity<TextInput>| {
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .text_sm()
                .child(input.clone())
        };
        let intervals = |selected: u32,
                         id: &'static str,
                         row: Option<usize>,
                         cx: &mut Context<Self>| {
            let mut d = div().flex().flex_wrap().gap_1();
            for (k, (hours, label)) in BACKUP_INTERVALS.iter().enumerate() {
                let hours = *hours;
                d = d.child(
                    button(
                        (id, row.unwrap_or(0) * 16 + k),
                        (*label).into(),
                        selected == hours,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match row {
                        Some(ix) => this.update_backup(ix, |b| b.interval_hours = hours, cx),
                        None => this.set_form_interval(hours, cx),
                    })),
                );
            }
            d
        };

        let mut list = div().flex().flex_col().gap_2();
        if self.ui.backups.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child("登録したバックアップはまだありません"),
            );
        }
        for (ix, job) in self.ui.backups.iter().enumerate() {
            let running = self
                .backup
                .as_ref()
                .is_some_and(|r| r.source == job.source && r.dest == job.dest);
            let last = job.last_run.map_or_else(
                || "まだ行っていません".to_owned(),
                |t| {
                    let time = std::time::UNIX_EPOCH + Duration::from_secs(t);
                    format!(
                        "最後: {}",
                        chrono::DateTime::<chrono::Local>::from(time).format("%Y/%m/%d %H:%M")
                    )
                },
            );
            let dest_ok = job.dest.is_dir();
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .child(div().text_sm().truncate().child(format!(
                        "{} → {}",
                        job.source.display(),
                        job.dest.display()
                    )))
                    .child(intervals(
                        job.interval_hours,
                        "backup-interval",
                        Some(ix),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                crate::dialog::checkbox(
                                    ("backup-enabled", ix),
                                    "定期的に行う",
                                    job.enabled,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.update_backup(ix, |b| b.enabled = !b.enabled, cx)
                                    },
                                )),
                            )
                            .child(div().flex_1())
                            .child(
                                button(
                                    ("backup-run", ix),
                                    if running { "実行中…" } else { "今すぐ" }.into(),
                                    false,
                                )
                                .when(!running, |d| {
                                    d.on_click(
                                        cx.listener(move |this, _, _, cx| this.run_backup(ix, cx)),
                                    )
                                }),
                            )
                            .child(
                                button(("backup-remove", ix), "削除".into(), false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if ix < this.ui.backups.len() {
                                            this.ui.backups.remove(ix);
                                            this.save_ui();
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ),
                    )
                    .child(div().text_xs().text_color(theme.fg_muted).child(format!(
                            "{last}{}{}",
                            job.last_result
                                .as_deref()
                                .map(|r| format!("（{r}）"))
                                .unwrap_or_default(),
                            if dest_ok {
                                ""
                            } else {
                                "。先のフォルダが今はありません（ディスクが外れている？）"
                            }
                        ))),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(theme.fg_muted).child(
                "元のフォルダを、名前に {bu} タグの付いたフォルダへ一方向に写します（同期ではありません）。元で消した項目は、先でゴミ箱へ移します。アプリを開いている間に行います",
            ))
            .child(list)
            .child(div().h(px(1.0)).bg(theme.border))
            .child(div().text_sm().child("追加"))
            .child(div().flex().items_center().gap_2().child(div().w(px(24.0)).text_xs().child("元")).child(field(&form.source)))
            .child(div().flex().items_center().gap_2().child(div().w(px(24.0)).text_xs().child("先")).child(field(&form.dest)))
            .child(intervals(form.interval, "backup-form-interval", None, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .when_some(form.error.clone(), |d, e| d.text_color(gpui::red()).child(e)),
                    )
                    .child(
                        button(("backup-add", 0), "追加（Enter）".into(), true)
                            .on_click(cx.listener(|this, _, _, cx| this.add_backup(cx))),
                    ),
            )
    }

    /// 「エラー」のタブを開いたときに記録を読む。
    pub(crate) fn load_errors(&mut self, cx: &mut Context<Self>) {
        let errors = self.errlog.recent(MAX_ERRORS_SHOWN);
        if let Some(state) = self.settings_state_mut() {
            state.errors = errors;
            cx.notify();
        }
    }

    /// 設定画面の「エラー」のタブ（新しい順）。
    pub(crate) fn render_error_log(
        &self,
        errors: &[LogEntry],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *theme;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .border_1()
                .border_color(theme.border)
                .bg(theme.button_bg)
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child(label)
        };
        let mut list = div().flex().flex_col().gap_1();
        if errors.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.fg_muted)
                    .child("エラーの記録はありません"),
            );
        }
        for (k, e) in errors.iter().enumerate() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme.bg)
                    .text_xs()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_color(theme.fg_muted)
                            .child(time_text(e.time))
                            .child(e.op.clone()),
                    )
                    .child(div().text_color(gpui::red()).child(e.message.clone()))
                    // 場所は青字で、クリックするとそのフォルダを開く（R-125）
                    .when(!e.path.is_empty(), |d| {
                        let path = PathBuf::from(&e.path);
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(crate::workspace::folder_link(
                                    SharedString::from(format!("err-link:{k}")),
                                    &path,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.fg_muted)
                                        .child(e.path.clone()),
                                ),
                        )
                    }),
            );
        }
        let text: String = errors
            .iter()
            .map(|e| {
                format!(
                    "{}\t{}\t{}\t{}\n",
                    time_text(e.time),
                    e.op,
                    e.path,
                    e.message
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.fg_muted)
                            .child(format!(
                                "移動・タグの変更・バックアップなどの失敗（新しい順に最大 {MAX_ERRORS_SHOWN} 件）"
                            )),
                    )
                    .child(button("errors-reload", "読み直す").on_click(
                        cx.listener(|this, _, _, cx| this.load_errors(cx)),
                    ))
                    .child(button("errors-copy", "コピー").on_click(cx.listener(
                        move |this, _, _, cx| {
                            if fc_mac::copy_text_to_clipboard(&text) {
                                this.set_message("エラーの記録をコピーしました", false, cx);
                            }
                        },
                    )))
                    .child(button("errors-clear", "消去").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Err(e) = this.errlog.clear() {
                                this.set_message(format!("エラーの記録を消せません: {e}"), true, cx);
                            }
                            this.load_errors(cx);
                        },
                    ))),
            )
            .child(list)
    }
}

fn time_text(secs: u64) -> String {
    let time = std::time::UNIX_EPOCH + Duration::from_secs(secs);
    chrono::DateTime::<chrono::Local>::from(time)
        .format("%Y/%m/%d %H:%M:%S")
        .to_string()
}
