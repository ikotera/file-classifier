//! Finder と同じアイコンの表示（R-036・R-037・R-039）。
//!
//! アイコンは「種類」ごとに1枚だけ作って使い回す（ファイルは拡張子ごと、普通のフォルダは共通の1枚、
//! ホームやアプリなど固有のアイコンを持つ物は個別）。作るのは AppKit の制約でメインスレッドなので、
//! 表示に必要になった分を少しずつ作り、画面を固めない。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fc_core::listing::{Entry, EntryKind};
use gpui::{
    AnyElement, Context, Hsla, Image, ImageFormat, ImageSource, IntoElement, ObjectFit,
    ParentElement, Rems, Styled, StyledImage, div, img, rems,
};

use crate::workspace::Workspace;

/// 一覧・左ペイン用のアイコンの大きさ（ピクセル。表示は 1rem 前後なので、文字を大きくしても粗くならない大きさ）。
pub(crate) const SMALL_ICON_PX: u32 = 64;
/// 1回に作るアイコンの数（作り終えるたびに画面へ戻る）。
const BATCH: usize = 8;

/// 中身に固有のアイコンを持つパッケージの拡張子（アプリなど）。
const PACKAGE_EXTS: [&str; 6] = [
    "app",
    "bundle",
    "framework",
    "prefpane",
    "photoslibrary",
    "musiclibrary",
];

#[derive(Default)]
pub(crate) struct IconCache {
    inner: RefCell<Inner>,
}

#[derive(Default)]
struct Inner {
    icons: HashMap<(String, u32), Option<Arc<Image>>>,
    /// 作る順番待ち（キー、大きさ、見本のパス）。
    queue: Vec<(String, u32, PathBuf)>,
    queued: HashSet<(String, u32)>,
    running: bool,
}

/// アイコンの種類を表すキー。同じキーの項目は同じアイコンを使う。
fn icon_key(path: &Path, kind: EntryKind) -> String {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match kind {
        EntryKind::Dir if PACKAGE_EXTS.contains(&ext.as_str()) || is_special_dir(path) => {
            format!("path:{}", path.display())
        }
        EntryKind::Dir => "dir".to_owned(),
        EntryKind::Symlink => format!("link:{ext}"),
        EntryKind::File => format!("ext:{ext}"),
    }
}

/// Finder で固有のアイコンを持つフォルダ（ホーム、書類、ダウンロード、アプリケーション、ディスク等）。
fn is_special_dir(path: &Path) -> bool {
    if path == Path::new("/")
        || path == Path::new("/Applications")
        || path.parent() == Some(Path::new("/Volumes"))
    {
        return true;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return false;
    };
    if path == home || path == home.join("Library/Mobile Documents/com~apple~CloudDocs") {
        return true;
    }
    path.parent() == Some(home.as_path())
        && [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Movies",
            "Applications",
            "Public",
            "Library",
        ]
        .iter()
        .any(|n| path.file_name() == Some(std::ffi::OsStr::new(n)))
}

/// アイコンを `size` の正方形で表示する。まだ作っていなければ同じ大きさの空白にする（行の高さを揃えるため）。
/// `badge` があれば、自動タグのフォルダとして右下にタグ色の印を重ねる（R-037）。
pub(crate) fn icon_element(
    src: Option<ImageSource>,
    size: Rems,
    badge: Option<(Hsla, Option<String>)>,
) -> AnyElement {
    let mut frame = div().relative().flex_shrink_0().size(size);
    if let Some(src) = src {
        frame = frame.child(img(src).size(size).object_fit(ObjectFit::Contain));
    }
    if let Some((color, label)) = badge {
        frame = frame.child(match label {
            // 大きなアイコン（アイコン表示）ではタグ名入りの札にする
            Some(text) => div()
                .absolute()
                .right(rems(-0.2))
                .bottom(rems(0.1))
                .px(rems(0.3))
                .rounded_md()
                .border_1()
                .border_color(gpui::white())
                .bg(color)
                .text_xs()
                .text_color(gpui::white())
                .child(text)
                .into_any_element(),
            None => div()
                .absolute()
                .right(rems(-0.1))
                .bottom(rems(-0.05))
                // 大きなアイコンでも印は小さく保つ
                .size(if size.0 > 2.0 { rems(0.9) } else { size * 0.5 })
                .rounded_full()
                .border_1()
                .border_color(gpui::white())
                .bg(color)
                .into_any_element(),
        });
    }
    frame.into_any_element()
}

