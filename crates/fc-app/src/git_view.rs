//! Git で管理するフォルダの操作と、操作の後の自動の commit・push（R-136・Q14・Q15）。
//!
//! - 設定「Git 管理のフォルダも操作する」（既定オン）: オンなら `.git` を含むフォルダの中も、ほかのフォルダと
//!   同じくタグ付け・名前の変更・移動の対象にする（§6.1。`.git` フォルダ自体と Obsidian の vault は引き続き除外）。
//! - 設定「変更したら自動で commit・push」（既定オン）: 操作（名前の変更・移動・タグの付与/除去・ゴミ箱・
//!   取り消し・新規フォルダ・コピー・圧縮/解凍）が終わるたびに、触った項目の旧パス・新パスだけを
//!   リポジトリごとに commit し、上流のブランチがあれば push する（`fc_core::git_sync`）。裏で1つずつ行う。
//!   失敗（push の拒否・認証の失敗等）はステータスバーとエラーの記録へ。
//! - どちらも `ui-state.toml` に保存し、未設定なら `config.toml` の `git_folders`・`git_sync` に従う。

use std::path::PathBuf;
use std::sync::Arc;

use gpui::Context;

use crate::workspace::Workspace;

impl Workspace {
    /// 設定「Git 管理のフォルダも操作する」の今の値。
    pub(crate) fn git_folders_enabled(&self) -> bool {
        self.ui.git_folders.unwrap_or(self.config.git_folders)
    }

    /// 設定「変更したら自動で commit・push」の今の値。
    pub(crate) fn git_sync_enabled(&self) -> bool {
        self.ui.git_sync.unwrap_or(self.config.git_sync)
    }

    /// 画面の設定（`ui-state.toml`）を、計画・走査に渡す設定（`Config`）に反映する。
    pub(crate) fn apply_git_settings(&mut self) {
        let (folders, sync) = (self.git_folders_enabled(), self.git_sync_enabled());
        if self.config.git_folders != folders || self.config.git_sync != sync {
            let mut config = (*self.config).clone();
            config.git_folders = folders;
            config.git_sync = sync;
            self.config = Arc::new(config);
        }
    }

    pub(crate) fn toggle_git_folders(&mut self, cx: &mut Context<Self>) {
        self.ui.git_folders = Some(!self.git_folders_enabled());
        self.apply_git_settings();
        self.save_ui();
        cx.notify();
    }

    pub(crate) fn toggle_git_sync(&mut self, cx: &mut Context<Self>) {
        self.ui.git_sync = Some(!self.git_sync_enabled());
        self.apply_git_settings();
        self.save_ui();
        cx.notify();
    }

    /// 操作で触った項目（旧パス・新パス）を、Git のリポジトリごとに commit・push する（裏で行う）。
    /// 設定がオフ・項目が無ければ何もしない。リポジトリの外の項目は無視される。
    pub(crate) fn git_sync(
        &mut self,
        touched: Vec<PathBuf>,
        summary: String,
        cx: &mut Context<Self>,
    ) {
        if !self.git_sync_enabled() || touched.is_empty() {
            return;
        }
        let lock = self.git_lock.clone();
        cx.spawn(async move |this, cx| {
            let summary_for_git = summary.clone();
            let results = cx
                .background_executor()
                .spawn(async move {
                    // 同じリポジトリで git を重ねて動かさない（index.lock の取り合いを避ける）
                    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    fc_core::git_sync::sync(&touched, &summary_for_git, true)
                })
                .await;
            if results.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                let mut commits = 0;
                let mut pushed = 0;
                let mut errors = Vec::new();
                for r in results {
                    match r {
                        Ok(o) => {
                            commits += usize::from(o.commit.is_some());
                            pushed += usize::from(o.pushed.is_some());
                        }
                        Err(e) => errors.push(e),
                    }
                }
                if let Some(first) = errors.first() {
                    this.log_errors(
                        errors
                            .iter()
                            .map(|e| {
                                fc_core::errlog::LogEntry::new(
                                    format!("Git の同期（{summary}）"),
                                    Some(&e.root),
                                    e.to_string(),
                                )
                            })
                            .collect(),
                    );
                    // set_message は記録にも足すので、ここでは記録済みのメッセージを直接出す
                    this.message = Some((first.to_string(), true));
                    this.message_link = Some(first.root.clone());
                } else if commits > 0 {
                    let text = if pushed > 0 {
                        format!("Git: {commits} 件の commit を push しました")
                    } else {
                        format!("Git: {commits} 件を commit しました（上流のブランチが無いので push はしていません）")
                    };
                    match &mut this.message {
                        Some((prev, false)) if !prev.is_empty() => {
                            *prev = format!("{prev}　{text}");
                        }
                        Some(_) => {}
                        None => this.message = Some((text, false)),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
