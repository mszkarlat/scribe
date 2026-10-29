// `m`: one line about a file or folder, as `ls -la` gives it: type and permissions, owner and
// group, size (a folder's: how many entries it has), when it was last changed, and the name (a
// symlink's with where it points).
use std::ffi::CStr;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::load::format_size;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    /// `st_mode`: the file type and permission bits.
    pub mode: u32,
    pub owner: String,
    pub group: String,
    pub size: u64,
    pub mtime: SystemTime,
    /// A folder: how many entries it holds (hidden ones too); None when it cannot be read.
    pub entries: Option<usize>,
    /// A symlink: what it points to.
    pub link: Option<String>,
}

const TYPE_MASK: u32 = 0o170000;
const DIR_TYPE: u32 = 0o040000;

/// The type letter ls shows first: `d` folder, `l` symlink, `-` file, and the rarer kinds.
fn type_letter(mode: u32) -> char {
    match mode & TYPE_MASK {
        0o040000 => 'd',
        0o120000 => 'l',
        0o020000 => 'c',
        0o060000 => 'b',
        0o010000 => 'p',
        0o140000 => 's',
        _ => '-',
    }
}

/// `drwxr-xr-x`, as ls writes it: setuid / setgid as `s` (`S` without execute), sticky as `t` (`T`).
pub fn format_mode(mode: u32) -> String {
    let triple = |shift: u32, special: bool, letter: char| {
        let bits = (mode >> shift) & 0o7;
        let r = if bits & 0o4 != 0 { 'r' } else { '-' };
        let w = if bits & 0o2 != 0 { 'w' } else { '-' };
        let exec = bits & 0o1 != 0;
        let x = match (special, exec) {
            (true, true) => letter,
            (true, false) => letter.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        };
        format!("{r}{w}{x}")
    };
    format!(
        "{}{}{}{}",
        type_letter(mode),
        triple(6, mode & 0o4000 != 0, 's'),
        triple(3, mode & 0o2000 != 0, 's'),
        triple(0, mode & 0o1000 != 0, 't')
    )
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// ls shows the time for changes in the last six months, the year for older (or future) ones.
const RECENT: Duration = Duration::from_secs(182 * 24 * 60 * 60);

/// A moment in local time.
fn local(when: SystemTime) -> libc::tm {
    let secs = match when.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(before) => -(before.duration().as_secs() as libc::time_t),
    };
    // SAFETY: an all-zero `tm` is a valid value of the C struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r reads `secs` and writes only into `tm`, both alive for the call. On
    // failure `tm` stays zeroed, which reads as a plausible (wrong) date rather than a crash.
    unsafe { libc::localtime_r(&secs, &mut tm) };
    tm
}

