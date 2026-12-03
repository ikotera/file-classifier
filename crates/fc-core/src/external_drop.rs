//! 外（Finder・デスクトップ・他のアプリ）から落とされた項目の扱い（R-134・Q17）。
//!
//! - Finder と同じく、落とした先と同じボリュームの項目は移動、別のボリュームの項目はコピーにする。
//!   ⌥ を押していれば全てコピーにする。
//! - 移動では、落とした先が今の親フォルダと同じ項目（動かない物）と、落とした先が自分自身・自分の中の
//!   フォルダである項目を除く。コピーでは後者だけを除く（同じフォルダへの ⌥ ドロップは複製になる）。
//! - macOS のドラッグで渡されるパスはファイルシステムの表現（NFD）になる。そのまま使うと、移動先の名前や
//!   取り消しで戻す名前が NFD に変わってしまう（SMB では開けなくなることもある。§12）。そこで、各部分を
//!   ディスク上の実際の名前（NFC で比べて一致する物）に直してから使う（[`resolve_stored_names`]）。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// 落とした項目の振り分け。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DropPlan {
    /// 移動する項目（移動の計画・確認・取り消しを通す）。
    pub moves: Vec<PathBuf>,
    /// コピー（複製）する項目。
    pub copies: Vec<PathBuf>,
    /// 何もしない項目（自分の中へ落とした・同じフォルダへの移動・見つからない）。
    pub skipped: Vec<PathBuf>,
}

/// 落とした項目を、移動とコピーに振り分ける。`force_copy` は ⌥ を押しているか。
pub fn plan_drop(paths: &[PathBuf], dest: &Path, force_copy: bool) -> DropPlan {
    plan_drop_with(paths, dest, force_copy, device_of)
}

/// [`plan_drop`] の本体。`device` はパスのあるボリュームの番号（テストで差し替える）。
pub fn plan_drop_with(
    paths: &[PathBuf],
    dest: &Path,
    force_copy: bool,
    device: impl Fn(&Path) -> Option<u64>,
) -> DropPlan {
    let mut plan = DropPlan::default();
    let dest_dev = device(dest);
    let dest_key = nfc_path(dest);
    for p in paths {
        let key = nfc_path(p);
        // 自分自身や自分の中のフォルダへは落とせない
        if dest_key.starts_with(&key) {
            plan.skipped.push(p.clone());
            continue;
        }
        let Some(dev) = device(p) else {
            plan.skipped.push(p.clone());
            continue;
        };
        let same_volume = dest_dev == Some(dev);
        if force_copy || !same_volume {
            plan.copies.push(p.clone());
        } else if key.parent() == Some(dest_key.as_path()) {
            // 同じフォルダへの移動は何もしない（Finder と同じ）
            plan.skipped.push(p.clone());
        } else {
            plan.moves.push(p.clone());
        }
    }
    plan
}

/// パスのあるボリュームの番号（`st_dev`）。シンボリックリンクはたどらない。
fn device_of(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        path.symlink_metadata().ok().map(|m| m.dev())
    }
    #[cfg(not(unix))]
    {
        path.symlink_metadata().ok().map(|_| 0)
    }
}

/// 比べるために、パスの各部分を NFC にそろえる。
fn nfc_path(path: &Path) -> PathBuf {
    path.components()
        .map(|c| match c {
            Component::Normal(s) => s.to_string_lossy().nfc().collect::<String>().into(),
            other => other.as_os_str().to_owned(),
        })
        .collect()
}

