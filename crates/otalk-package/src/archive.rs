//! The offline envelope lists sorted files with byte counts. Uncompressed
//! entries keep the allocation bound the same on disk and in memory.

use std::{
    fs::{self, File},
    io::Write,
    os::fd::AsRawFd,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use olo_files::file::{open_regular, read_bounded};
use rustix::fs::{Dir, Mode, OFlags, openat};
use sha2::{Digest, Sha256};

use crate::Files;

pub const MAX_FILES: usize = 256;
pub const MAX_DEPTH: usize = 6;
pub const MAX_FILE: usize = 8 * 1024 * 1024;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_SOURCE: usize = 2_000_000;

const MAGIC: &[u8] = b"otalk\0\x01";
const PATH_BYTES: usize = 240;
pub const MAX_ARCHIVE: usize = MAX_BYTES + MAX_FILES * (PATH_BYTES + 6) + MAGIC.len() + 32;

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn safe_name(name: &str) -> Result<()> {
    ensure!(name.len() <= PATH_BYTES && name.split('/').count() <= MAX_DEPTH, "Shorten the path {name:?}.");
    for part in name.split('/') {
        ensure!(!part.is_empty() && !part.starts_with('.') && !part.ends_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)), "Unsupported file name {name:?}.");
    }
    Ok(())
}

pub(crate) fn check_files(files: &Files) -> Result<()> {
    ensure!(!files.is_empty() && files.len() <= MAX_FILES, "A package holds 1 to {MAX_FILES} files.");
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0;
    for (name, bytes) in files {
        safe_name(name)?;
        let lower = name.to_ascii_lowercase();
        ensure!(seen.insert(lower), "Two files have the name {name}.");
        ensure!(bytes.len() <= MAX_FILE, "The file {name} exceeds {MAX_FILE} bytes.");
        total += bytes.len();
    }
    ensure!(total <= MAX_BYTES, "The package exceeds {MAX_BYTES} bytes.");
    for name in &seen {
        for (i, _) in name.match_indices('/') {
            ensure!(!seen.contains(&name[..i]), "A file and a folder share a name in {name}.");
        }
    }
    Ok(())
}

pub(crate) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    read_bounded(open_regular(path)?, limit as u64).with_context(|| format!("Cannot read {}", path.display()))
}

pub(crate) fn from_dir(path: &Path) -> Result<Files> {
    fn walk(dir: &File, prefix: &str, files: &mut Files, entries: &mut usize, left: &mut usize) -> Result<()> {
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_str()?;
            if matches!(name, "." | "..") {
                continue;
            }
            *entries += 1;
            ensure!(*entries <= MAX_FILES * MAX_DEPTH, "Too many folders in the package.");
            let relative = format!("{prefix}{name}");
            safe_name(&relative)?;
            // Pin the inode before checking its type. A replacement or a link
            // inside the package cannot redirect a later read.
            let fd: File = openat(dir, name, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?.into();
            let meta = fd.metadata()?;
            let pinned = format!("/proc/self/fd/{}", fd.as_raw_fd());
            if meta.is_dir() {
                ensure!(matches!(relative.split('/').next(), Some("assets" | "catalogs" | "fixtures")), "Unexpected folder {relative}.");
                walk(&File::open(pinned)?, &format!("{relative}/"), files, entries, left)?;
            } else {
                ensure!(meta.is_file(), "Remove the link or special file {relative}.");
                ensure!(files.len() < MAX_FILES, "A package holds at most {MAX_FILES} files.");
                let bytes = read_bounded(File::open(pinned)?, (*left).min(MAX_FILE) as u64).with_context(|| format!("Cannot read {relative} within the package size limit"))?;
                *left -= bytes.len();
                ensure!(files.insert(relative, bytes).is_none(), "A file changed during import. Open the package again.");
            }
        }
        Ok(())
    }
    let mut files = Files::new();
    let mut left = MAX_BYTES;
    walk(&File::open(path)?, "", &mut files, &mut 0, &mut left)?;
    check_files(&files)?;
    Ok(files)
}

pub(crate) fn encode(files: &Files) -> Result<Vec<u8>> {
    check_files(files)?;
    let mut bytes = MAGIC.to_vec();
    for (name, body) in files {
        bytes.extend((name.len() as u16).to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
    }
    bytes.extend(Sha256::digest(&bytes));
    Ok(bytes)
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Files> {
    fn take<'a>(input: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
        input.split_off(..count).context("The package ends in the middle of a file.")
    }
    ensure!(bytes.len() <= MAX_ARCHIVE, "The package exceeds the file size limit.");
    let (body, checksum) = bytes.split_at(bytes.len().checked_sub(32).context("Incomplete package.")?);
    let mut input = body.strip_prefix(MAGIC).context("Unsupported otalk package format. Check the host version.")?;
    ensure!(&Sha256::digest(body)[..] == checksum, "The package changed in transit. Get another copy.");
    let mut files = Files::new();
    while !input.is_empty() {
        ensure!(files.len() < MAX_FILES, "A package holds at most {MAX_FILES} files.");
        let n = u16::from_le_bytes(take(&mut input, 2)?.try_into()?) as usize;
        let path = str::from_utf8(take(&mut input, n)?)?;
        safe_name(path)?;
        let size = u32::from_le_bytes(take(&mut input, 4)?.try_into()?) as usize;
        ensure!(size <= MAX_FILE, "The file {path} exceeds {MAX_FILE} bytes.");
        ensure!(files.last_key_value().is_none_or(|(key, _)| key.as_str() < path), "Duplicate or out-of-order file {path}.");
        files.insert(path.into(), take(&mut input, size)?.to_vec());
    }
    check_files(&files)?;
    Ok(files)
}

pub(crate) fn parent(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let folder = parent(path);
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

#[cfg(test)]
thread_local!(pub(crate) static FAIL_ACTIVE_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

pub(crate) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?.persist(path)?;
    #[cfg(test)]
    if path.ends_with("active.json") && FAIL_ACTIVE_SYNC.replace(false) {
        anyhow::bail!("Simulated directory sync failure.");
    }
    File::open(parent(path))?.sync_all()?;
    Ok(())
}

pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?.persist_noclobber(path)?;
    File::open(parent(path))?.sync_all()?;
    Ok(())
}

pub(crate) fn write_dir(path: &Path, files: &Files) -> Result<()> {
    check_files(files)?;
    let folder = parent(path);
    let stage = tempfile::tempdir_in(folder)?;
    for (name, body) in files {
        let target = stage.path().join(name);
        fs::create_dir_all(parent(&target))?;
        atomic(&target, body)?;
    }
    olo_files::file::rename_new(stage.path(), path)?;
    File::open(folder)?.sync_all()?;
    Ok(())
}
