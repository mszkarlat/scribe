// Private files written whole or not at all: the state file and the diagram cache.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Create `dir` (and parents) readable by this user only. An existing directory keeps its mode.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// A name no other writer will pick: the process id and the clock, in hex.
fn temp_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}{:x}", std::process::id(), nanos)
}

/// Write `data` to `path` through a temporary file in the same directory and a rename, so a
/// reader never sees a partial file. The temporary file is created exclusively, so a symlink
/// planted at its name is never followed. Mode 0600: the state file lists every document read.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(format!(".{}.tmp", temp_suffix()));
    let tmp = Path::new(&tmp_name);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(tmp)
        .and_then(|mut f| f.write_all(data))
        .and_then(|()| fs::rename(tmp, path));
    if let Err(e) = written {
        // The temporary file may not exist (create failed); a failure to remove it is secondary.
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn writes_a_private_file_whole() {
        let dir = std::env::temp_dir().join(format!("scribe-atomic-{}", temp_suffix()));
        ensure_dir(&dir).unwrap();
        let path = dir.join("f.json");
        write_file_atomic(&path, b"one").unwrap();
        write_file_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
