mod copy;
mod listing;
mod move_source;
mod staging;
mod storage;
mod text;
mod text_metadata;
mod transfer;
use transfer::TransferItem;

use copy::CopySnapshot;
pub(crate) use listing::{ListQuery, Listing};
use move_source::MoveSource;
use staging::{Destination, Temp, same_directory, sync_published};
use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
pub(crate) use storage::Storage;

use axum::http::StatusCode;
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, WriteOutcome};
use crate::random_id;

pub(crate) const MAX_TEXT: usize = 16 * 1024 * 1024;
pub(crate) const TEMP_PREFIX: &str = ".file-web-tmp-";
const MAX_DEPTH: usize = 128;
const MAX_PATH: usize = 4095;
const MAX_NAME: usize = 255;

pub(crate) struct Files {
    root: OwnedFd,
    temp_dir: String,
    listings: listing::Listings,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

impl From<&Stat> for Kind {
    fn from(stat: &Stat) -> Self {
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => Self::File,
            FileType::Directory => Self::Directory,
            FileType::Symlink => Self::Symlink,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Preview {
    Text,
    Image,
    Audio,
    Video,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    path: String,
    name: String,
    kind: Kind,
    size: u64,
    modified_at: i64,
    permissions: String,
    pub mime: Option<&'static str>,
    pub preview: Option<Preview>,
    editable: bool,
}

impl Entry {
    fn new(path: &str, stat: &Stat) -> Self {
        let kind = Kind::from(stat);
        let name = path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("/");
        let size = stat.st_size.max(0) as u64;
        let content = (kind == Kind::File).then(|| content_type(name)).flatten();
        let editable = matches!(content, Some((Preview::Text, _))) && size <= MAX_TEXT as u64;
        let preview = match content {
            Some((Preview::Text, _)) if !editable => None,
            Some((preview, _)) => Some(preview),
            None => None,
        };
        Self {
            path: path.into(),
            name: name.into(),
            kind,
            size,
            modified_at: stat.st_mtime.saturating_mul(1000)
                + (stat.st_mtime_nsec / 1_000_000) as i64,
            permissions: format!("{:04o}", stat.st_mode & 0o7777),
            mime: content.map(|(_, mime)| mime),
            preview,
            editable,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Text {
    text: String,
    version: String,
}

#[derive(Serialize)]
pub(crate) struct SavedText {
    #[serde(flatten)]
    entry: Entry,
    version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CopyResult {
    #[serde(flatten)]
    pub entry: Entry,
    item_count: u64,
    changed_paths: Vec<String>,
}

pub(crate) struct CopyProgress {
    total: AtomicU64,
    copied: AtomicU64,
}

impl CopyProgress {
    pub(crate) fn new() -> Self {
        Self {
            total: AtomicU64::new(0),
            copied: AtomicU64::new(0),
        }
    }

    pub(crate) fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Release);
    }

    pub(crate) fn increment(&self) {
        self.copied.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn snapshot(&self) -> (u64, u64) {
        (
            self.copied.load(Ordering::Acquire),
            self.total.load(Ordering::Acquire),
        )
    }
}

pub(crate) struct OpenFile {
    pub file: File,
    pub size: u64,
    pub entry: Entry,
    pub version: String,
}

pub(crate) enum ArchiveEntry {
    File(File, u64),
    Directory,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TransferMode {
    Move,
    Copy,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConflictPolicy {
    Overwrite,
    Rename,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum TransferConflict {
    File,
    Directory,
    #[serde(rename = "self")]
    SameEntry,
    Other,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TransferCheck {
    conflict: Option<TransferConflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_count: Option<u64>,
}

impl Files {
    #[cfg(test)]
    pub fn new(root: &Path) -> io::Result<Self> {
        Self::for_instance(root, "test")
    }

    pub fn for_instance(root: &Path, instance: &str) -> io::Result<Self> {
        let root_fd = fs::open(root, dir_flags(), Mode::empty())?;
        Ok(Self {
            root: root_fd,
            temp_dir: format!("{TEMP_PREFIX}{instance}"),
            listings: listing::Listings::default(),
        })
    }

    // Each component is opened relative to a pinned directory, without following links.
    fn resolve_directory<'a>(
        &self,
        path: &'a str,
        nearest: bool,
        mut visit: impl FnMut(&OwnedFd) -> Result<()>,
    ) -> Result<(OwnedFd, &'a str)> {
        let mut dir = rustix::io::dup(&self.root)?;
        visit(&dir)?;
        let mut end = 0;
        if !path.is_empty() {
            for part in path.split('/') {
                match fs::openat(&dir, part, dir_flags(), Mode::empty()) {
                    Ok(child) => {
                        dir = child;
                        visit(&dir)?;
                        end += usize::from(end != 0) + part.len();
                    }
                    Err(Errno::NOENT | Errno::NOTDIR) if nearest => break,
                    Err(err) => return Err(err.into()),
                }
            }
        }
        Ok((dir, &path[..end]))
    }

    fn parent(&self, path: &str) -> Result<(OwnedFd, CString)> {
        self.parent_with(path, |_| Ok(()))
    }

    fn parent_with(
        &self,
        path: &str,
        visit: impl FnMut(&OwnedFd) -> Result<()>,
    ) -> Result<(OwnedFd, CString)> {
        validate_path(path, false)?;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        Ok((
            self.resolve_directory(parent, false, visit)?.0,
            CString::new(name).map_err(|_| Error::bad_path())?,
        ))
    }

    pub fn info(&self, path: &str) -> Result<Entry> {
        if path.is_empty() {
            return Ok(Entry::new(path, &fs::fstat(&self.root)?));
        }
        let (parent, name) = self.parent(path)?;
        entry_at(&parent, &name, path)
    }

    pub fn open_file(&self, path: &str) -> Result<OpenFile> {
        let (parent, name) = self.parent(path)?;
        let (file, stat) = regular_file(&parent, &name)?;
        let entry = Entry::new(path, &stat);
        Ok(OpenFile {
            file,
            size: entry.size,
            entry,
            version: file_version(&stat),
        })
    }

    pub fn walk_archive(
        &self,
        paths: &[String],
        max_entries: usize,
        visit: impl FnMut(&str, ArchiveEntry) -> Result<()>,
    ) -> Result<()> {
        let mut walk = ArchiveWalk {
            remaining: max_entries,
            selected: paths.iter().map(String::as_str).collect(),
            visit,
        };
        // A selected directory comes before any selected descendant. Traversal removes
        // explicitly selected descendants as it visits them, without hiding missing paths.
        while let Some(path) = walk.selected.pop_first() {
            let (parent, name) = self.parent(path)?;
            walk.count_entry()?;
            walk.entry(&parent, &name, path)?;
        }
        Ok(())
    }

    pub fn create(&self, path: &str, kind: Kind) -> Result<Entry> {
        let (parent, name) = self.parent(path)?;
        match kind {
            Kind::Directory => fs::mkdirat(&parent, &name, Mode::from_bits_truncate(0o755))?,
            Kind::File => {
                create_file(&parent, &name, 0o644)?;
            }
            _ => {
                return Err(Error::new(
                    StatusCode::BAD_REQUEST,
                    "仅可创建普通文件或目录",
                ));
            }
        }
        sync_published(path, || fs::fsync(&parent))?;
        entry_at(&parent, &name, path).map_err(|error| error.published(path))
    }

    pub fn delete(&self, path: &str) -> Result<()> {
        let (parent, name) = self.parent(path)?;
        let stat = fs::statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        let source = TransferItem {
            parent: &parent,
            name: &name,
            stat: &stat,
        };
        let tree = MoveSource::capture(source)?;
        tree.verify(source)?;
        tree.remove(source)
            .map_err(|error| error.attach_write_path(path))?;
        sync_published(path, || fs::fsync(&parent))
    }

    pub fn start_upload(&self, path: &str) -> Result<(Temp, File)> {
        let (to, name) = self.destination(path, None)?;
        ensure_vacant(&to.parent, &name)?;
        let temp = Temp::new(&to, false)?;
        let file = temp.open_new()?;
        Ok((temp, file))
    }

    pub fn finish_upload(&self, path: &str, temp: Temp) -> Result<Entry> {
        let (parent, name) = self.parent(path)?;
        if !same_directory(&parent, &temp.target)? {
            return Err(Error::conflict("上传期间目标目录已变化，请重试"));
        }
        temp.commit(&name, path)
    }
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

pub(crate) fn validate_path(path: &str, allow_root: bool) -> Result<()> {
    if path.is_empty() && allow_root {
        return Ok(());
    }
    if path.len() > MAX_PATH || path.contains(['\\', '\0']) {
        return Err(Error::bad_path());
    }
    for (index, part) in path.split('/').enumerate() {
        if index >= MAX_DEPTH
            || part.is_empty()
            || part.len() > MAX_NAME
            || part == "."
            || part == ".."
            || part.starts_with(TEMP_PREFIX)
        {
            return Err(Error::bad_path());
        }
    }
    Ok(())
}

pub(crate) fn validate_archive_path(path: &str) -> Result<()> {
    validate_path(path, false)?;
    // Prevent archive members from being interpreted as drive paths, NTFS streams,
    // or dot segments when extracted on Windows.
    if path
        .split('/')
        .any(|part| part.contains(':') || part.trim_end_matches(['.', ' ']).is_empty())
    {
        return Err(Error::bad_path());
    }
    Ok(())
}

struct ArchiveWalk<'a, F> {
    remaining: usize,
    selected: BTreeSet<&'a str>,
    visit: F,
}

impl<F: FnMut(&str, ArchiveEntry) -> Result<()>> ArchiveWalk<'_, F> {
    fn count_entry(&mut self) -> Result<()> {
        self.remaining = self.remaining.checked_sub(1).ok_or(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "归档项目数量超过服务器上限",
        ))?;
        Ok(())
    }

    fn entry(&mut self, parent: &OwnedFd, name: &CStr, path: &str) -> Result<()> {
        let (pinned, stat) = pin_entry(parent, name)?;
        match Kind::from(&stat) {
            Kind::File if stat.st_nlink == 1 => {
                let file = reopen_pinned(&pinned, OFlags::RDONLY)?;
                drop(pinned);
                (self.visit)(path, ArchiveEntry::File(file, stat.st_size.max(0) as u64))
            }
            Kind::Directory => {
                let dir = fs::openat(&pinned, ".", dir_flags(), Mode::empty())?;
                drop(pinned);
                (self.visit)(path, ArchiveEntry::Directory)?;
                for item in Dir::read_from(&dir)? {
                    let item = item?;
                    let child_name = item.file_name();
                    if is_dot(child_name) {
                        continue;
                    }
                    self.count_entry()?;
                    if child_name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
                        continue;
                    }
                    let child = format!(
                        "{path}/{}",
                        child_name.to_str().map_err(|_| Error::bad_path())?
                    );
                    validate_archive_path(&child)?;
                    self.selected.remove(child.as_str());
                    self.entry(&dir, child_name, &child)?;
                }
                Ok(())
            }
            _ => Err(Error::unsupported("归档不能包含符号链接、硬链接或特殊文件")),
        }
    }
}

fn check_destination(source: &str, destination: &str) -> Result<()> {
    if destination == source || is_descendant(source, destination) {
        return Err(into_descendant());
    }
    Ok(())
}

fn is_descendant(ancestor: &str, path: &str) -> bool {
    path.strip_prefix(ancestor)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn into_descendant() -> Error {
    Error::conflict("不能将项目移入或复制到自身路径")
}

pub(super) fn unsupported_node() -> Error {
    Error::unsupported("无法复制未知的文件系统节点类型")
}

fn transfer_changed() -> Error {
    Error::conflict("源项目或目标已发生变化，请重新检查后重试")
}

fn same_inode(left: &Stat, right: &Stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

fn stat_optional(parent: &OwnedFd, name: &CStr) -> Result<Option<Stat>> {
    match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn create_file(parent: &OwnedFd, name: &CStr, mode: u32) -> Result<File> {
    Ok(fs::openat(
        parent,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(mode),
    )?
    .into())
}

fn regular_file(parent: &OwnedFd, name: &CStr) -> Result<(File, Stat)> {
    open_regular(parent, name, OFlags::RDONLY)
}

fn open_regular(parent: &OwnedFd, name: &CStr, access: OFlags) -> Result<(File, Stat)> {
    let (pinned, stat) = pin_entry(parent, name)?;
    if Kind::from(&stat) != Kind::File {
        return Err(Error::unsupported("只能读取普通文件"));
    }
    Ok((reopen_pinned(&pinned, access)?, stat))
}

fn pin_entry(parent: &OwnedFd, name: &CStr) -> Result<(OwnedFd, Stat)> {
    // O_PATH inspects the inode without opening devices or waiting on FIFOs.
    let pinned = fs::openat(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let stat = fs::fstat(&pinned)?;
    Ok((pinned, stat))
}

fn reopen_pinned(pinned: &OwnedFd, access: OFlags) -> Result<File> {
    let fd = fs::open(
        format!("/proc/self/fd/{}", pinned.as_raw_fd()),
        access | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(fd.into())
}

fn entry_at(parent: &OwnedFd, name: &CStr, path: &str) -> Result<Entry> {
    Ok(Entry::new(
        path,
        &fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?,
    ))
}

fn ensure_vacant(parent: &OwnedFd, name: &CStr) -> Result<()> {
    match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Err(Error::conflict("目标已存在")),
        Err(Errno::NOENT) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

// chmod through a pinned, non-symlink inode without opening a FIFO or device for I/O.
fn set_pinned_mode(fd: &OwnedFd, mode: Mode) -> Result<()> {
    Ok(fs::chmodat(
        fs::CWD,
        format!("/proc/self/fd/{}", fd.as_raw_fd()),
        mode,
        AtFlags::empty(),
    )?)
}

fn is_dot(name: &CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

fn file_version(stat: &Stat) -> String {
    format!(
        "{:x}-{:x}-{:x}-{:x}-{:x}-{:x}-{:x}",
        stat.st_dev,
        stat.st_ino,
        stat.st_size,
        stat.st_mtime,
        stat.st_mtime_nsec,
        stat.st_ctime,
        stat.st_ctime_nsec
    )
}

fn content_type(name: &str) -> Option<(Preview, &'static str)> {
    use Preview::{Audio, Image, Text, Video};
    let name = name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "dockerfile"
            | "makefile"
            | "readme"
            | "license"
            | "hosts"
            | ".gitignore"
            | ".dockerignore"
            | ".env"
            | ".editorconfig"
    ) || name.starts_with(".env.")
    {
        return Some((Text, "text/plain; charset=utf-8"));
    }
    let extension = Path::new(&name).extension()?.to_str()?;
    Some(match extension {
        "png" => (Image, "image/png"),
        "jpeg" | "jpg" => (Image, "image/jpeg"),
        "gif" => (Image, "image/gif"),
        "webp" => (Image, "image/webp"),
        "avif" => (Image, "image/avif"),
        "bmp" => (Image, "image/bmp"),
        "ico" => (Image, "image/x-icon"),
        "mp3" => (Audio, "audio/mpeg"),
        "wav" => (Audio, "audio/wav"),
        "ogg" | "oga" | "opus" => (Audio, "audio/ogg"),
        "flac" => (Audio, "audio/flac"),
        "m4a" => (Audio, "audio/mp4"),
        "aac" => (Audio, "audio/aac"),
        "mp4" | "m4v" => (Video, "video/mp4"),
        "webm" => (Video, "video/webm"),
        "ogv" => (Video, "video/ogg"),
        "txt" | "md" | "markdown" | "log" | "csv" | "tsv" | "json" | "jsonc" | "yaml" | "yml"
        | "xml" | "svg" | "ini" | "toml" | "conf" | "cfg" | "env" | "html" | "htm" | "css"
        | "scss" | "less" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "vue" | "rs" | "py"
        | "go" | "java" | "kt" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "php" | "rb" | "sh"
        | "bash" | "zsh" | "fish" | "ps1" | "sql" | "lua" | "r" | "diff" | "patch"
        | "properties" | "tex" | "service" => (Text, "text/plain; charset=utf-8"),
        _ => return None,
    })
}

fn entry_type_name(entry: &Entry) -> &'static str {
    match entry.kind {
        Kind::Directory => "文件夹",
        Kind::Symlink => "符号链接",
        Kind::Other => "特殊文件",
        Kind::File => match entry.preview {
            Some(Preview::Text) => "文本文件",
            Some(Preview::Image) => "图片",
            Some(Preview::Audio) => "音频",
            Some(Preview::Video) => "视频",
            None => "文件",
        },
    }
}
