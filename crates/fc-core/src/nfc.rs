//! NFD（分解形）の名前の検出と、サーバーで NFC（合成形）に直す convmv のコマンドの作成（R-103）。
//!
//! SMB の共有に NFD の名前で置かれたファイルは、macOS から一覧には出ても開けないことがある
//! （Mac は名前を NFC にして問い合わせ、サーバーはバイト列で比べるため。推測）。Mac 側からは
//! 名前を変えられないので、サーバーで直すコマンドを作る。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unicode_normalization::is_nfc;

/// 名前が NFC でない（NFD などの分解された文字を含む）か。
pub fn is_non_nfc(name: &str) -> bool {
    !is_nfc(name)
}

/// `roots` とその中（フォルダは下の階層まで。シンボリックリンクはたどらない）から、名前が NFC でない物を集める。
pub fn find_non_nfc(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in roots {
        if root
            .file_name()
            .is_some_and(|n| is_non_nfc(&n.to_string_lossy()))
        {
            found.push(root.clone());
        }
        if root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            walk(root, &mut found);
        }
    }
    found
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_non_nfc(&entry.file_name().to_string_lossy()) {
            found.push(path.clone());
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&path, found);
        }
    }
}

/// サーバーで実行する、名前を NFC に直すコマンド。`local_root`（マウント先）があれば、その下のパスは
/// `server_root` に置き換える。親フォルダごとに `cd` して convmv を実行し、深いフォルダから順に直す
/// （NFD のフォルダの中身を先に直さないと、フォルダの名前が変わって `cd` できなくなるため）。
pub fn convmv_script(paths: &[PathBuf], local_root: Option<&Path>, server_root: &str) -> String {
    let to_server = |p: &Path| match local_root.map(|r| p.strip_prefix(r)) {
        None => p.to_owned(),
        Some(Ok(rel)) if rel.as_os_str().is_empty() => PathBuf::from(server_root),
        Some(Ok(rel)) => Path::new(server_root).join(rel),
        Some(Err(_)) => p.to_owned(),
    };
    let mut groups: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for path in paths {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        groups
            .entry(to_server(parent))
            .or_default()
            .push(name.to_string_lossy().into_owned());
    }
    let mut order: Vec<_> = groups.into_iter().collect();
    // 深い順（同じ深さは名前順）
    order.sort_by(|a, b| {
        let depth = |p: &Path| p.components().count();
        depth(&b.0).cmp(&depth(&a.0)).then_with(|| a.0.cmp(&b.0))
    });
    let mut out = format!(
        "# NFD の名前: {} 件（サーバーで実行。深いフォルダから順に NFC に直す）\n",
        paths.len()
    );
    let mut listed: Vec<PathBuf> = paths.iter().map(|p| to_server(p)).collect();
    listed.sort();
    for p in &listed {
        out.push_str(&format!("#   {}\n", p.display()));
    }
    for (parent, mut names) in order {
        names.sort();
        names.dedup();
        let names: Vec<String> = names.iter().map(|n| quote(n)).collect();
        out.push_str(&format!(
            "cd {} && convmv -f utf8 -t utf8 --nfc --notest -- {}\n",
            quote(&parent.to_string_lossy()),
            names.join(" ")
        ));
    }
    out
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
    fn finds_nested_nfd_names() {
        let dir = crate::test_util::tempdir();
        let nfd_dir = dir.path().join(format!("{NFD_GA}ラス"));
        std::fs::create_dir(&nfd_dir).unwrap();
        std::fs::write(nfd_dir.join(format!("{NFD_GA}.txt")), "").unwrap();
        std::fs::write(dir.path().join("ok.txt"), "").unwrap();
        let found = find_non_nfc(&[dir.path().to_owned()]);
        // APFS は名前のバイト列を保つので、NFD のまま見つかる
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn script_maps_root_and_orders_deepest_first() {
        let local = Path::new("/Volumes/share");
        let paths = vec![
            local.join(format!("a/{NFD_GA}")),
            local.join(format!("a/{NFD_GA}/x{NFD_GA}.pdf")),
            local.join("a/it's.pdf"),
        ];
        let s = convmv_script(&paths, Some(local), "/srv/samba/R");
        let cmds: Vec<&str> = s.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(cmds.len(), 2);
        assert!(cmds[0].starts_with(&format!("cd '/srv/samba/R/a/{NFD_GA}' && convmv")));
        assert!(cmds[1].starts_with("cd '/srv/samba/R/a' && convmv -f utf8 -t utf8 --nfc --notest -- "));
        assert!(cmds[1].contains(r"'it'\''s.pdf'"));
        assert!(s.contains(&format!("#   /srv/samba/R/a/{NFD_GA}/x{NFD_GA}.pdf")));
        assert!(s.starts_with("# NFD の名前: 3 件"));
    }

    #[test]
    fn paths_outside_root_stay_local() {
        let s = convmv_script(
            &[PathBuf::from(format!("/Users/me/{NFD_GA}"))],
            Some(Path::new("/Volumes/share")),
            "/srv",
        );
        assert!(s.contains("cd '/Users/me' && "));
    }
}
