//! Scanning a folder on a worker thread into a tree the window draws
//! while it grows. Sizes are what files take on disk (allocated blocks,
//! so sparse files count what they use), hard links count once, and the
//! scan stays on one file system (`volumes::Mounts`).

use olo_sync::{Mutex, RwLock};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    ops::Range,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::volumes::Mounts;

pub type NodeId = u32;
pub const ROOT: NodeId = 0;

/// The scan and the last check on the worker both look at the entry itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    device: u64,
    inode: u64,
    pub directory: bool,
}

impl Identity {
    pub(super) fn of(meta: &std::fs::Metadata) -> Self {
        Self { device: meta.dev(), inode: meta.ino(), directory: meta.is_dir() }
    }

    pub fn verify(self, path: &Path) -> std::io::Result<()> {
        if self == Self::of(&std::fs::symlink_metadata(path)?) { Ok(()) } else { Err(std::io::Error::from_raw_os_error(libc::ESTALE)) }
    }
}

#[derive(Debug)]
pub struct Node {
    pub name: Box<str>,
    /// Bytes on disk, with everything inside for a folder.
    pub size: u64,
    pub parent: NodeId,
    pub dir: bool,
    /// Files inside (a folder), or 1.
    pub files: u64,
    // One range of child IDs per folder leaves room for the scan identity.
    children: Range<NodeId>,
    device: u64,
    inode: u64,
    /// A folder the scan couldn't read (its size is a floor).
    pub unreadable: bool,
    /// Moved to the Trash or deleted since: left out everywhere.
    pub gone: bool,
}

impl Node {
    pub fn identity(&self) -> Identity {
        Identity { device: self.device, inode: self.inode, directory: self.dir }
    }

    fn range(&self) -> Range<usize> {
        self.children.start as usize..self.children.end as usize
    }
}

#[derive(Debug, Default)]
pub struct Tree {
    // The scanner appends each folder in one batch. Sorting changes only
    // the order within its range. Undo reuses the original node IDs.
    order: Vec<NodeId>,
    // Only names that lost bytes in the display label need a second copy.
    raw_names: HashMap<NodeId, Box<OsStr>>,
    pub nodes: Vec<Node>,
    pub root: PathBuf,
    /// Bumped by every change, so views know to sort again.
    pub generation: u64,
    /// Children are in order of size (the scan has finished).
    pub sorted: bool,
}

impl Tree {
    pub fn new(root: &Path) -> Tree {
        let name = root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let node = Node { name: name.into(), size: 0, parent: ROOT, dir: true, files: 0, children: 0..0, device: 0, inode: 0, unreadable: false, gone: false };
        Tree { nodes: vec![node], root: root.to_path_buf(), ..Default::default() }
    }

    fn set_children(&mut self, parent: NodeId, children: impl IntoIterator<Item = NodeId>) {
        let first = self.order.len() as NodeId;
        self.order.extend(children);
        self.nodes[parent as usize].children = first..self.order.len() as NodeId;
    }

    fn direct(&self, id: NodeId) -> &[NodeId] {
        &self.order[self.nodes[id as usize].range()]
    }

    fn sort_children(&mut self, id: NodeId) {
        self.order[self.nodes[id as usize].range()].sort_by(|&a, &b| self.nodes[b as usize].size.cmp(&self.nodes[a as usize].size));
    }

    #[cfg(test)]
    pub(crate) fn sample(root: &Path, entries: impl IntoIterator<Item = (String, u64, bool, NodeId)>) -> Self {
        let mut tree = Self::new(root);
        let mut folders = vec![Vec::new()];
        for (name, size, dir, parent) in entries {
            let id = tree.nodes.len() as NodeId;
            folders[parent as usize].push(id);
            folders.push(Vec::new());
            tree.nodes.push(Node { name: name.into(), size, parent, dir, files: 1, children: 0..0, device: 1, inode: id as u64, unreadable: false, gone: false });
        }
        for (id, children) in folders.into_iter().enumerate() {
            tree.set_children(id as NodeId, children);
        }
        tree.nodes[ROOT as usize].size = tree.direct(ROOT).iter().map(|&c| tree.nodes[c as usize].size).sum();
        tree
    }

