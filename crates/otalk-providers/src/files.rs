//! A folder grant covers the ordinary files directly inside one folder.
//! Open each entry through its parent handle before trusting the index.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

use olo_file_index::{Index, best, rank};
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Approval, Error, Grant, Kind, MAX_BYTES, MAX_ROWS, Request, Result, Row, id};

/// A rename keeps this identity. If the filesystem has no birth time,
/// do not let a reused inode silently take over a saved project link.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Node {
    device: u64,
    inode: u64,
    born: u128,
}

impl Node {
    fn of(meta: &Metadata) -> Result<Self> {
        let born = meta.created()?.duration_since(UNIX_EPOCH).map_err(|_| Error::Unavailable)?.as_nanos();
        Ok(Self { device: meta.dev(), inode: meta.ino(), born })
    }
}

pub(crate) struct Directory {
    pub path: PathBuf,
    pub node: Node,
    pub fd: File,
}

fn entered(fd: &File, name: &Path, flags: OFlags) -> Result<File> {
    openat2(fd, name, flags | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS).map(File::from).map_err(|e| match e {
        rustix::io::Errno::LOOP | rustix::io::Errno::XDEV => Error::Denied,
        _ => std::io::Error::from(e).into(),
    })
}

pub(crate) fn held(fd: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

impl Directory {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Invalid);
        }
        let fd = File::from(open(path, OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(std::io::Error::from)?);
        Ok(Self { node: Node::of(&fd.metadata()?)?, path: path.into(), fd })
    }

    pub fn verify(&self) -> Result<()> {
        let here = Self::open(&self.path).map_err(|e| if e == Error::Denied { e } else { Error::Unavailable })?;
        if here.node != self.node {
            return Err(Error::Replaced);
        }
        Ok(())
    }

    pub fn child(&self, name: &str) -> Result<Self> {
        if name.starts_with('.') || Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
            return Err(Error::Denied);
        }
        let fd = entered(&self.fd, Path::new(name), OFlags::DIRECTORY)?;
        Ok(Self { node: Node::of(&fd.metadata()?)?, path: self.path.join(name), fd })
    }

    pub fn file(&self, name: &Path) -> Result<File> {
        let handle = entered(&self.fd, name, OFlags::PATH)?;
        let meta = handle.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(Error::Denied);
        }
        Ok(File::open(held(&handle))?)
    }

    pub fn entries(&self) -> Result<fs::ReadDir> {
        Ok(fs::read_dir(held(&self.fd))?)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    directory: Node,
    file: Node,
    pub name: String,
    pub bytes: u64,
    pub modified_ns: i128,
}

impl Document {
    pub fn id(&self) -> String {
        id((self.directory, self.file))
    }
}

/// The project keeps the original reference until someone explicitly
/// accepts a move or replaces a link.
#[derive(Clone, Serialize, Deserialize)]
pub struct ProjectLink {
    pub project: String,
    pub target: Document,
}

#[derive(PartialEq, Eq)]
pub enum Location {
    Here(Document),
    Moved(Document),
    Missing,
    Replaced,
}

/// Olo's watcher reports the directory alone when it loses events.
#[derive(Default)]
struct Changes {
    rescan: bool,
    names: BTreeSet<PathBuf>,
}

pub struct Folder {
    dir: Directory,
    changes: Arc<Mutex<Changes>>,
    grant: Grant,
    index: Index,
    files: BTreeMap<PathBuf, Document>,
}

impl Folder {
    pub fn open(approval: Approval, path: &Path) -> Result<Self> {
        Ok(Self {
            dir: Directory::open(path)?,
            changes: Arc::new(Mutex::new(Changes { rescan: true, ..Changes::default() })),
            grant: Grant::new(approval, Kind::Document, false),
            index: Index::default(),
            files: BTreeMap::new(),
        })
    }

    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    pub fn watch(&self, request: &Request, changed: impl Fn() + Send + Sync + 'static) -> Result<()> {
        let dir = self.dir.path.clone();
        let changes = self.changes.clone();
        changes.lock().map_err(|_| Error::Unavailable)?.rescan = true;
        self.grant.watch(request, vec![dir.clone()], move |paths| {
            let mut pending = changes.lock().unwrap_or_else(|e| e.into_inner());
            let mut named = false;
            for path in paths {
                if path.parent() != Some(&dir) {
                    continue;
                }
                named = true;
                if !pending.rescan
                    && let Some(name) = path.file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.'))
                {
                    pending.names.insert(name.into());
                    if pending.names.len() > MAX_ROWS {
                        pending.rescan = true;
                        pending.names.clear();
                    }
                }
            }
            if !named {
                pending.rescan = true;
            }
            if pending.rescan || !pending.names.is_empty() {
                drop(pending);
                changed();
            }
        })
    }

