//! Reading what is sent and placing what is received.

use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::proto::OfferFile;

/// Unfinished downloads live next to the finished ones, so completing a file
/// is a rename and never a copy.
pub const PARTIAL_DIR: &str = ".selo-partial";
const PARTIAL_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// A queued file can be edited in place or replaced before a restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileVersion {
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    inode: u64,
}

impl FileVersion {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().ok().filter(|t| *t >= UNIX_EPOCH),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(meta),
        }
    }

    pub fn check(&self, current: &Self, name: &str) -> Result<()> {
        if self != current {
            bail!("{name} changed. Send it again.");
        }
        Ok(())
    }
}

/// Keep only a version and path for regular files. Even a large folder
/// should need just one open source per active transfer.
#[derive(Debug)]
pub struct Source {
    borrowed: Option<File>,
    pub(crate) version: FileVersion,
    pub name: String,
    pub size: u64,
    pub mtime: Option<u64>,
    /// Set when the file can be reopened after a restart.
    pub path: Option<PathBuf>,
}

impl Source {
    pub fn from_file(file: File, name: String, path: Option<PathBuf>) -> Result<Self> {
        let meta = file.metadata()?;
        if !meta.is_file() && (path.is_some() || meta.is_dir()) {
            bail!("{name} is not a regular file");
        }
        let version = FileVersion::of(&meta);
        let mtime = version
            .modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        Ok(Self {
            size: version.size,
            version,
            borrowed: path.is_none().then_some(file),
            name,
            mtime,
            path,
        })
    }

    pub fn open(path: &Path, name: String) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("could not open {}", path.display()))?;
        Self::from_file(file, name, Some(path.to_owned()))
    }

    /// The same selection for another receiver.
    pub fn try_clone(&self) -> Result<Self> {
        Ok(Self {
            borrowed: self.borrowed.as_ref().map(File::try_clone).transpose()?,
            version: self.version.clone(),
            name: self.name.clone(),
            size: self.size,
            mtime: self.mtime,
            path: self.path.clone(),
        })
    }

    pub(crate) fn open_checked(&self) -> Result<File> {
        let path = self.path.as_ref().context("Missing file path")?;
        let file = File::open(path).with_context(|| format!("Could not open {}", self.name))?;
        self.check_version(&file)?;
        Ok(file)
    }

    pub(crate) fn check_version(&self, file: &File) -> Result<()> {
        let meta = file
            .metadata()
            .with_context(|| format!("Could not read {}", self.name))?;
        self.version.check(&FileVersion::of(&meta), &self.name)
    }

    /// A provider may withdraw the handle as soon as the share closes.
    pub(crate) fn retain(&mut self, dir: &Path) -> Result<()> {
        let mut file = self.borrowed.take().context("Missing file handle")?;
        let path = if file.metadata()?.is_file() {
            self.check_version(&file)?;
            let mut reader = Positioned { file: &file, at: 0 };
            let path = copy_to_spool(&mut reader, dir, &self.name, self.version.modified)?;
            self.check_version(&file)?;
            if reader.at != self.size {
                bail!("{} changed. Send it again.", self.name);
            }
            path
        } else {
            // Pipes from cloud providers are sequential and have no known length.
            spool(&mut file, dir, &self.name)?
        };
        *self = Self::open(&path, self.name.clone())?;
        Ok(())
    }

    /// Gives one recipient its own entry for a saved file in `dir`, so that
    /// finishing one transfer never removes another's source.
    pub(crate) fn keep_own(&mut self, dir: &Path, index: usize) -> Result<()> {
        let link = dir.join(index.to_string());
        let path = self.path.as_ref().context("Missing file path")?;
        if std::fs::hard_link(path, &link).is_ok() {
            self.path = Some(link);
            return Ok(());
        }
        // Android forbids hard links, even in an app's own storage.
        let mut file = self.open_checked()?;
        let copy = copy_to_spool(&mut file, dir, &self.name, self.version.modified)?;
        self.check_version(&file)?;
        *self = Self::open(&copy, self.name.clone())?;
        Ok(())
    }

    pub fn offer(&self) -> OfferFile {
        OfferFile {
            path: self.name.clone(),
            size: self.size,
            mtime: self.mtime,
        }
    }
}

