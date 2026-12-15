//! Deployment input, loaded once before agents can use their workspace.
//! Keep paths, JSON and file contents out of startup errors and tool snapshots.
use super::R;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Component, Path},
};

const LIMIT: u64 = 1 << 20;
const INVALID: &str = "invalid LOOM_HOST_TOOLS_FILE: expected a trusted absolute regular file outside HOME (UTF-8, at most 1 MiB)";

pub(super) fn read(
    home: &Path,
    inline: Option<OsString>,
    file: Option<OsString>,
) -> R<Option<String>> {
    match (inline, file) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => {
            Err("LOOM_HOST_TOOLS_JSON and LOOM_HOST_TOOLS_FILE are mutually exclusive".into())
        }
        (Some(value), None) => value
            .into_string()
            .map(Some)
            .map_err(|_| "invalid LOOM_HOST_TOOLS_JSON".into()),
        (None, Some(path)) => read_file(home, Path::new(&path))
            .map(Some)
            .map_err(|_| INVALID.into()),
    }
}

fn reject() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn read_file(home: &Path, path: &Path) -> io::Result<String> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|part| part == Component::ParentDir)
    {
        return Err(reject());
    }
    let file = open_trusted(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT || path.canonicalize()?.starts_with(home) {
        return Err(reject());
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 != meta.len() {
        return Err(reject());
    }
    Ok(text)
}

#[cfg(unix)]
fn open_trusted(path: &Path) -> io::Result<File> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
    use std::os::unix::fs::MetadataExt;

    let uid = rustix::process::geteuid().as_raw();
    let mut dir = File::open("/")?;
    let mut parts = path.components().skip(1).peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        let last = parts.peek().is_none();
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = if last {
            let stat = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(reject());
            }
            File::from(openat(&dir, name, flags, Mode::empty())?)
        } else {
            File::from(openat(
                &dir,
                name,
                flags | OFlags::DIRECTORY,
                Mode::empty(),
            )?)
        };
        let m = file.metadata()?;
        // A sticky parent such as /tmp permits a private launch directory.
        if (m.uid() != uid && m.uid() != 0)
            || (m.mode() & 0o022 != 0 && (last || m.mode() & 0o1000 == 0))
        {
            return Err(reject());
        }
        if last {
            if !m.is_file() || m.nlink() != 1 {
                return Err(reject());
            }
            return Ok(file);
        }
        dir = file;
    }
    Err(reject())
}

#[cfg(windows)]
fn open_trusted(path: &Path) -> io::Result<File> {
    use std::{
        fs::OpenOptions,
        os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::Prefix,
    };
    use windows_sys::Win32::{
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            GetDriveTypeW, GetFileInformationByHandle,
        },
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK},
    };

    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(reject());
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(reject());
    };
    let root = [drive as u16, 58, 92, 0];
    // SAFETY: root is a NUL-terminated UTF-16 drive root.
    if !matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_RAMDISK
    ) {
        return Err(reject());
    }
    let mut current = Path::new(prefix.as_os_str()).to_path_buf();
    current.push("\\");
    let mut parents = Vec::new();
    let mut parts = parts.skip(1).peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        let name = part.to_str().ok_or_else(reject)?;
        let base = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.contains(':')
            || name.ends_with([' ', '.'])
            || matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|p| {
                base.strip_prefix(p)
                    .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
            })
        {
            return Err(reject());
        }
        current.push(part);
        // Pin every parent against replacement until the file has been opened.
        let last = parts.peek().is_none();
        let mut options = OpenOptions::new();
        if last {
            options
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        } else {
            options
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        }
        let file = options.open(&current)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(reject());
        }
        if last {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the file outlives the call and info is a valid writable struct.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
                || info.nNumberOfLinks != 1
            {
                return Err(reject());
            }
            return Ok(file);
        }
        if !metadata.is_dir() {
            return Err(reject());
        }
        parents.push(file);
    }
    Err(reject())
}