impl Workspace {
    /// 自動タグのフォルダなら、そのタグの色（R-037）。
    pub(crate) fn auto_tag_badge(
        &self,
        entry: &Entry,
        with_label: bool,
    ) -> Option<(Hsla, Option<String>)> {
        if !entry.auto_tag {
            return None;
        }
        let tag = entry.tags.first()?;
        let color = crate::theme::tag_color(self.vocab.get(tag).and_then(|i| i.color.as_deref()));
        Some((color, with_label.then(|| tag.to_string())))
    }

    /// 項目のアイコン。まだ作っていなければ作る順番待ちに入れ、`None` を返す（できたら再描画する）。
    pub(crate) fn file_icon(
        &self,
        entry: &Entry,
        px: u32,
        cx: &Context<Self>,
    ) -> Option<ImageSource> {
        self.icon_for_path(&entry.path, entry.kind, px, cx)
    }

    pub(crate) fn icon_for_path(
        &self,
        path: &Path,
        kind: EntryKind,
        px: u32,
        cx: &Context<Self>,
    ) -> Option<ImageSource> {
        let key = icon_key(path, kind);
        self.cached_icon(key, px, path.to_owned(), cx)
    }

    /// タグの仮想フォルダのアイコン（Finder のスマートフォルダ。R-039）。
    pub(crate) fn smart_folder_icon(&self, cx: &Context<Self>) -> Option<ImageSource> {
        self.cached_icon("smart-folder".to_owned(), SMALL_ICON_PX, PathBuf::new(), cx)
    }

    fn cached_icon(
        &self,
        key: String,
        px: u32,
        sample: PathBuf,
        cx: &Context<Self>,
    ) -> Option<ImageSource> {
        let mut inner = self.icons.inner.borrow_mut();
        if let Some(found) = inner.icons.get(&(key.clone(), px)) {
            return found.clone().map(ImageSource::Image);
        }
        if inner.queued.insert((key.clone(), px)) {
            inner.queue.push((key, px, sample));
        }
        if !inner.running {
            inner.running = true;
            let work_dir = self.data.path().join("icons");
            cx.spawn(async move |this, cx| {
                loop {
                    // 描画を先に終わらせてから作る
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                    let done = this.update(cx, |this, cx| {
                        let mut inner = this.icons.inner.borrow_mut();
                        let n = inner.queue.len().min(BATCH);
                        let batch: Vec<_> = inner.queue.drain(..n).collect();
                        drop(inner);
                        for (key, px, sample) in batch {
                            let png = if key == "smart-folder" {
                                fc_mac::icons::smart_folder_png(px, &work_dir)
                            } else {
                                fc_mac::icons::icon_png(&sample, px)
                            };
                            let image = png
                                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                            let mut inner = this.icons.inner.borrow_mut();
                            inner.queued.remove(&(key.clone(), px));
                            inner.icons.insert((key, px), image);
                        }
                        cx.notify();
                        let mut inner = this.icons.inner.borrow_mut();
                        if inner.queue.is_empty() {
                            inner.running = false;
                            true
                        } else {
                            false
                        }
                    });
                    if done.unwrap_or(true) {
                        return;
                    }
                }
            })
            .detach();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_group_by_kind() {
        assert_eq!(icon_key(Path::new("/x/a.PDF"), EntryKind::File), "ext:pdf");
        assert_eq!(icon_key(Path::new("/x/b.pdf"), EntryKind::File), "ext:pdf");
        assert_eq!(icon_key(Path::new("/x/README"), EntryKind::File), "ext:");
        assert_eq!(icon_key(Path::new("/x/folder"), EntryKind::Dir), "dir");
        assert_eq!(
            icon_key(Path::new("/x/Safari.app"), EntryKind::Dir),
            "path:/x/Safari.app"
        );
        assert_eq!(icon_key(Path::new("/"), EntryKind::Dir), "path:/");
        assert_eq!(
            icon_key(Path::new("/Volumes/share"), EntryKind::Dir),
            "path:/Volumes/share"
        );
    }
}