    fn file_name(&self, id: NodeId) -> &OsStr {
        self.raw_names.get(&id).map(Box::as_ref).unwrap_or_else(|| OsStr::new(&*self.nodes[id as usize].name))
    }

    pub fn set_name(&mut self, id: NodeId, name: &OsStr) {
        let (label, raw) = split_name(name.to_owned());
        self.nodes[id as usize].name = label;
        if let Some(raw) = raw {
            self.raw_names.insert(id, raw);
        } else {
            self.raw_names.remove(&id);
        }
    }

    pub fn path(&self, mut id: NodeId) -> PathBuf {
        let mut parts = Vec::new();
        while id != ROOT {
            parts.push(self.file_name(id));
            id = self.nodes[id as usize].parent;
        }
        let mut p = self.root.clone();
        for part in parts.iter().rev() {
            p.push(part);
        }
        p
    }

    /// The node at `path`, if the scan has reached it.
    pub fn find(&self, path: &Path) -> Option<NodeId> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let mut id = ROOT;
        for part in rest.components() {
            id = *self.direct(id).iter().find(|&&c| !self.nodes[c as usize].gone && self.file_name(c) == part.as_os_str())?;
        }
        Some(id)
    }

    pub fn present(&self, mut id: NodeId) -> bool {
        loop {
            let Some(node) = self.nodes.get(id as usize) else { return false };
            if node.gone {
                return false;
            }
            if id == ROOT {
                return true;
            }
            id = node.parent;
        }
    }

    pub fn is_inside(&self, id: NodeId, folder: NodeId) -> bool {
        let mut at = id;
        loop {
            if at == folder {
                return true;
            }
            if at == ROOT {
                return false;
            }
            at = self.nodes[at as usize].parent;
        }
    }

    /// What's in `id`, largest first, leaving out anything smaller than
    /// `min` bytes.
    pub fn children(&self, id: NodeId, min: u64) -> Vec<NodeId> {
        let mut out: Vec<NodeId> = self.direct(id).iter().copied().filter(|&c| !self.nodes[c as usize].gone && self.nodes[c as usize].size >= min).collect();
        if !self.sorted {
            out.sort_by(|&a, &b| self.nodes[b as usize].size.cmp(&self.nodes[a as usize].size));
        }
        out
    }

    /// Take `id` out: it was moved to the Trash or deleted.
    pub fn remove(&mut self, id: NodeId) {
        if id == ROOT || self.nodes[id as usize].gone {
            return;
        }
        let (size, files) = (self.nodes[id as usize].size, self.nodes[id as usize].files);
        self.nodes[id as usize].gone = true;
        let mut at = self.nodes[id as usize].parent;
        let mut above = Vec::new();
        loop {
            let n = &mut self.nodes[at as usize];
            n.size = n.size.saturating_sub(size);
            n.files = n.files.saturating_sub(files);
            above.push(at);
            if at == ROOT {
                break;
            }
            at = n.parent;
        }
        // Smaller now, so in a new place among their neighbours.
        if self.sorted {
            for a in above {
                self.sort_children(a);
            }
        }
        self.generation += 1;
    }

    /// Put `id` back in (taken out by `remove`, then put back from the
    /// Trash where it was).
    pub fn put_back(&mut self, id: NodeId) {
        if id == ROOT || !self.nodes[id as usize].gone {
            return;
        }
        let (size, files) = (self.nodes[id as usize].size, self.nodes[id as usize].files);
        self.nodes[id as usize].gone = false;
        let mut at = self.nodes[id as usize].parent;
        let mut above = Vec::new();
        loop {
            let n = &mut self.nodes[at as usize];
            n.size += size;
            n.files += files;
            above.push(at);
            if at == ROOT {
                break;
            }
            at = n.parent;
        }
        if self.sorted {
            for a in above {
                self.sort_children(a);
            }
        }
        self.generation += 1;
    }

    fn sort_all(&mut self) {
        for i in 0..self.nodes.len() {
            if self.nodes[i].dir {
                self.sort_children(i as NodeId);
            }
        }
        self.sorted = true;
        self.generation += 1;
    }
}

/// How a scan is going, shared with the window.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    /// Folders that couldn't be read.
    pub unreadable: AtomicU64,
    pub current: Mutex<PathBuf>,
    pub cancel: AtomicBool,
    pub done: AtomicBool,
}

