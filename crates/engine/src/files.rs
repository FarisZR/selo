//! Reading what is sent and placing what is received.

use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::proto::OfferFile;

/// Unfinished downloads live next to the finished ones, so completing a file
/// is a rename and never a copy.
pub const PARTIAL_DIR: &str = ".selo-partial";
const PARTIAL_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// Opens what only the platform can, by its `content://` address.
pub trait Platform: Send + Sync {
    /// Also gives the date that the provider shows for it, if any. Gives
    /// nothing once the file is gone.
    fn open(&self, uri: &str) -> Option<(File, Option<SystemTime>)>;
    /// No unfinished transfer needs this address any more.
    fn release(&self, uri: &str);
}

static PLATFORM: OnceLock<Box<dyn Platform>> = OnceLock::new();

/// Set this before starting an engine. Only the first call counts.
pub fn set_platform(platform: Box<dyn Platform>) {
    let _ = PLATFORM.set(platform);
}

/// The address, if only the platform can open this path.
fn uri(path: &Path) -> Option<&str> {
    path.to_str().filter(|p| p.starts_with("content://"))
}

/// Gives up access to `path`, if it is an address.
pub(crate) fn release(path: &Path) {
    if let (Some(uri), Some(platform)) = (uri(path), PLATFORM.get()) {
        platform.release(uri);
    }
}

/// A queued file can be edited in place or replaced before a restart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileVersion {
    size: u64,
    modified: Option<SystemTime>,
    /// Missing for `content://` addresses, as every open can show another.
    #[cfg(unix)]
    inode: Option<u64>,
    /// `modified` is the date that a provider shows.
    #[serde(default)]
    shown: bool,
}

impl FileVersion {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().ok().filter(|t| *t >= UNIX_EPOCH),
            #[cfg(unix)]
            inode: Some(std::os::unix::fs::MetadataExt::ino(meta)),
            shown: false,
        }
    }

    /// A provider can hand out a new temporary copy each time, and only the
    /// date it shows belongs to the file. For a local file that date can be
    /// out of date, so prefer the one of the file itself.
    fn of_uri(file: &File, date: Option<SystemTime>, picked: Option<&Self>) -> Result<Self> {
        let own = Self::of(&file.metadata()?);
        let secs = |t: Option<SystemTime>| t?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
        let shown = picked.map_or(secs(date) != secs(own.modified), |v| v.shown);
        Ok(Self {
            modified: if shown { date } else { own.modified },
            #[cfg(unix)]
            inode: None,
            shown,
            ..own
        })
    }

    pub fn check(&self, current: &Self, name: &str) -> Result<()> {
        if self != current {
            bail!("{name} changed. Send it again.");
        }
        Ok(())
    }
}

/// A file another app lent us. Its handle is all we have, and it is gone when
/// this process ends.
#[derive(Debug)]
struct Lent {
    file: File,
    /// The one copy for every recipient, made if any still wait at the end.
    copy: Mutex<Option<PathBuf>>,
}

/// Keep only a version and path for regular files. Even a large folder
/// should need just one open source per active transfer.
#[derive(Clone, Debug)]
pub struct Source {
    lent: Option<Arc<Lent>>,
    pub(crate) version: FileVersion,
    pub name: String,
    pub size: u64,
    pub mtime: Option<u64>,
    /// Set when the file can be reopened after a restart. On Android this
    /// can be a `content://` address.
    pub path: Option<PathBuf>,
}

impl Source {
    pub fn from_file(file: File, name: String, path: Option<PathBuf>) -> Result<Self> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            bail!("{name} is not a regular file");
        }
        let version = FileVersion::of(&meta);
        let lent = path.is_none().then(|| {
            Arc::new(Lent {
                file,
                copy: Default::default(),
            })
        });
        Ok(Self::new(version, name, path, lent))
    }

    /// A file that the [`Platform`] can open again.
    pub fn from_uri(
        file: &File,
        name: String,
        uri: String,
        modified: Option<SystemTime>,
    ) -> Result<Self> {
        let version = FileVersion::of_uri(file, modified, None)?;
        Ok(Self::new(version, name, Some(uri.into()), None))
    }

    fn new(
        version: FileVersion,
        name: String,
        path: Option<PathBuf>,
        lent: Option<Arc<Lent>>,
    ) -> Self {
        Self {
            size: version.size,
            mtime: version
                .modified
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            version,
            lent,
            name,
            path,
        }
    }

    /// Picks up a queued file after a restart.
    pub(crate) fn resume(
        path: PathBuf,
        name: String,
        version: Option<FileVersion>,
    ) -> Result<Self> {
        match version {
            // A cloud file may need the network to open. Sending checks it.
            Some(version) if uri(&path).is_some() => Ok(Self::new(version, name, Some(path), None)),
            version => {
                let source = Self::open(&path, name)?;
                if let Some(version) = version {
                    version.check(&source.version, &source.name)?;
                }
                Ok(source)
            }
        }
    }

    pub fn open(path: &Path, name: String) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("could not open {}", path.display()))?;
        Self::from_file(file, name, Some(path.to_owned()))
    }

    pub(crate) fn open_checked(&self) -> Result<File> {
        if let Some(uri) = self.path.as_deref().and_then(uri) {
            let (file, modified) = PLATFORM.get().and_then(|p| p.open(uri)).with_context(|| {
                let name = &self.name;
                format!("Could not open {name}. It may have been moved or deleted.")
            })?;
            let current = FileVersion::of_uri(&file, modified, Some(&self.version))?;
            self.version.check(&current, &self.name)?;
            return Ok(file);
        }
        let file = match (&self.path, &self.lent) {
            (Some(path), _) => File::open(path),
            (None, Some(lent)) => lent.file.try_clone(),
            (None, None) => bail!("Missing file path"),
        }
        .with_context(|| format!("Could not open {}", self.name))?;
        self.check_version(&file)?;
        Ok(file)
    }

    fn check_version(&self, file: &File) -> Result<()> {
        let meta = file
            .metadata()
            .with_context(|| format!("Could not read {}", self.name))?;
        self.version.check(&FileVersion::of(&meta), &self.name)
    }

    pub(crate) fn is_lent(&self) -> bool {
        self.lent.is_some()
    }

    /// Where this is stored, if anywhere. Lent files may have no copy yet.
    pub(crate) fn stored(&self) -> Option<PathBuf> {
        self.path
            .clone()
            .or_else(|| self.lent.as_ref()?.copy.lock().unwrap().clone())
    }

    /// The same file, no longer dependent on this process.
    pub(crate) fn saved(&self, dir: &Path) -> Result<Self> {
        let Some(lent) = &self.lent else {
            return Ok(self.clone());
        };
        let mut copy = lent.copy.lock().unwrap();
        if let Some(path) = copy.as_ref().filter(|p| p.exists()) {
            return Self::open(path, self.name.clone());
        }
        self.check_version(&lent.file)?;
        let mut reader = Positioned {
            file: &lent.file,
            at: 0,
        };
        let path = copy_to_spool(&mut reader, dir, &self.name, self.version.modified)?;
        self.check_version(&lent.file)?;
        *copy = Some(path.clone());
        Self::open(&path, self.name.clone())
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