/// `Oct 23 14:10`, or `Oct 23  2025` for a change more than six months ago (or in the future),
/// in local time.
pub fn format_time(when: SystemTime, now: SystemTime) -> String {
    let tm = local(when);
    let month = MONTHS[tm.tm_mon.clamp(0, 11) as usize];
    let day = format!("{month} {:>2}", tm.tm_mday);
    let recent = now.duration_since(when).is_ok_and(|age| age <= RECENT);
    if !recent {
        return format!("{day}  {}", tm.tm_year + 1900);
    }
    format!("{day} {:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// A file's size, or a folder's count of entries.
fn size_text(meta: &Meta) -> String {
    if meta.mode & TYPE_MASK != DIR_TYPE {
        return format_size(meta.size);
    }
    match meta.entries {
        None => "unreadable".to_string(),
        Some(1) => "1 entry".to_string(),
        Some(n) => format!("{n} entries"),
    }
}

fn name_text(meta: &Meta) -> String {
    match &meta.link {
        Some(target) => format!("{} -> {target}", meta.name),
        None => meta.name.clone(),
    }
}

/// The line `m` shows when there is no explorer strip to show it in.
pub fn meta_line(meta: &Meta, now: SystemTime) -> String {
    [
        format_mode(meta.mode),
        meta.owner.clone(),
        meta.group.clone(),
        size_text(meta),
        format_time(meta.mtime, now),
        name_text(meta),
    ]
    .join("  ")
}

/// Rows in the explorer's info strip: one value each, to fit its narrow column.
pub const META_ROWS: usize = 5;

/// The info strip's rows: the name (and a symlink's target), permissions, owner and group, size,
/// time.
pub fn meta_rows(meta: &Meta, now: SystemTime) -> Vec<String> {
    vec![
        name_text(meta),
        format_mode(meta.mode),
        format!("{} {}", meta.owner, meta.group),
        size_text(meta),
        format_time(meta.mtime, now),
    ]
}

/// A user's name, as ls finds it; the number when the system has no name for it.
fn user_name(uid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: an all-zero `passwd` is a valid value; getpwuid_r fills it and `buf`, both owned
    // here, and sets `found` to point at `pwd` only on success.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc != 0 || found.is_null() || pwd.pw_name.is_null() {
        return uid.to_string();
    }
    // SAFETY: on success pw_name points at a NUL-terminated string inside `buf`.
    unsafe { CStr::from_ptr(pwd.pw_name) }
        .to_string_lossy()
        .into_owned()
}

/// A group's name; the number when the system has no name for it.
fn group_name(gid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: as in `user_name`, for getgrgid_r.
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::group = std::ptr::null_mut();
    let rc = unsafe { libc::getgrgid_r(gid, &mut grp, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc != 0 || found.is_null() || grp.gr_name.is_null() {
        return gid.to_string();
    }
    // SAFETY: on success gr_name points at a NUL-terminated string inside `buf`.
    unsafe { CStr::from_ptr(grp.gr_name) }
        .to_string_lossy()
        .into_owned()
}

/// What `m` shows about `path`: the entry itself, as ls -la does (a symlink is not followed).
pub fn read_meta(path: &Path) -> io::Result<Meta> {
    let st = std::fs::symlink_metadata(path)?;
    let entries = if st.is_dir() {
        match std::fs::read_dir(path) {
            Ok(read) => Some(read.count()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => None,
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let link = if st.file_type().is_symlink() {
        Some(std::fs::read_link(path)?.to_string_lossy().into_owned())
    } else {
        None
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Ok(Meta {
        name,
        mode: st.mode(),
        owner: user_name(st.uid()),
        group: group_name(st.gid()),
        size: st.len(),
        mtime: st.modified()?,
        entries,
        link,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local date and time, as a moment.
    fn at(year: i32, month: i32, day: i32, hour: i32, min: i32) -> SystemTime {
        // SAFETY: an all-zero `tm` is valid; mktime reads and normalises it in place.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = year - 1900;
        tm.tm_mon = month - 1;
        tm.tm_mday = day;
        tm.tm_hour = hour;
        tm.tm_min = min;
        tm.tm_isdst = -1;
        let secs = unsafe { libc::mktime(&mut tm) };
        UNIX_EPOCH + Duration::from_secs(secs as u64)
    }

    #[test]
    fn permissions_as_ls_writes_them() {
        assert_eq!(format_mode(0o100644), "-rw-r--r--");
        assert_eq!(format_mode(0o040755), "drwxr-xr-x");
        assert_eq!(format_mode(0o120777), "lrwxrwxrwx");
        assert_eq!(format_mode(0o104755), "-rwsr-xr-x");
        assert_eq!(format_mode(0o102644), "-rw-r-Sr--");
        assert_eq!(format_mode(0o041777), "drwxrwxrwt");
    }

    #[test]
    fn the_time_for_recent_changes_the_year_for_old_or_future_ones() {
        let now = at(2026, 10, 23, 15, 0);
        assert_eq!(format_time(at(2026, 10, 3, 9, 5), now), "Oct  3 09:05");
        assert_eq!(format_time(at(2025, 1, 2, 9, 5), now), "Jan  2  2025");
        assert_eq!(format_time(at(2027, 1, 2, 9, 5), now), "Jan  2  2027");
    }

    #[test]
    fn the_line_and_the_strip() {
        let now = at(2026, 10, 23, 15, 0);
        let base = Meta {
            name: "a.md".into(),
            mode: 0o100644,
            owner: "me".into(),
            group: "staff".into(),
            size: 1536,
            mtime: at(2026, 10, 23, 14, 10),
            entries: None,
            link: None,
        };
        assert_eq!(
            meta_line(&base, now),
            "-rw-r--r--  me  staff  1.5 KB  Oct 23 14:10  a.md"
        );
        let folder = Meta {
            name: "docs".into(),
            mode: 0o040755,
            entries: Some(1),
            ..base.clone()
        };
        assert!(meta_line(&folder, now).contains("  1 entry  "));
        let link = Meta {
            name: "l".into(),
            mode: 0o120755,
            link: Some("a.md".into()),
            ..base.clone()
        };
        assert!(meta_line(&link, now).ends_with(" l -> a.md"));
        let rows = meta_rows(&base, now);
        assert_eq!(
            rows,
            ["a.md", "-rw-r--r--", "me staff", "1.5 KB", "Oct 23 14:10"]
        );
        assert_eq!(rows.len(), META_ROWS);
    }

    #[test]
    fn reads_a_real_file_folder_and_symlink() {
        let dir = std::env::temp_dir().join(format!("scribe-meta-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("f.txt"), "hello").unwrap();
        std::fs::write(dir.join("sub").join("x"), "").unwrap();
        std::os::unix::fs::symlink("f.txt", dir.join("ln")).unwrap();
        let file = read_meta(&dir.join("f.txt")).unwrap();
        assert_eq!(
            (file.name.as_str(), file.size, file.link.as_deref()),
            ("f.txt", 5, None)
        );
        // SAFETY: getuid has no preconditions.
        assert_eq!(file.owner, user_name(unsafe { libc::getuid() }));
        assert!(!file.owner.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(read_meta(&dir.join("sub")).unwrap().entries, Some(1));
        assert_eq!(
            read_meta(&dir.join("ln")).unwrap().link.as_deref(),
            Some("f.txt")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