#[cfg(not(any(windows, unix)))]
fn open_trusted(_: &Path) -> io::Result<File> {
    Err(reject())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::host_tools::HostTools;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = if cfg!(windows) {
            dir.path().to_path_buf()
        } else {
            dir.path().canonicalize().unwrap()
        };
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        }
        (dir, home.canonicalize().unwrap(), root.join("tools.json"))
    }

    #[test]
    fn one_source_at_most() {
        let (dir, home, path) = fixture();
        assert!(read(&home, None, None).unwrap().is_none());
        assert_eq!(read(&home, Some("[]".into()), None).unwrap().unwrap(), "[]");
        // An explicitly empty variable is still a conflicting source.
        assert!(read(&home, Some(OsString::new()), Some(path.into())).is_err());
        assert!(read(&home, Some("[]".into()), Some(OsString::new())).is_err());
        assert!(read(&home, None, Some(OsString::new())).is_err());
        drop(dir);
    }

    #[test]
    fn accepts_large_registration_without_leaking_secrets_or_changing_revision() {
        let (_dir, home, path) = fixture();
        let value = serde_json::json!([{"owner":"one","token_env":"HOST_SECRET",
        "url":"http://127.0.0.1:7090/internal/tools", "tools":[
            {"id":"demo.test","description":"目录".repeat(18000),"input_schema":{"type":"object"}}
        ]}])
        .to_string();
        fs::write(&path, &value).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let loaded = read(&home, None, Some(path.clone().into()))
            .unwrap()
            .unwrap();
        fs::remove_file(path).unwrap();
        let env = |name: &str| (name == "HOST_SECRET").then(|| "private-test-token".to_owned());
        let file = HostTools::parse(&loaded, env).unwrap();
        let inline = HostTools::parse(&value, env).unwrap();
        let key = ("one".into(), "demo.test".into());
        let descriptor = &file.0[&key].descriptor;
        assert_eq!(*descriptor, inline.0[&key].descriptor);
        for secret in ["HOST_SECRET", "private-test-token", "http://127.0.0.1"] {
            assert!(!descriptor.to_string().contains(secret));
        }
    }

    #[test]
    fn rejects_untrusted_paths_and_unbounded_data() {
        let (_dir, home, path) = fixture();
        let root = path.parent().unwrap();
        let rejected =
            |p: &Path| assert_eq!(read(&home, None, Some(p.into())).unwrap_err(), INVALID);
        rejected(Path::new("tools.json"));
        rejected(root);
        rejected(&path);
        let inside = root.join("home/tools.json");
        fs::write(&inside, "[]").unwrap();
        rejected(&inside);
        fs::write(&path, "[]").unwrap();
        rejected(&root.join("home/../tools.json"));
        let link = root.join("alias");
        fs::hard_link(&path, &link).unwrap();
        rejected(&link);
        rejected(&path);
        fs::remove_file(&link).unwrap();
        fs::write(&path, [255u8]).unwrap();
        rejected(&path);
        fs::write(&path, vec![b' '; LIMIT as usize + 1]).unwrap();
        rejected(&path);
        #[cfg(windows)]
        for name in [
            r"\\node\share\tools.json",
            r"\\?\C:\tools.json",
            r"C:\NUL",
            r"C:\CONOUT$",
            r"C:\tools.json:alt",
            r"C:tools.json",
        ] {
            rejected(Path::new(name));
        }
    }

    #[cfg(unix)]
    #[test]
    fn no_follow_and_no_untrusted_writers() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_dir, home, path) = fixture();
        let root = path.parent().unwrap();
        fs::write(&path, "[]").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(read_file(&home, &path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = root.join("alias");
        symlink(&path, &alias).unwrap();
        assert!(read_file(&home, &alias).is_err());
        let dir = root.join("dir");
        symlink(root, &dir).unwrap();
        assert!(read_file(&home, &dir.join("tools.json")).is_err());
        fs::set_permissions(root, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(read_file(&home, &path).is_err());
    }
}
