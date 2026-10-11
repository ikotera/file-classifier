//! 別のボリュームへの移動（コピーしてから元を消す）。`rename` がボリュームをまたげないときに使う。
//!
//! - コピーが途中で失敗したら、作りかけの移動先を消して元はそのまま残す。
//! - 元を消すのは、全てのコピーが成功した後だけ。
//! - シンボリックリンクはたどらず、リンクとして作り直す。変更日と権限は保つ。

use std::fs::{self, File};
use std::io;
use std::path::Path;

/// `from` を `to` へ移す。`to` は存在しないこと。
pub fn move_across(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "移動先が既にあります",
        ));
    }
    if let Err(e) = copy_tree(from, to) {
        // 作りかけを消す（to は直前まで存在しなかったので、消してよいのは自分が作ったものだけ）
        let _ = remove_any(to);
        return Err(e);
    }
    remove_any(from).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("コピーは完了しましたが、元の削除に失敗しました: {e}"),
        )
    })
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(from)?;
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, to);
        #[cfg(not(unix))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("リンク {} は移動できません", target.display()),
        ));
    }
    if ft.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, meta.permissions())?;
    } else {
        fs::copy(from, to)?; // 権限も写る
    }
    if let Ok(modified) = meta.modified() {
        // フォルダの変更日は中身を作ると更新されるので、最後に戻す
        File::open(to)?.set_modified(modified)?;
    }
    Ok(())
}

fn remove_any(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;
    use std::time::{Duration, SystemTime};

    #[test]
    fn moves_tree_and_keeps_mtime() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::create_dir_all(r.join("src/sub")).unwrap();
        fs::write(r.join("src/a.txt"), "hello").unwrap();
        fs::write(r.join("src/sub/b.txt"), "b").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("a.txt", r.join("src/link")).unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::options()
            .write(true)
            .open(r.join("src/a.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();

        move_across(&r.join("src"), &r.join("dst")).unwrap();
        assert!(!r.join("src").exists());
        assert_eq!(fs::read_to_string(r.join("dst/a.txt")).unwrap(), "hello");
        assert_eq!(fs::read_to_string(r.join("dst/sub/b.txt")).unwrap(), "b");
        assert_eq!(
            fs::metadata(r.join("dst/a.txt"))
                .unwrap()
                .modified()
                .unwrap(),
            old
        );
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(r.join("dst/link")).unwrap(),
            Path::new("a.txt")
        );
    }

    #[test]
    fn refuses_existing_target_and_cleans_up_on_failure() {
        let tmp = tempdir();
        let r = tmp.path();
        fs::write(r.join("a"), "").unwrap();
        fs::write(r.join("b"), "keep").unwrap();
        assert!(move_across(&r.join("a"), &r.join("b")).is_err());
        assert_eq!(fs::read_to_string(r.join("b")).unwrap(), "keep");
        // 元が無い → 失敗し、移動先は作られない
        assert!(move_across(&r.join("nope"), &r.join("c")).is_err());
        assert!(!r.join("c").exists());
    }
}
