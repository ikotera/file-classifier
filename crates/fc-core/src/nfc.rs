//! NFD（分解形）の名前の検出と、サーバーで NFC（合成形）に直す convmv のコマンドの作成（R-103）。
//!
//! SMB の共有に NFD の名前で置かれたファイルは、macOS から一覧には出ても開けないことがある
//! （Mac は名前を NFC にして問い合わせ、サーバーはバイト列で比べるため。推測）。Mac 側からは
//! 名前を変えられないので、サーバーで直すコマンドを作る。

use std::path::{Path, PathBuf};

use unicode_normalization::is_nfc;

/// 名前が NFC でない（NFD などの分解された文字を含む）か。
pub fn is_non_nfc(name: &str) -> bool {
    !is_nfc(name)
}

/// サーバーで実行する、フォルダの中の名前を下の階層まで NFC に直す convmv のコマンド（R-103・R-105）。
/// `local_root`（例: `/Volumes`）があれば、その下のパスは `server_root` に置き換える
/// （`/Volumes/resources/書籍` → `/srv/samba/SG16TB/resources/書籍`）。フォルダごとに1行。
pub fn convmv_commands(
    folders: &[PathBuf],
    local_root: Option<&Path>,
    server_root: &str,
) -> String {
    let to_server = |p: &Path| match local_root.map(|r| p.strip_prefix(r)) {
        Some(Ok(rel)) if rel.as_os_str().is_empty() => PathBuf::from(server_root),
        Some(Ok(rel)) => Path::new(server_root).join(rel),
        _ => p.to_owned(),
    };
    folders
        .iter()
        .map(|f| {
            format!(
                "convmv -r -f utf8 -t utf8 --nfc --notest -- {}\n",
                quote(&to_server(f).to_string_lossy())
            )
        })
        .collect()
}

/// シェルの単一引用符で囲む（中の `'` は `'\''` にする）。
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NFD_GA: &str = "\u{30AB}\u{3099}"; // ガ（カ＋濁点）

    #[test]
    fn detects_nfd() {
        assert!(is_non_nfc(&format!("{NFD_GA}イド.pdf")));
        assert!(!is_non_nfc("ガイド.pdf"));
        assert!(!is_non_nfc("plain.txt"));
    }

    #[test]
    fn folder_command_maps_volumes() {
        let s = convmv_commands(
            &[PathBuf::from("/Volumes/resources/書籍{bj}/数学{bj_ma}")],
            Some(Path::new("/Volumes")),
            "/srv/samba/SG16TB",
        );
        assert_eq!(
            s,
            "convmv -r -f utf8 -t utf8 --nfc --notest -- '/srv/samba/SG16TB/resources/書籍{bj}/数学{bj_ma}'\n"
        );
    }

    #[test]
    fn quotes_and_keeps_local_paths() {
        let s = convmv_commands(
            &[PathBuf::from("/Users/me/it's"), PathBuf::from("/Volumes/a")],
            Some(Path::new("/Volumes")),
            "/srv",
        );
        assert_eq!(
            s,
            "convmv -r -f utf8 -t utf8 --nfc --notest -- '/Users/me/it'\\''s'\nconvmv -r -f utf8 -t utf8 --nfc --notest -- '/srv/a'\n"
        );
    }
}
