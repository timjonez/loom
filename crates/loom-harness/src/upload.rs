//! Files sent from another machine, such as an image pasted into a session
//! that runs here. They arrive in chunks because messages are size-limited.

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use loom_core::control::{FileUploadParams, FileUploadResult};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Largest file accepted.
pub const MAX_UPLOAD_BYTES: u64 = 100 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 200;

/// The file name part of `name`, without anything that could leave the upload
/// directory or act as terminal input when its path is pasted.
fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut out = String::new();
    for c in base.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(c);
    }
    match out.trim() {
        "" | "." | ".." => "file".into(),
        s => s.into(),
    }
}

/// Each upload gets its own directory, so names never collide. The random id
/// is parsed as a UUID, so it can't point anywhere else.
fn upload_dir(root: &Path, id: &Uuid) -> PathBuf {
    root.join(format!("loom-upload-{id}"))
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Stores one chunk under `root`. A chunk without an `upload_id` starts a new file.
pub fn store_chunk(root: &Path, p: &FileUploadParams) -> Result<FileUploadResult> {
    let data = STANDARD.decode(&p.data_b64).context("invalid file data")?;
    let name = safe_name(&p.name);
    let (id, path) = match &p.upload_id {
        None => {
            let id = Uuid::new_v4();
            let dir = upload_dir(root, &id);
            create_private_dir(&dir).with_context(|| format!("create {}", dir.display()))?;
            let path = dir.join(name);
            std::fs::File::create_new(&path).with_context(|| format!("create {}", path.display()))?;
            (id, path)
        }
        Some(id) => {
            let id = Uuid::parse_str(id).context("invalid upload id")?;
            (id, upload_dir(root, &id).join(name))
        }
    };
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .context("unknown upload")?;
    let size = file.metadata()?.len();
    if size != p.offset {
        bail!("upload is at byte {size}, not {}", p.offset);
    }
    let size = size + data.len() as u64;
    if size > MAX_UPLOAD_BYTES {
        drop(file);
        let _ = std::fs::remove_dir_all(upload_dir(root, &id));
        bail!("files over {} MB can't be sent", MAX_UPLOAD_BYTES / 1024 / 1024);
    }
    file.write_all(&data)?;
    Ok(FileUploadResult {
        upload_id: id.to_string(),
        path: path.to_string_lossy().into_owned(),
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: Option<&str>, name: &str, offset: u64, data: &[u8]) -> FileUploadParams {
        FileUploadParams {
            upload_id: id.map(Into::into),
            name: name.into(),
            offset,
            data_b64: STANDARD.encode(data),
        }
    }

    fn temp_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("loom-upload-test-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn chunks_append_in_order_and_stay_in_their_directory() {
        let root = temp_root();
        let a = store_chunk(&root, &chunk(None, "../../a b.png", 0, b"one")).unwrap();
        assert!(Path::new(&a.path).starts_with(&root));
        assert!(a.path.ends_with("/a b.png"), "{}", a.path);
        let id = Some(a.upload_id.as_str());
        let b = store_chunk(&root, &chunk(id, "../../a b.png", 3, b"two")).unwrap();
        assert_eq!((b.path.as_str(), b.size), (a.path.as_str(), 6));
        assert_eq!(std::fs::read(&a.path).unwrap(), b"onetwo");

        assert!(store_chunk(&root, &chunk(id, "a b.png", 3, b"two")).is_err(), "repeated chunk");
        assert!(store_chunk(&root, &chunk(id, "other", 0, b"x")).is_err(), "unknown name");
        assert!(store_chunk(&root, &chunk(Some("../../etc"), "a b.png", 0, b"x")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = Path::new(&a.path).parent().unwrap();
            assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("/etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\x\\y.png"), "y.png");
        assert_eq!(safe_name("a\r\nrm\x1b.png"), "arm.png");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("a/"), "file");
        assert!(safe_name(&"é".repeat(500)).len() <= MAX_NAME_BYTES);
    }
}
