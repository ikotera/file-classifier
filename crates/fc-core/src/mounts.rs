//! ネットワークドライブの接続先の記録と、再接続の判定（R-133・Q16）。
//!
//! - マウント中の `/Volumes/<名前>` を表示したとき（と起動時）に、`mount` の出力（`statfs` の
//!   `f_mntfromname` と同じ）からマウント元を読み、ボリューム名 → URL（`smb://user@server/share` 等）を
//!   データフォルダの `mounts.toml` に記録する。パスワードは記録しない（出力に含まれていても除く）。
//! - マウントされていない `/Volumes/<名前>/…` を開こうとしたら、記録した URL を返す（再接続は呼び出し側が
//!   `mount volume` で行う。認証は macOS のキーチェーン）。
//! - ローカルのディスク（`/dev/disk…`）・autofs などは記録しない。

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// マウントのルート。
pub const VOLUMES: &str = "/Volumes";

/// `mount` の出力の1行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountLine {
    /// マウント元（`//user@server/share` 等）。
    pub source: String,
    /// マウント先（`/Volumes/share` 等）。
    pub mount_point: PathBuf,
    /// 種類（`smbfs`・`afpfs`・`nfs`・`webdav` 等）。
    pub fs_type: String,
}

/// `mount` の出力を読む（`<元> on <先> (<種類>, <オプション>…)`）。
pub fn parse_mount_output(text: &str) -> Vec<MountLine> {
    text.lines()
        .filter_map(|line| {
            let (source, rest) = line.split_once(" on ")?;
            // マウント先に「 (」が入っていてもよいよう、最後の「 (」で分ける
            let open = rest.rfind(" (")?;
            let mount_point = &rest[..open];
            let opts = rest[open + 2..].trim_end_matches(')');
            let fs_type = opts.split(',').next()?.trim().to_owned();
            Some(MountLine {
                source: source.to_owned(),
                mount_point: PathBuf::from(mount_point),
                fs_type,
            })
        })
        .collect()
}

/// マウント元を、`mount volume` に渡せる URL にする。ネットワークのボリュームでなければ `None`。
/// 利用者の情報にパスワード（`user:pass@`）があれば除く。
pub fn source_url(line: &MountLine) -> Option<String> {
    let src = line.source.as_str();
    let url = match line.fs_type.as_str() {
        "smbfs" => src.starts_with("//").then(|| format!("smb:{src}"))?,
        "afpfs" => src.starts_with("//").then(|| format!("afp:{src}"))?,
        "nfs" => {
            // server:/export/path → nfs://server/export/path
            let (host, path) = src.split_once(':')?;
            if !path.starts_with('/') || host.is_empty() {
                return None;
            }
            format!("nfs://{host}{path}")
        }
        "webdav" if src.starts_with("http://") || src.starts_with("https://") => src.to_owned(),
        _ => return None,
    };
    Some(strip_password(&url))
}

/// URL の利用者の情報からパスワードを除く（`smb://user:pass@host/x` → `smb://user@host/x`）。
fn strip_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    match authority.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split_once(':').map_or(userinfo, |(u, _)| u);
            format!("{scheme}://{user}@{host}{path}")
        }
        None => url.to_owned(),
    }
}

/// `/Volumes/<名前>/…` のボリューム名と、そのマウント先（`/Volumes/<名前>`）。
pub fn volume_of(path: &Path) -> Option<(String, PathBuf)> {
    let rest = path.strip_prefix(VOLUMES).ok()?;
    match rest.components().next()? {
        Component::Normal(name) => {
            let name = name.to_string_lossy().into_owned();
            let root = Path::new(VOLUMES).join(&name);
            Some((name, root))
        }
        _ => None,
    }
}

/// `path` がマウントされたボリュームのルートか（親とデバイス番号が違うか）。無ければ false。
pub fn is_mount_point(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(me), Some(Ok(parent))) = (
            std::fs::metadata(path),
            path.parent().map(std::fs::metadata),
        ) else {
            return false;
        };
        me.dev() != parent.dev()
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

