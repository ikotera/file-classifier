//! ゴミ箱への移動（R-076・R-077）。
//!
//! まず macOS のゴミ箱へ移す。ネットワークドライブ（SMB 共有など）のようにゴミ箱を持たない場所では
//! 失敗するので、そのボリュームのルートにある「ゴミ箱フォルダ」（名前は設定 `network_trash`）へ移す。
//! フォルダが無ければ作る。同じ名前があれば、Finder と同じく「名前 2」のように番号を付ける
//! （番号はタグの前に入れる）。移した先のパスを返すので、そこからのリネームとして記録すれば取り消せる。
//! SMB 共有には、Finder で作った名前が NFD（濁点を分けた形）のまま残り、NFC の同じ名前とは別物として
//! 扱われることがあるので、既存のフォルダは正規化して比べて探す（同じ見た目のフォルダを2つ作らない）。

use std::path::{Path, PathBuf};

use fc_core::TaggedName;
use unicode_normalization::UnicodeNormalization;

/// `path` をゴミ箱へ移す。macOS のゴミ箱が使えなければ、ボリュームのルートの `folder_name` フォルダへ移す。
pub fn trash(path: &Path, folder_name: &str) -> Result<PathBuf, String> {
    match crate::move_to_trash(path) {
        Ok(p) => Ok(p),
        Err(system) => move_to_volume_trash(path, folder_name)
            .map_err(|e| format!("{system}（ゴミ箱フォルダへも移せません: {e}）")),
    }
}

/// `path` を、同じボリュームのルートにある `folder_name` フォルダへ移す。フォルダが無ければ作る。
pub fn move_to_volume_trash(path: &Path, folder_name: &str) -> Result<PathBuf, String> {
    let folder_name = folder_name.trim();
    if folder_name.is_empty() || folder_name.contains('/') {
        return Err(format!(
            "ゴミ箱フォルダの名前が正しくありません: {folder_name:?}"
        ));
    }
    move_into(path, &trash_dir(&mount_root(path), folder_name))
}

/// `root` の直下のゴミ箱フォルダ。正規化（NFC）して同じ名前のフォルダがあればそれを、無ければ新しい名前を返す。
fn trash_dir(root: &Path, folder_name: &str) -> PathBuf {
    let want: String = folder_name.nfc().collect();
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.file_name().to_string_lossy().nfc().eq(want.chars())
        })
        .map_or_else(|| root.join(folder_name), |e| e.path())
}

/// `path` を `dir` の中へ移す（`dir` は無ければ作る）。
fn move_into(path: &Path, dir: &Path) -> Result<PathBuf, String> {
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("名前がありません")?;
    if path.starts_with(dir) {
        return Err("すでにゴミ箱フォルダの中にあります".to_owned());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{} を作れません: {e}", dir.display()))?;
    let dest = free_name(dir, &name, meta.is_dir()).ok_or("空いている名前が見つかりません")?;
    std::fs::rename(path, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// `path` のあるボリュームのルート（マウントポイント）。親をたどり、デバイス番号が変わる手前まで上がる。
pub fn mount_root(path: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let Ok(dev) = path.symlink_metadata().map(|m| m.dev()) else {
        return PathBuf::from("/");
    };
    let mut root = path.to_owned();
    for parent in path.ancestors().skip(1) {
        match parent.metadata() {
            Ok(m) if m.dev() == dev => root = parent.to_owned(),
            _ => break,
        }
    }
    root
}

/// `dir` の中で空いている名前（`name`、使われていれば「名前 2」「名前 3」…）。
fn free_name(dir: &Path, name: &str, is_dir: bool) -> Option<PathBuf> {
    let parsed = TaggedName::parse(name, is_dir);
    (1..1000).find_map(|n| {
        let candidate = match (&parsed, n) {
            (_, 1) => name.to_owned(),
            (Some(t), n) => {
                fc_core::filename::format_name(&format!("{} {n}", t.base), &t.tags, t.ext)
            }
            (None, n) => format!("{name} {n}"),
        };
        let p = dir.join(candidate);
        p.symlink_metadata().is_err().then_some(p)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn moves_into_trash_folder() {
        let d = std::env::temp_dir().join(format!("fc-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("sub/報告書{iv}.pdf"), "1").unwrap();
        fs::write(d.join("報告書{iv}.pdf"), "2").unwrap();
        fs::create_dir_all(d.join("資料")).unwrap();
        let bin = d.join("ゴミ箱");
        let a = move_into(&d.join("sub/報告書{iv}.pdf"), &bin).unwrap();
        let b = move_into(&d.join("報告書{iv}.pdf"), &bin).unwrap();
        let c = move_into(&d.join("資料"), &bin).unwrap();
        // 無かったフォルダを作り、名前が重なれば番号をタグの前に付ける
        assert_eq!(a, bin.join("報告書{iv}.pdf"));
        assert_eq!(b, bin.join("報告書 2{iv}.pdf"));
        assert_eq!(c, bin.join("資料"));
        assert_eq!(fs::read_to_string(&b).unwrap(), "2");
        // ゴミ箱フォルダの中の物は移さない。名前の正しくないフォルダは使わない
        assert!(move_into(&b, &bin).is_err());
        assert!(move_to_volume_trash(&d.join("sub"), "a/b").is_err());
        assert!(move_to_volume_trash(&d.join("sub"), " ").is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn finds_existing_folder_in_other_normalization() {
        let d = std::env::temp_dir().join(format!("fc-trash-nfd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        // 無ければ指定の名前
        assert_eq!(trash_dir(&d, "ゴミ箱"), d.join("ゴミ箱"));
        // NFD の名前のフォルダがあれば、それを使う（APFS は正規化を区別しないので、名前の比べ方だけを確かめる）
        let nfd: String = "ゴミ箱".nfd().collect();
        fs::create_dir(d.join(&nfd)).unwrap();
        let found = trash_dir(&d, "ゴミ箱");
        assert!(found.is_dir());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    /// 実際のネットワークドライブで確かめる（手動）。`FC_TRASH_TEST_DIR` にゴミ箱の無いボリューム上の
    /// 作業フォルダを指定して `cargo test -p fc-mac -- --ignored network_volume` で動かす。
    #[test]
    #[ignore]
    fn network_volume() {
        let Some(dir) = std::env::var_os("FC_TRASH_TEST_DIR").map(PathBuf::from) else {
            return;
        };
        let file = dir.join("ゴミ箱テスト{iv}.txt");
        fs::write(&file, "x").unwrap();
        // macOS のゴミ箱は使えないこと
        assert!(crate::move_to_trash(&file).is_err());
        let moved = trash(&file, "ゴミ箱").unwrap();
        let root = mount_root(&dir);
        assert_eq!(moved.parent(), Some(trash_dir(&root, "ゴミ箱").as_path()));
        assert!(!file.exists() && moved.is_file());
        println!("{} → {}", file.display(), moved.display());
        // 元へ戻す（取り消しと同じリネーム）
        fs::rename(&moved, &file).unwrap();
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn mount_root_of_system_paths() {
        // 一時フォルダは起動ディスク（データボリューム）の中にある。ルートは祖先のどれか
        let tmp = std::env::temp_dir();
        let root = mount_root(&tmp);
        assert!(tmp.starts_with(&root), "{root:?}");
        assert_eq!(mount_root(Path::new("/no/such/path")), PathBuf::from("/"));
    }
}