pub struct Scan {
    pub tree: Arc<RwLock<Tree>>,
    pub progress: Arc<Progress>,
}

impl Scan {
    pub fn running(&self) -> bool {
        !self.progress.done.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// Scan `root` on a thread; `tick` runs every tenth of a second while it
/// does, and once at the end.
pub fn start(root: PathBuf, tick: impl Fn() + Send + 'static) -> Scan {
    let tree = Arc::new(RwLock::new(Tree::new(&root)));
    let progress = Arc::new(Progress::default());
    let (t, p) = (tree.clone(), progress.clone());
    std::thread::Builder::new()
        .name("scan".into())
        .spawn(move || {
            walk(&root, &t, &p, &tick);
            if let Ok(mut tree) = t.write() {
                tree.sort_all();
            }
            p.done.store(true, Ordering::Relaxed);
            tick();
        })
        .expect("thread");
    Scan { tree, progress }
}

/// An entry found in a folder, before it goes into the tree.
struct Found {
    name: Box<str>,
    size: u64,
    identity: Identity,
}

fn split_name(name: OsString) -> (Box<str>, Option<Box<OsStr>>) {
    match name.into_string() {
        Ok(text) => (text.into_boxed_str(), None),
        Err(raw) => (raw.to_string_lossy().into(), Some(raw.into_boxed_os_str())),
    }
}

fn walk(root: &Path, tree: &RwLock<Tree>, p: &Progress, tick: &dyn Fn()) {
    let mut mounts = Mounts::for_scan(root);
    let mut linked: HashSet<(u64, u64)> = HashSet::new();
    let mut stack: Vec<(NodeId, PathBuf)> = vec![(ROOT, root.to_path_buf())];
    if let Ok(meta) = std::fs::symlink_metadata(root) {
        add_size(&mut tree.write().unwrap(), ROOT, meta.blocks() * 512, 0);
    }
    let mut last_tick = Instant::now();
    while let Some((id, dir)) = stack.pop() {
        if p.cancel.load(Ordering::Relaxed) {
            return;
        }
        if last_tick.elapsed() >= Duration::from_millis(100) {
            *p.current.lock().unwrap() = dir.clone();
            tick();
            last_tick = Instant::now();
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => {
                p.unreadable.fetch_add(1, Ordering::Relaxed);
                tree.write().unwrap().nodes[id as usize].unreadable = true;
                continue;
            }
        };
        let mut found = Vec::new();
        let mut raw_names = Vec::new();
        for e in entries.flatten() {
            if p.cancel.load(Ordering::Relaxed) {
                return;
            }
            // DirEntry::metadata doesn't follow symlinks: a link is its own
            // few bytes, never what it points to.
            let Ok(meta) = e.metadata() else { continue };
            let dir = meta.is_dir();
            if dir && !mounts.enter(&e.path()) {
                continue;
            }
            let mut size = meta.blocks() * 512;
            if !dir && meta.nlink() > 1 && !linked.insert((meta.dev(), meta.ino())) {
                size = 0;
            }
            let (name, raw) = split_name(e.file_name());
            if let Some(raw) = raw {
                raw_names.push((found.len() as NodeId, raw));
            }
            found.push(Found { name, size, identity: Identity::of(&meta) });
        }
        // Into the tree in one go, so the window waits at most a folder.
        let mut t = tree.write().unwrap();
        let (mut bytes, mut files) = (0, 0);
        let mut dirs = Vec::new();
        let first = t.nodes.len() as NodeId;
        t.raw_names.extend(raw_names.into_iter().map(|(offset, raw)| (first + offset, raw)));
        for f in found {
            let Identity { device, inode, directory: dir } = f.identity;
            let child = t.nodes.len() as NodeId;
            bytes += f.size;
            files += u64::from(!dir);
            t.nodes.push(Node { name: f.name, size: f.size, parent: id, dir, files: u64::from(!dir), children: 0..0, device, inode, unreadable: false, gone: false });
            if dir {
                dirs.push(child);
            }
        }
        let end = t.nodes.len() as NodeId;
        t.set_children(id, first..end);
        add_size(&mut t, id, bytes, files);
        for child in dirs.into_iter().rev() {
            stack.push((child, dir.join(t.file_name(child))));
        }
        drop(t);
        p.files.fetch_add(files, Ordering::Relaxed);
        p.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Add to `id` and every folder above it.
fn add_size(t: &mut Tree, mut id: NodeId, bytes: u64, files: u64) {
    loop {
        let n = &mut t.nodes[id as usize];
        n.size += bytes;
        n.files += files;
        if id == ROOT {
            break;
        }
        id = n.parent;
    }
    t.generation += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(scan: &Scan) {
        while scan.running() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn sorting_keeps_child_ranges_and_neighbouring_folders_intact() {
        let mut tree = Tree::sample(
            Path::new("/sample"),
            [("A".into(), 20, true, ROOT), ("B".into(), 40, true, ROOT), ("C".into(), 5, false, 1), ("D".into(), 15, false, 1), ("E".into(), 20, false, 2), ("F".into(), 20, false, 2)],
        );
        let ranges = |tree: &Tree| tree.nodes.iter().map(Node::range).collect::<Vec<_>>();
        let links = ranges(&tree);
        let sorted = [vec![2, 1], vec![4, 3], vec![5, 6]];
        let order = |tree: &Tree| [tree.children(ROOT, 0), tree.children(1, 0), tree.children(2, 0)];
        assert_eq!(order(&tree), sorted);
        tree.sort_all();
        assert_eq!(order(&tree), sorted);
        assert_eq!(ranges(&tree), links);
        assert_eq!(tree.order.len(), tree.nodes.len() - 1);
        tree.nodes[3].size = 18;
        tree.sort_children(1);
        assert_eq!(order(&tree), [vec![2, 1], vec![3, 4], vec![5, 6]]);
        assert_eq!(ranges(&tree), links);
    }

    #[test]
    fn sizes_add_up_and_hard_links_count_once() {
        let scratch = crate::test_dir::new("disk-usage-");
        let dir = scratch.path().to_owned();
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/big"), vec![1u8; 256 * 1024]).unwrap();
        std::fs::write(dir.join("a/small"), b"hi").unwrap();
        std::fs::hard_link(dir.join("a/b/big"), dir.join("twin")).unwrap();
        std::os::unix::fs::symlink("/usr", dir.join("link")).unwrap();
        let scan = start(dir.clone(), || {});
        wait(&scan);
        let t = scan.tree.read().unwrap();
        assert!(t.sorted);
        let a = t.find(&dir.join("a")).unwrap();
        let big = t.find(&dir.join("a/b/big")).unwrap();
        let twin = t.find(&dir.join("twin")).unwrap();
        let (b, w) = (t.nodes[big as usize].size, t.nodes[twin as usize].size);
        assert!(b.max(w) >= 256 * 1024 && b.min(w) == 0, "one of the links counts: {b} {w}");
        assert_eq!(t.nodes[ROOT as usize].files, 4);
        let sum: u64 = t.direct(ROOT).iter().map(|&c| t.nodes[c as usize].size).sum();
        assert!(t.nodes[ROOT as usize].size >= sum && t.nodes[ROOT as usize].size - sum <= 64 * 1024, "the root's own blocks only");
        assert_eq!(t.children(ROOT, 0)[0], if t.nodes[big as usize].size > 0 { a } else { twin });
        assert_eq!(t.path(big), dir.join("a/b/big"));
        assert!(t.is_inside(big, a) && !t.is_inside(a, big));
        drop(t);
        let mut t = scan.tree.write().unwrap();
        let before = t.nodes[ROOT as usize].size;
        let a_size = t.nodes[a as usize].size;
        t.remove(a);
        assert_eq!(t.nodes[ROOT as usize].size, before - a_size);
        assert_eq!(t.find(&dir.join("a")), None);
        assert!(t.direct(ROOT).windows(2).all(|w| t.nodes[w[0] as usize].size >= t.nodes[w[1] as usize].size));
        // Put back (Undo of Move to Trash): as it was.
        t.put_back(a);
        assert_eq!(t.nodes[ROOT as usize].size, before);
        assert_eq!(t.nodes[ROOT as usize].files, 4);
        assert_eq!(t.find(&dir.join("a")), Some(a));
        assert_eq!(t.children(ROOT, 0)[0], if t.nodes[big as usize].size > 0 { a } else { twin });
    }
}
