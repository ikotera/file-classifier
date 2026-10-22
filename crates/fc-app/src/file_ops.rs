//! コピー・カット・ペーストと、ドラッグ＆ドロップでの移動（R-095・R-096）。
//!
//! - ⌘C でコピー、⌘X でカット、⌘V でペースト（Windows と同じ）。貼り付け先は、フォルダを1つだけ選んで
//!   いればその中、それ以外は表示中のフォルダ。コピーしたものは複製し（同じ名前があれば「名前 のコピー」）、
//!   カットしたものは移動する（確認画面・自動タグ・⌘Z の取り消しは、ほかの移動と同じ）。
//! - クリップボードはシステムのものも使う。Finder でコピーしたファイルもここで貼り付けられ（複製）、
//!   ここでコピーしたファイルは Finder でも貼り付けられる。
//! - 一覧の行（アイコン表示のセル）は、ドラッグしてフォルダの行・左ペインの Targets・Locations・
//!   パスの表示に落とすと、そこへ移動する。選んでいる行をドラッグすると、選んでいる全ての項目を動かす。
//! - 複製は取り消し（⌘Z）の対象外（元は変えないため）。進み具合を出し、途中で止めると作った物を消す。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use fc_core::plan::Request;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div,
};

use crate::theme::Theme;
use crate::workspace::{CutFiles, Job, PasteFiles, Workspace};

/// このアプリでコピー・カットした項目。
pub(crate) struct Clip {
    pub paths: Vec<PathBuf>,
    /// カット（貼り付けで移動する）か。
    pub cut: bool,
}

/// ドラッグ中の項目（移動用）。
#[derive(Clone)]
pub(crate) struct FilesDrag {
    pub paths: Vec<PathBuf>,
    label: SharedString,
}

impl Render for FilesDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(theme.popover_bg)
            .border_1()
            .border_color(theme.selection)
            .shadow_md()
            .text_sm()
            .text_color(theme.fg)
            .child(self.label.clone())
    }
}