/// `path` のマウント先を `from`（古いマウント先）から `to`（新しいマウント先）へ付け替える。
/// 再接続でボリューム名が変わった（`share-1` 等）ときに使う。
pub fn remap(path: &Path, from: &Path, to: &Path) -> PathBuf {
    match path.strip_prefix(from) {
        Ok(rest) if rest.as_os_str().is_empty() => to.to_owned(),
        Ok(rest) => to.join(rest),
        Err(_) => path.to_owned(),
    }
}

/// 記録したボリュームの接続先（`mounts.toml`）。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountBook {
    /// ボリューム名 → URL。
    #[serde(default)]
    pub volumes: BTreeMap<String, String>,
}

impl MountBook {
    /// 読む。無ければ空。壊れていればエラー。
    pub fn load(path: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| io::Error::other(e.to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    /// 書く（一時ファイルに書いてから置き換える）。
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(|e| io::Error::other(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// `mount` の出力から、`/Volumes` 直下のネットワークのボリュームを記録する。`only` を渡せば、
    /// その名前のボリュームだけ。変わったら true。
    pub fn remember(&mut self, mounts: &[MountLine], only: Option<&str>) -> bool {
        let mut changed = false;
        for m in mounts {
            let Some((name, root)) = volume_of(&m.mount_point) else {
                continue;
            };
            if root != m.mount_point || only.is_some_and(|o| o != name) {
                continue;
            }
            let Some(url) = source_url(m) else {
                continue;
            };
            if self.volumes.get(&name) != Some(&url) {
                self.volumes.insert(name, url);
                changed = true;
            }
        }
        changed
    }

    /// `path` がマウントされていない記録済みのボリュームの中なら、(ボリューム名, マウント先, URL)。
    /// `mounted` はマウント先がマウントされているか（テストで差し替える）。
    pub fn reconnect_target(
        &self,
        path: &Path,
        mounted: impl Fn(&Path) -> bool,
    ) -> Option<(String, PathBuf, String)> {
        let (name, root) = volume_of(path)?;
        let url = self.volumes.get(&name)?;
        (!mounted(&root)).then(|| (name, root, url.clone()))
    }
}

/// 再接続した後の、URL のボリュームのマウント先（名前が変わることがあるので `mount` の出力から探す）。
pub fn mount_point_for(mounts: &[MountLine], url: &str) -> Option<PathBuf> {
    mounts
        .iter()
        .find(|m| source_url(m).as_deref() == Some(url))
        .map(|m| m.mount_point.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::tempdir;

    const MOUNT: &str = "\
/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)
map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)
/dev/disk7s2 on /Volumes/8TB (apfs, local, nodev, nosuid, journaled)
//alice@192.168.1.130/resources on /Volumes/resources (smbfs, nodev, nosuid, mounted by alice)
//WORK;bob:secret@nas.local/My%20Share on /Volumes/My Share (1) (smbfs, nodev, nosuid, mounted by bob)
//carol@mac._afpovertcp._tcp.local/Photos on /Volumes/Photos (afpfs, nodev, nosuid, mounted by carol)
fileserver:/export/data on /Volumes/data (nfs, nodev, nosuid, mounted by dave)
https://dav.example.com/files on /Volumes/files (webdav, nodev, noexec, nosuid, mounted by erin)
//alice@192.168.1.130/nested on /Users/alice/mnt/nested (smbfs, nodev, nosuid, mounted by alice)
";

    #[test]
    fn parses_mount_lines() {
        let lines = parse_mount_output(MOUNT);
        assert_eq!(lines.len(), 9);
        assert_eq!(lines[3].source, "//alice@192.168.1.130/resources");
        assert_eq!(lines[3].mount_point, PathBuf::from("/Volumes/resources"));
        assert_eq!(lines[3].fs_type, "smbfs");
        // マウント先に「 (」が入っていても読める
        assert_eq!(lines[4].mount_point, PathBuf::from("/Volumes/My Share (1)"));
    }

    #[test]
    fn urls_for_network_volumes_only() {
        let lines = parse_mount_output(MOUNT);
        let urls: Vec<Option<String>> = lines.iter().map(source_url).collect();
        assert_eq!(urls[0], None);
        assert_eq!(urls[1], None);
        assert_eq!(urls[2], None);
        assert_eq!(
            urls[3].as_deref(),
            Some("smb://alice@192.168.1.130/resources")
        );
        // パスワードは記録しない
        assert_eq!(
            urls[4].as_deref(),
            Some("smb://WORK;bob@nas.local/My%20Share")
        );
        assert_eq!(
            urls[5].as_deref(),
            Some("afp://carol@mac._afpovertcp._tcp.local/Photos")
        );
        assert_eq!(urls[6].as_deref(), Some("nfs://fileserver/export/data"));
        assert_eq!(urls[7].as_deref(), Some("https://dav.example.com/files"));
    }

    #[test]
    fn remembers_volumes_under_volumes_and_saves() {
        let lines = parse_mount_output(MOUNT);
        let mut book = MountBook::default();
        assert!(book.remember(&lines, Some("resources")));
        assert_eq!(book.volumes.len(), 1);
        assert!(!book.remember(&lines, Some("resources")));
        assert!(book.remember(&lines, None));
        let names: Vec<&str> = book.volumes.keys().map(String::as_str).collect();
        // /Volumes 直下のネットワークのボリュームだけ（8TB・/Users の下は除く）
        assert_eq!(
            names,
            vec!["My Share (1)", "Photos", "data", "files", "resources"]
        );
        let tmp = tempdir();
        let file = tmp.path().join("mounts.toml");
        book.save(&file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret"));
        assert_eq!(MountBook::load(&file).unwrap(), book);
        assert_eq!(
            MountBook::load(&tmp.path().join("none.toml")).unwrap(),
            MountBook::default()
        );
    }

    #[test]
    fn reconnect_only_unmounted_recorded_volumes() {
        let mut book = MountBook::default();
        book.remember(&parse_mount_output(MOUNT), None);
        let p = Path::new("/Volumes/resources/work/a");
        let (name, root, url) = book.reconnect_target(p, |_| false).unwrap();
        assert_eq!(name, "resources");
        assert_eq!(root, PathBuf::from("/Volumes/resources"));
        assert_eq!(url, "smb://alice@192.168.1.130/resources");
        // マウント中・記録が無い・/Volumes の外は対象外
        assert!(book.reconnect_target(p, |_| true).is_none());
        assert!(
            book.reconnect_target(Path::new("/Volumes/other/x"), |_| false)
                .is_none()
        );
        assert!(
            book.reconnect_target(Path::new("/Users/x"), |_| false)
                .is_none()
        );
        assert!(
            book.reconnect_target(Path::new("/Volumes"), |_| false)
                .is_none()
        );
    }

    #[test]
    fn remaps_renamed_mount_point() {
        let lines = parse_mount_output(MOUNT);
        assert_eq!(
            mount_point_for(&lines, "smb://WORK;bob@nas.local/My%20Share"),
            Some(PathBuf::from("/Volumes/My Share (1)"))
        );
        assert_eq!(
            remap(
                Path::new("/Volumes/share/a/b"),
                Path::new("/Volumes/share"),
                Path::new("/Volumes/share-1")
            ),
            PathBuf::from("/Volumes/share-1/a/b")
        );
        assert_eq!(
            remap(
                Path::new("/Volumes/share"),
                Path::new("/Volumes/share"),
                Path::new("/Volumes/share-1")
            ),
            PathBuf::from("/Volumes/share-1")
        );
    }

    #[test]
    fn mount_point_detection() {
        assert!(!is_mount_point(Path::new("/Volumes/fc-test-not-there")));
        let tmp = tempdir();
        assert!(!is_mount_point(tmp.path()));
    }
}