    fn checked(&self, path: &Path) -> Result<(Document, File)> {
        if path.file_name() != Some(path.as_os_str()) {
            return Err(Error::Denied);
        }
        let fd = self.dir.file(path)?;
        let meta = fd.metadata()?;
        let doc = Document {
            directory: self.dir.node,
            file: Node::of(&meta)?,
            name: path.to_str().ok_or(Error::Invalid)?.into(),
            bytes: meta.len(),
            modified_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
        };
        Ok((doc, fd))
    }

    /// Rebuild after reconnect or a known gap. Watch before the first
    /// refresh so changes made during the scan stay in the queue.
    pub fn refresh(&mut self, request: &Request) -> Result<()> {
        self.update(request, true)
    }

    /// Consume one burst of watch events. An overflow, a missing watch
    /// or a replaced directory requires a fresh listing.
    pub fn sync(&mut self, request: &Request) -> Result<()> {
        self.update(request, false)
    }

    fn update(&mut self, request: &Request, full: bool) -> Result<()> {
        self.grant.clone().refresh(request, || {
            self.dir.verify()?;
            let changes = std::mem::take(&mut *self.changes.lock().map_err(|_| Error::Unavailable)?);
            let covered = self.grant.access(|s| s.watch.as_ref().is_some_and(|w| w.covers(&self.dir.path)))?;
            let result = (|| {
                if full || changes.rescan || !covered {
                    self.files.clear();
                    self.index.files.clear();
                    // Index::walk would enter subfolders outside the grant.
                    for entry in self.dir.entries()? {
                        self.grant.check(request)?;
                        let entry = entry?;
                        let name = PathBuf::from(entry.file_name());
                        if entry.file_type()?.is_file() && name.to_str().is_some_and(|n| !n.starts_with('.')) {
                            self.recheck(name)?;
                            request.progress(self.files.len());
                        }
                    }
                } else if changes.names.is_empty() {
                    return self.grant.check(request);
                } else {
                    for name in changes.names {
                        self.grant.check(request)?;
                        self.recheck(name)?;
                    }
                }
                self.dir.verify()?;
                let rows = self.files.values().map(|d| Row { id: d.id(), body: json!({"name": d.name, "bytes": d.bytes}) }).collect();
                self.grant.publish(request, rows)
            })();
            if result.is_err() {
                self.files.clear();
                self.index.files.clear();
                self.changes.lock().unwrap_or_else(|e| e.into_inner()).rescan = true;
            }
            result
        })
    }

    fn recheck(&mut self, name: PathBuf) -> Result<()> {
        match self.checked(&name) {
            Ok((doc, _)) => {
                self.index.files.insert(name.clone());
                self.files.insert(name, doc);
                if self.files.len() > MAX_ROWS {
                    return Err(Error::Limit);
                }
            }
            Err(Error::Missing | Error::Denied) => {
                self.index.files.remove(&name);
                self.files.remove(&name);
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    pub fn find(&self, request: &Request, query: &str, most: usize) -> Result<Vec<Document>> {
        self.grant.begin(request)?;
        self.dir.verify()?;
        if query.len() > 1024 {
            return Err(Error::Limit);
        }
        let words = rank::words(query);
        let paths = if words.is_empty() { self.index.files.iter().take(most).collect() } else { best(&self.index.files, &words, most.min(MAX_ROWS)) };
        let mut found = Vec::new();
        for path in paths {
            self.grant.check(request)?;
            if let Ok((doc, _)) = self.checked(path)
                && self.files.get(path).is_some_and(|old| old.file == doc.file)
            {
                found.push(doc);
            }
        }
        self.grant.check(request)?;
        Ok(found)
    }

    /// Resolve against the folder itself. Looking up a saved link also
    /// recovers a move missed while the app wasn't watching.
    pub fn resolve(&mut self, request: &Request, link: &ProjectLink) -> Result<Location> {
        if link.target.directory != self.dir.node {
            return Err(Error::Denied);
        }
        self.refresh(request)?;
        let result = match self.files.values().find(|d| d.file == link.target.file) {
            Some(doc) if doc.name == link.target.name => Location::Here(doc.clone()),
            Some(doc) => Location::Moved(doc.clone()),
            None if self.files.contains_key(Path::new(&link.target.name)) => Location::Replaced,
            None => Location::Missing,
        };
        self.grant.check(request)?;
        Ok(result)
    }

    pub fn read(&self, request: &Request, doc: &Document) -> Result<Vec<u8>> {
        self.grant.begin(request)?;
        self.dir.verify()?;
        if doc.directory != self.dir.node || doc.name.starts_with('.') {
            return Err(Error::Denied);
        }
        let (actual, fd) = self.checked(Path::new(&doc.name))?;
        if actual.file != doc.file {
            return Err(Error::Replaced);
        }
        if actual != *doc {
            return Err(Error::Conflict);
        }
        let mut bytes = Vec::new();
        fd.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        if self.checked(Path::new(&doc.name))?.0 != actual {
            return Err(Error::Conflict);
        }
        self.grant.check(request)?;
        Ok(bytes)
    }
}