/// Opens files and walks folders. Symbolic links inside folders are skipped.
pub fn collect(paths: &[PathBuf]) -> Result<Vec<Source>> {
    let mut out = Vec::new();
    for path in paths {
        let path = std::path::absolute(path)?;
        let name = path
            .file_name()
            .with_context(|| format!("cannot send {}", path.display()))?
            .to_string_lossy()
            .into_owned();
        if path.is_dir() {
            walk(&path, &name, &mut out)?;
        } else {
            out.push(Source::open(&path, name)?);
        }
    }
    if out.is_empty() {
        bail!("there are no files to send");
    }
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<Source>) -> Result<()> {
    let mut entries = std::fs::read_dir(dir)
        .with_context(|| format!("could not read {}", dir.display()))?
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let kind = entry.file_type()?;
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if kind.is_dir() {
            walk(&entry.path(), &name, out)?;
        } else if kind.is_file() {
            out.push(Source::open(&entry.path(), name)?);
        }
    }
    Ok(())
}

struct Positioned<'a> {
    file: &'a File,
    at: u64,
}

impl std::io::Read for Positioned<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = read_at(self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

/// Reads at an absolute position so retries never depend on a shared cursor.
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_at(file, buf, offset);
    #[cfg(windows)]
    return std::os::windows::fs::FileExt::seek_read(file, buf, offset);
}

/// Copies something that is not a plain file (a pipe from a content provider)
/// or that will not outlive this process into `dir`.
pub fn spool(reader: &mut dyn Read, dir: &Path, name: &str) -> Result<PathBuf> {
    copy_to_spool(reader, dir, name, None)
}

fn copy_to_spool(
    reader: &mut dyn Read,
    dir: &Path,
    name: &str,
    modified: Option<SystemTime>,
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut n = 0;
    let (path, mut file) = loop {
        let path = dir.join(format!("{n}-{}", sanitize(name)?.replace('/', "_")));
        match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                if let Some(time) = modified {
                    let _ = file.set_modified(time);
                }
                file.sync_all()?;
                return Ok(path);
            }
            Ok(n) => file.write_all(&buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Turns a peer-supplied path into one that stays inside the download folder
/// and is valid on every platform.
pub fn sanitize(path: &str) -> Result<String> {
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        let clean: String = part
            .chars()
            .map(|c| {
                if c.is_control() || r#"<>:"|?*"#.contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let clean = clean.trim_end_matches(['.', ' ']).trim_start();
        if clean.is_empty() {
            // Also covers "." and "..".
            continue;
        }
        #[cfg(windows)]
        if windows_device(clean) {
            parts.push(format!("_{}", shorten(clean, 199)));
            continue;
        }
        parts.push(shorten(clean, 200));
    }
    if parts.is_empty() {
        bail!("a file has no usable name");
    }
    Ok(parts.join("/"))
}

// Even with an extension, Windows treats these names as devices in any folder.
#[cfg(any(windows, test))]
fn windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn shorten(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_owned();
    }
    let (stem, ext) = split_ext(name);
    let ext = if ext.len() > 20 { "" } else { ext };
    let mut end = max - ext.len();
    while !stem.is_char_boundary(end.min(stem.len())) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end.min(stem.len())])
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

pub fn partial_dir(download_dir: &Path, id: &str) -> PathBuf {
    download_dir.join(PARTIAL_DIR).join(id)
}

/// Moves finished files into place. Existing files are never overwritten: the
/// new top-level name gets a number instead. Returns the top-level results.
pub fn commit(download_dir: &Path, partial: &Path, files: &[OfferFile]) -> Result<Vec<PathBuf>> {
    // Two transfers can finish together and pick the same free name before
    // either rename. Only serialize the final moves, never the downloads.
    static MOVES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _moves = MOVES.lock().unwrap();
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let name = sanitize(&file.path)?;
        let (top, rest) = match name.split_once('/') {
            Some((top, rest)) => (top, Some(rest)),
            None => (name.as_str(), None),
        };
        let existing = rest
            .and_then(|_| roots.iter().find(|(t, _)| t == top))
            .map(|(_, p)| p.clone());
        let root = match existing {
            Some(root) => root,
            None => {
                let root = free_name(download_dir, top, rest.is_some());
                roots.push((
                    if rest.is_some() {
                        top.to_owned()
                    } else {
                        String::new()
                    },
                    root.clone(),
                ));
                root
            }
        };
        let target = match rest {
            Some(rest) => {
                let target = root.join(rest);
                std::fs::create_dir_all(target.parent().context("no parent folder")?)?;
                if target.exists() {
                    free_name(
                        target.parent().context("no parent folder")?,
                        &target.file_name().context("no name")?.to_string_lossy(),
                        false,
                    )
                } else {
                    target
                }
            }
            None => root,
        };
        let from = partial.join(index.to_string());
        std::fs::rename(&from, &target)
            .with_context(|| format!("could not save {}", target.display()))?;
    }
    let _ = std::fs::remove_dir_all(partial);
    let _ = std::fs::remove_dir(download_dir.join(PARTIAL_DIR));
    Ok(roots.into_iter().map(|(_, path)| path).collect())
}

fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = if is_dir { (name, "") } else { split_ext(name) };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("unbounded range")
}

/// Drops downloads whose sender never came back.
pub fn clean_partials(download_dir: &Path) {
    let dir = download_dir.join(PARTIAL_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > PARTIAL_MAX_AGE);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Free bytes on the filesystem holding `dir`, if the platform says.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    return rustix::fs::statvfs(dir)
        .ok()
        .map(|s| s.f_bavail.saturating_mul(s.f_frsize));
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_device_names_include_extensions_and_directory_components() {
        for name in ["aux.txt", "Nul .jpg", "PRN", "Com9.log", "lpt².tar.gz"] {
            assert!(windows_device(name));
        }
        for name in ["console", "COM10.txt", "auxiliary", "report.nul"] {
            assert!(!windows_device(name));
        }
        #[cfg(windows)]
        assert_eq!(sanitize("con/file/aux.txt").unwrap(), "_con/file/_aux.txt");
    }

    #[test]
    fn recipients_get_their_own_copy_where_links_fail() {
        let home = tempfile::tempdir().unwrap();
        let original = home.path().join("photo.jpg");
        std::fs::write(&original, b"photo").unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let file = File::options().write(true).open(&original).unwrap();
        file.set_modified(time).unwrap();
        let mut source = Source::open(&original, "photo.jpg".into()).unwrap();
        // An existing entry makes the link fail, as Android always does.
        let dir = home.path().join("spool");
        std::fs::create_dir_all(dir.join("0")).unwrap();
        source.keep_own(&dir, 0).unwrap();

        std::fs::remove_file(&original).unwrap();
        let copy = source.open_checked().unwrap();
        assert_eq!(copy.metadata().unwrap().modified().unwrap(), time);
        assert_eq!(std::io::read_to_string(copy).unwrap(), "photo");
    }

    #[test]
    fn hostile_paths_stay_inside() {
        assert_eq!(sanitize("../../etc/passwd").unwrap(), "etc/passwd");
        assert_eq!(sanitize("/abs/file").unwrap(), "abs/file");
        assert_eq!(sanitize("a\\..\\b.txt").unwrap(), "a/b.txt");
        assert_eq!(sanitize("what?.txt").unwrap(), "what_.txt");
        assert!(sanitize("..").is_err());
        assert!(sanitize("").is_err());
        let long = format!("{}.jpeg", "ü".repeat(300));
        let short = sanitize(&long).unwrap();
        assert!(short.len() <= 200 && short.ends_with(".jpeg"));
    }

    fn offer(path: &str) -> OfferFile {
        OfferFile {
            path: path.into(),
            size: 1,
            mtime: Some(1_000_000_000),
        }
    }

    #[test]
    fn simultaneous_downloads_keep_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(2);
        let save = |id: &str| {
            let partial = partial_dir(dir.path(), id);
            std::fs::create_dir_all(&partial).unwrap();
            std::fs::write(partial.join("0"), id).unwrap();
            start.wait();
            let saved = commit(dir.path(), &partial, &[offer("report.txt")]).unwrap();
            saved[0].clone()
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(|| save("a"));
            let second = save("b");
            let first = first.join().unwrap();
            assert_ne!(first, second);
            assert_eq!(std::fs::read(first).unwrap(), b"a");
            assert_eq!(std::fs::read(second).unwrap(), b"b");
        });
    }

    #[test]
    fn commit_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "old").unwrap();
        std::fs::create_dir(dir.path().join("trip")).unwrap();
        let partial = partial_dir(dir.path(), "t1");
        std::fs::create_dir_all(&partial).unwrap();
        let files = [
            offer("a.txt"),
            offer("trip/1.jpg"),
            offer("trip/day 2/2.jpg"),
            offer("a.txt"),
        ];
        for i in 0..files.len() {
            std::fs::write(partial.join(i.to_string()), i.to_string()).unwrap();
        }
        let saved = commit(dir.path(), &partial, &files).unwrap();
        let read = |p: &str| std::fs::read_to_string(dir.path().join(p)).unwrap();
        assert_eq!(read("a.txt"), "old");
        assert_eq!(read("a (1).txt"), "0");
        assert_eq!(read("trip (1)/1.jpg"), "1");
        assert_eq!(read("trip (1)/day 2/2.jpg"), "2");
        assert_eq!(read("a (2).txt"), "3");
        assert_eq!(saved.len(), 3);
        assert!(!dir.path().join(PARTIAL_DIR).exists());
    }
}
