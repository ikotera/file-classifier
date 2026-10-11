//! Quick Look ペイン（R-007）とフォルダサイズ（R-018）のための、GUI に依存しない処理。

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// GPUI がそのまま表示できる画像の拡張子（小文字）。
const NATIVE_IMAGES: [&str; 9] = [
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff",
];
/// そのまま読み込む画像の上限。超えるものは縮小版（Quick Look のサムネイル）で表示する（メモリ節約のため）。
const NATIVE_IMAGE_MAX_BYTES: u64 = 2_000_000;
/// テキストとして表示する上限。先頭だけを読む。
const TEXT_PREVIEW_BYTES: usize = 64 * 1024;
/// テキストとみなす拡張子（小文字）。中身でも判定する。
const TEXT_EXTENSIONS: [&str; 24] = [
    "txt", "md", "markdown", "csv", "tsv", "json", "toml", "yaml", "yml", "xml", "html", "htm",
    "css", "js", "ts", "rs", "py", "sh", "zsh", "c", "h", "log", "ini", "conf",
];

/// プレビューの方法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewKind {
    /// 画像をそのまま表示する。
    Image,
    /// テキストの先頭を表示する。切り詰めたら `truncated`。
    Text { text: String, truncated: bool },
    /// Quick Look のサムネイルで表示する（PDF、動画、Office 文書、大きな画像など）。
    Thumbnail,
}

/// ファイルのプレビュー方法を決める。
pub fn classify(path: &Path) -> io::Result<PreviewKind> {
    let meta = std::fs::metadata(path)?;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if NATIVE_IMAGES.contains(&ext.as_str()) {
        return Ok(if meta.len() <= NATIVE_IMAGE_MAX_BYTES {
            PreviewKind::Image
        } else {
            PreviewKind::Thumbnail
        });
    }
    let mut buf = Vec::with_capacity(TEXT_PREVIEW_BYTES.min(meta.len() as usize));
    std::fs::File::open(path)?
        .take(TEXT_PREVIEW_BYTES as u64)
        .read_to_end(&mut buf)?;
    let looks_text =
        TEXT_EXTENSIONS.contains(&ext.as_str()) || (!buf.is_empty() && !buf.contains(&0));
    if looks_text && let Some(text) = decode_text(&buf) {
        return Ok(PreviewKind::Text {
            text,
            truncated: meta.len() > buf.len() as u64,
        });
    }
    Ok(PreviewKind::Thumbnail)
}

/// UTF-8 として読む。末尾で文字が途中に切れていたら、そこまでにする。NUL を含むならテキストではない。
fn decode_text(buf: &[u8]) -> Option<String> {
    if buf.contains(&0) {
        return None;
    }
    match std::str::from_utf8(buf) {
        Ok(s) => Some(s.to_owned()),
        // 最後の数バイトだけが不完全なら、切り詰めの途中とみなす
        Err(e) if e.error_len().is_none() => {
            Some(String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    }
}

/// フォルダの中身の合計サイズ（バイト）と項目数。隠しファイルも含める（Finder と同じ）。
/// シンボリックリンクはたどらない。読めないフォルダは飛ばす。`cancel` が立ったら `None`。
pub fn dir_size(dir: &Path, cancel: &AtomicBool) -> Option<(u64, u64)> {
    let mut total = 0u64;
    let mut count = 0u64;
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            count += 1;
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    Some((total, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::fs;

    #[test]
    fn classifies() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a.png"), [0u8; 10]).unwrap();
        fs::write(r.join("big.jpg"), vec![0u8; 2_000_001]).unwrap();
        fs::write(r.join("memo"), "こんにちは\n").unwrap();
        fs::write(r.join("bin.dat"), [1u8, 0, 2]).unwrap();
        fs::write(r.join("doc.pdf"), "%PDF-1.4\n\0binary").unwrap();
        assert_eq!(classify(&r.join("a.png")).unwrap(), PreviewKind::Image);
        assert_eq!(
            classify(&r.join("big.jpg")).unwrap(),
            PreviewKind::Thumbnail
        );
        assert_eq!(
            classify(&r.join("memo")).unwrap(),
            PreviewKind::Text {
                text: "こんにちは\n".into(),
                truncated: false
            }
        );
        assert_eq!(
            classify(&r.join("bin.dat")).unwrap(),
            PreviewKind::Thumbnail
        );
        assert_eq!(
            classify(&r.join("doc.pdf")).unwrap(),
            PreviewKind::Thumbnail
        );
        assert!(classify(&r.join("nope")).is_err());
    }

    #[test]
    fn long_text_is_truncated_at_char_boundary() {
        let tmp = tempdir();
        let path = tmp.path().join("long.txt");
        fs::write(&path, "あ".repeat(TEXT_PREVIEW_BYTES)).unwrap(); // 3 バイト文字なので境界がずれる
        let PreviewKind::Text { text, truncated } = classify(&path).unwrap() else {
            panic!("テキストのはず")
        };
        assert!(truncated);
        assert!(text.chars().all(|c| c == 'あ'));
    }

    #[test]
    fn sizes() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("d/e")).unwrap();
        fs::write(r.join("d/a"), [0u8; 100]).unwrap();
        fs::write(r.join("d/e/.hidden"), [0u8; 23]).unwrap();
        assert_eq!(
            dir_size(&r.join("d"), &AtomicBool::new(false)),
            Some((123, 3))
        );
        assert_eq!(dir_size(&r.join("d"), &AtomicBool::new(true)), None);
    }
}