/// パスの各部分を、ディスク上の実際の名前に直す。NFC にして同じ名前が1つだけあれば、その名前にする
/// （ASCII だけの部分と、見つからない部分はそのまま）。同じフォルダの一覧は1回だけ読む。
pub fn resolve_stored_names(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut listings: HashMap<PathBuf, HashMap<String, Vec<std::ffi::OsString>>> = HashMap::new();
    paths
        .iter()
        .map(|path| {
            let mut out = PathBuf::new();
            for c in path.components() {
                let Component::Normal(name) = c else {
                    out.push(c.as_os_str());
                    continue;
                };
                let text = name.to_string_lossy();
                if text.is_ascii() {
                    out.push(name);
                    continue;
                }
                let listing = listings.entry(out.clone()).or_insert_with(|| {
                    let mut map: HashMap<String, Vec<std::ffi::OsString>> = HashMap::new();
                    if let Ok(rd) = std::fs::read_dir(&out) {
                        for e in rd.flatten() {
                            let n = e.file_name();
                            map.entry(n.to_string_lossy().nfc().collect())
                                .or_default()
                                .push(n);
                        }
                    }
                    map
                });
                let key: String = text.nfc().collect();
                let actual = match listing.get(&key).map(Vec::as_slice) {
                    // 同じ綴りがあればそれ、無ければ NFC で一致する唯一の名前
                    Some(found) if found.iter().any(|n| n.as_os_str() == name) => name.to_owned(),
                    Some([only]) => only.clone(),
                    _ => name.to_owned(),
                };
                out.push(actual);
            }
            out
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    /// /a と /b は同じボリューム（1）、/vol は別のボリューム（2）。
    fn dev(path: &Path) -> Option<u64> {
        if path.starts_with("/vol") {
            Some(2)
        } else if path.starts_with("/missing") {
            None
        } else {
            Some(1)
        }
    }

    #[test]
    fn same_volume_moves_other_volume_copies() {
        let paths = vec![p("/a/x.txt"), p("/vol/y.txt"), p("/missing/z")];
        let plan = plan_drop_with(&paths, Path::new("/b"), false, dev);
        assert_eq!(plan.moves, vec![p("/a/x.txt")]);
        assert_eq!(plan.copies, vec![p("/vol/y.txt")]);
        assert_eq!(plan.skipped, vec![p("/missing/z")]);
    }

    #[test]
    fn option_copies_everything() {
        let paths = vec![p("/a/x.txt"), p("/vol/y.txt")];
        let plan = plan_drop_with(&paths, Path::new("/b"), true, dev);
        assert!(plan.moves.is_empty());
        assert_eq!(plan.copies, paths);
    }

    #[test]
    fn skips_same_folder_and_self() {
        let paths = vec![p("/b/x.txt"), p("/b"), p("/a")];
        let plan = plan_drop_with(&paths, Path::new("/b"), false, dev);
        assert!(plan.moves.contains(&p("/a")));
        assert_eq!(plan.skipped, vec![p("/b/x.txt"), p("/b")]);
        // ⌥ なら同じフォルダへは複製になる（自分の中へは引き続き落とせない）
        let plan = plan_drop_with(&paths, Path::new("/b"), true, dev);
        assert_eq!(plan.copies, vec![p("/b/x.txt"), p("/a")]);
        assert_eq!(plan.skipped, vec![p("/b")]);
        // 自分の中のフォルダへも落とせない
        let plan = plan_drop_with(&[p("/a")], Path::new("/a/sub"), false, dev);
        assert_eq!(plan.skipped, vec![p("/a")]);
    }

    #[test]
    fn compares_names_in_nfc() {
        // NFD で渡された「ダ」の親と、NFC の落とし先は同じフォルダ
        let nfd = "/a/タ\u{3099}/x.txt";
        let plan = plan_drop_with(&[p(nfd)], Path::new("/a/ダ"), false, dev);
        assert_eq!(plan.skipped, vec![p(nfd)]);
    }

    #[test]
    fn real_volumes() {
        let tmp = tempdir();
        let a = tmp.path().join("a.txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::create_dir(tmp.path().join("d")).unwrap();
        let plan = plan_drop(std::slice::from_ref(&a), &tmp.path().join("d"), false);
        assert_eq!(plan.moves, vec![a]);
    }

    #[test]
    fn resolves_nfd_to_stored_names() {
        let tmp = tempdir();
        let dir = tmp.path().join("ダウンロード");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("ガイド.txt"), "x").unwrap();
        let nfd: String = dir.join("ガイド.txt").to_string_lossy().nfd().collect();
        let got = resolve_stored_names(&[PathBuf::from(nfd), tmp.path().join("無い.txt")]);
        assert_eq!(got[0], dir.join("ガイド.txt"));
        assert_eq!(
            got[0].to_string_lossy().nfc().collect::<String>(),
            got[0].to_string_lossy()
        );
        assert_eq!(got[1], tmp.path().join("無い.txt"));
    }
}