impl Workspace {
    /// ⌘X: 選んでいる項目をカットする（貼り付けで移動する）。
    pub(crate) fn cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        // Finder にはカットが無いので、Finder で貼り付けると複製になる
        fc_mac::copy_files_to_clipboard(&paths);
        let n = paths.len();
        self.clip = Some(Clip { paths, cut: true });
        self.set_message(format!("{n} 項目をカットしました（⌘V で移動）"), false, cx);
    }

    /// 貼り付け先: フォルダを1つだけ選んでいればその中、それ以外は表示中のフォルダ。
    fn paste_target(&self) -> PathBuf {
        match self.tree.selection().as_slice() {
            [only] if only.is_dir() && !self.folder_selected => only.path.clone(),
            _ => self.current.clone(),
        }
    }

    /// ⌘V: クリップボードの項目を貼り付ける（コピーなら複製、カットなら移動）。
    pub(crate) fn paste_files(
        &mut self,
        _: &PasteFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.dialog.is_some() {
            return;
        }
        if self.search.is_some() && self.tree.selection().len() != 1 {
            return self.set_message(
                "検索中は、貼り付け先のフォルダを1つ選んでください",
                true,
                cx,
            );
        }
        let board = fc_mac::files_from_clipboard();
        // クリップボードがこのアプリでカット・コピーした時のままなら、その時の種類（カットか）を使う
        let (paths, cut) = match &self.clip {
            Some(c) if c.paths == board => (c.paths.clone(), c.cut),
            _ => (board, false),
        };
        if paths.is_empty() {
            return self.set_message("クリップボードにファイルがありません", true, cx);
        }
        let dest = self.paste_target();
        if cut {
            self.clip = None;
            self.request(
                Request::Move {
                    targets: paths,
                    dest,
                },
                window,
                cx,
            );
        } else {
            self.duplicate(paths, dest, window, cx);
        }
    }

    /// 項目を `dest` の中へ複製する（バックグラウンド。進み具合を出し、止めると作った物を消す）。
    pub(crate) fn duplicate(
        &mut self,
        paths: Vec<PathBuf>,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        let job = Job::new("複製".to_owned(), paths.len());
        let (permille, cancel) = (job.permille.clone(), job.cancel.clone());
        self.start_job(job, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let n = paths.len().max(1);
                    let mut made: Vec<PathBuf> = Vec::new();
                    let mut failed: Vec<String> = Vec::new();
                    for (i, from) in paths.iter().enumerate() {
                        if cancel.load(Ordering::Relaxed) {
                            for p in &made {
                                remove_created(p);
                            }
                            return None;
                        }
                        permille.store((i * 1000 / n) as u32, Ordering::Relaxed);
                        match copy_one(from, &dest) {
                            Ok(to) => made.push(to),
                            Err(e) => failed.push(format!(
                                "{}: {e}",
                                from.file_name()
                                    .map(|n| n.to_string_lossy())
                                    .unwrap_or_default()
                            )),
                        }
                    }
                    Some((made, failed))
                })
                .await;
            this.update(cx, |this, cx| {
                this.job = None;
                this.busy = false;
                match result {
                    None => this.set_message("複製をキャンセルし、作った物を消しました", false, cx),
                    Some((made, failed)) => {
                        let mut text = format!("複製: 完了 {} 件", made.len());
                        if let Some(first) = failed.first() {
                            text += &format!("、失敗 {} 件（{first}）", failed.len());
                        }
                        this.set_message(text, !failed.is_empty(), cx);
                        this.select_after_reload = Some(made);
                    }
                }
                this.reload(Vec::new(), cx);
            })
            .ok();
        })
        .detach();
    }

    /// 一覧の行 `ix` をドラッグしたときに運ぶ項目（選んでいる行なら、選んでいる全ての項目）。
    pub(crate) fn files_drag(&self, ix: usize) -> Option<FilesDrag> {
        let row = self.tree.rows.get(ix)?;
        let paths: Vec<PathBuf> = if self.tree.is_selected(ix) {
            self.tree
                .selection()
                .iter()
                .map(|e| e.path.clone())
                .collect()
        } else {
            vec![row.entry.path.clone()]
        };
        let label = match paths.len() {
            1 => row.entry.display_name.clone(),
            n => format!("{n} 項目"),
        };
        Some(FilesDrag {
            paths,
            label: label.into(),
        })
    }

    /// 要素を、項目を落とすと `dest` へ移動する所にする（R-096）。
    pub(crate) fn drop_into(
        &self,
        el: gpui::Stateful<gpui::Div>,
        dest: PathBuf,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let check = dest.clone();
        self.files_drop_handlers(el, dest, theme, cx)
            .can_drop(move |value, _, _| can_drop_files(value, &check))
    }

    /// 項目を落としたときの移動の処理だけを付ける（`can_drop` は付けない）。GPUI の `can_drop` は要素に1つしか
    /// 持てず、後から付けた物が前の物を置き換えるため、左ペインの並べ替えと併せるときは呼び出し側で
    /// [`can_drop_files`] を含めた判定を付ける（R-109）。
    pub(crate) fn files_drop_handlers(
        &self,
        el: gpui::Stateful<gpui::Div>,
        dest: PathBuf,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = *theme;
        el.drag_over::<FilesDrag>(move |s, _, _, _| {
            s.bg(theme.selection.opacity(0.25))
                .border_color(theme.selection)
        })
        .on_drop(cx.listener(move |this, d: &FilesDrag, window, cx| {
            this.request(
                Request::Move {
                    targets: d.paths.clone(),
                    dest: dest.clone(),
                },
                window,
                cx,
            );
        }))
    }
}

/// ドラッグ中の物が、`dest` へ移せる項目（`dest` 自身やその親を含まない）か。
pub(crate) fn can_drop_files(value: &dyn std::any::Any, dest: &Path) -> bool {
    value
        .downcast_ref::<FilesDrag>()
        .is_some_and(|d| d.paths.iter().all(|p| !dest.starts_with(p)))
}

/// 1つの項目を `dest` の中へ複製し、作った物のパスを返す。
fn copy_one(from: &Path, dest: &Path) -> Result<PathBuf, String> {
    let meta = from.symlink_metadata().map_err(|e| e.to_string())?;
    if meta.is_dir() && dest.starts_with(from) {
        return Err("フォルダを自分の中へは複製できません".into());
    }
    let name = from
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("名前がありません")?;
    let to = fc_core::transfer::copy_name(dest, &name, meta.is_dir())
        .ok_or("空いている名前が見つかりません")?;
    fc_core::transfer::copy_item(from, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

/// 取り消した複製で作った物を消す（直前に新しく作った物だけを渡すこと）。
fn remove_created(path: &Path) {
    let _ = if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}
