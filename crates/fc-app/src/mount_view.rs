//! ネットワークドライブの接続先の記録と、つながっていないときの再接続（R-133・Q16）。
//!
//! - マウント中の `/Volumes/<名前>` を表示したとき（と起動時に一度）、`mount` の出力からマウント元の URL を
//!   読み、データフォルダの `mounts.toml` に記録する（パスワードは持たない。`fc_core::mounts`）。
//! - つながっていない `/Volumes/<名前>/…` を開こうとしたら（フォルダを開く共通の入口 `Workspace::load`）、
//!   記録があれば裏で `mount volume "<URL>"` を動かし（上限 60 秒）、ステータスバーに「接続中: 名前」を出す。
//!   つながったらそのフォルダを開く（ファイルなら、そのフォルダを開いて選ぶ）。失敗はステータスバーと
//!   エラーの記録へ。記録が無ければ従来どおり「読み込めません」。

use std::path::PathBuf;
use std::time::Duration;

use gpui::Context;

use crate::workspace::Workspace;

/// 再接続の上限。
const MOUNT_LIMIT: Duration = Duration::from_secs(60);

/// つなぎ直してから開く場所。
pub(crate) struct Reconnect {
    /// 開こうとしたパス。
    pub dir: PathBuf,
    /// ボリューム名。
    pub name: String,
    /// 記録したマウント先（`/Volumes/<名前>`）。
    pub root: PathBuf,
    /// マウント元の URL。
    pub url: String,
}

impl Workspace {
    /// `path` が、つながっていない記録済みのネットワークドライブの中か。
    pub(crate) fn needs_reconnect(&self, path: &std::path::Path) -> bool {
        self.mounts
            .reconnect_target(path, fc_core::mounts::is_mount_point)
            .is_some()
    }

    /// 今つながっているネットワークドライブの接続先を記録する（`only` を渡せばそのボリュームだけ）。裏で行う。
    pub(crate) fn record_mounts(&mut self, only: Option<String>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let table = cx
                .background_executor()
                .spawn(async move { fc_mac::mounts::mount_table() })
                .await;
            let Ok(table) = table else {
                return;
            };
            let lines = fc_core::mounts::parse_mount_output(&table);
            this.update(cx, |this, _| {
                if this.mounts.remember(&lines, only.as_deref())
                    && let Err(e) = this.mounts.save(&this.data.mounts_file())
                {
                    this.log_errors(vec![fc_core::errlog::LogEntry::new(
                        "接続先の記録",
                        None,
                        e.to_string(),
                    )]);
                }
            })
            .ok();
        })
        .detach();
    }

    /// ボリュームをつなぎ直し、つながったら `r.dir` を開く。`generation` が変わっていたら（ほかの場所を
    /// 開いたら）開かない。
    pub(crate) fn reconnect_and_open(
        &mut self,
        r: Reconnect,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        self.reconnecting = Some(r.name.clone());
        cx.notify();
        let Reconnect {
            dir,
            name,
            root,
            url,
        } = r;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fc_mac::mounts::mount_volume(&url, MOUNT_LIMIT)?;
                    // 同じ名前のボリュームが既にあると、別の名前（`share-1` 等）でつながる
                    let table = fc_mac::mounts::mount_table().unwrap_or_default();
                    let lines = fc_core::mounts::parse_mount_output(&table);
                    let new_root =
                        fc_core::mounts::mount_point_for(&lines, &url).unwrap_or(root.clone());
                    if !fc_core::mounts::is_mount_point(&new_root) {
                        return Err(std::io::Error::other(
                            "接続しましたが、ボリュームが見つかりません",
                        ));
                    }
                    Ok(fc_core::mounts::remap(&dir, &root, &new_root))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.reconnecting = None;
                match result {
                    Ok(path) => {
                        if path.is_file()
                            && let Some(parent) = path.parent()
                        {
                            this.ui
                                .selections
                                .insert(parent.to_owned(), vec![path.clone()]);
                            this.load(parent.to_owned(), cx);
                        } else {
                            this.load(path, cx);
                        }
                        // 読み込みが始まるとメッセージは消えるので、その後に出す
                        this.message = Some((format!("接続しました: {name}"), false));
                    }
                    Err(e) => {
                        this.loading = false;
                        this.tree.set_root(Vec::new());
                        this.set_message(format!("接続できません: {name}（{e}）"), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
