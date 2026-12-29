mod copy;
mod listing;
mod move_source;
mod storage;
#[cfg(test)]
mod transfer_tests;

use copy::CopySnapshot;
pub(crate) use listing::{ListQuery, Listing};
use move_source::MoveSource;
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

use crate::error::{Error, Result};
use crate::random_id;

pub(crate) const MAX_TEXT: usize = 16 * 1024 * 1024;
pub(crate) const TEMP_PREFIX: &str = ".file-web-tmp-";
const MAX_DEPTH: usize = 128;
const MAX_PATH: usize = 4095;
const MAX_NAME: usize = 255;

pub(crate) struct Files {
    root: OwnedFd,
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
    pub fn new(root: &Path) -> io::Result<Self> {
        let root_fd = fs::open(root, dir_flags(), Mode::empty())?;
        Ok(Self {
            root: root_fd,
            listings: listing::Listings::default(),
        })
    }

    pub(crate) fn cleanup_temps(&self) {
        let Ok(root) = rustix::io::dup(&self.root) else {
            return;
        };
        let mut directories = vec![root];
        while let Some(parent) = directories.pop() {
            let Ok(dir) = fs::openat(&parent, c".", dir_flags(), Mode::empty()) else {
                continue;
            };
            let Ok(items) = Dir::new(dir) else { continue };
            for item in items.flatten() {
                let name = item.file_name();
                if is_dot(name) {
                    continue;
                }
                if name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
                    if let Ok(mount) = move_source::mount_id(&parent) {
                        let _ = remove_at(&parent, name, MAX_DEPTH + 1, true, Some(mount));
                    }
                    continue;
                }
                let Ok((child, stat)) = pin_entry(&parent, name) else {
                    continue;
                };
                if Kind::from(&stat) == Kind::Directory {
                    directories.push(child);
                }
            }
        }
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

    pub fn read_text(&self, path: &str, as_text: bool) -> Result<Text> {
        let (parent, name) = self.parent(path)?;
        let (file, stat) = regular_file(&parent, &name)?;
        check_text(path, &stat, as_text)?;
        let version = file_version(&stat);
        let text = read_validated_text(&file, &version)?;
        Ok(Text { text, version })
    }

    pub fn save(&self, path: &str, text: &str, version: &str, as_text: bool) -> Result<SavedText> {
        if text.len() > MAX_TEXT {
            return Err(text_too_large());
        }
        if text.contains('\0') {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "文本不能包含 NUL 字符",
            ));
        }
        let (parent, name) = self.parent(path)?;
        let access = OFlags::RDWR;
        let (mut original, stat) = open_regular(&parent, &name, access)?;
        check_text(path, &stat, as_text)?;
        if file_version(&stat) != version {
            return Err(changed());
        }
        if as_text {
            // Validate the same pinned inode whose version we checked, not a fresh path lookup.
            read_validated_text(&original, version)?;
        }
        let temp = Temp::new(parent, false)?;
        let mut file = temp.open_new()?;
        file.write_all(text.as_bytes())?;
        fs::fchmod(&file, Mode::from_bits_truncate(stat.st_mode & 0o777))?;
        file.sync_all()?;
        let current = fs::statat(&temp.parent, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        if file_version(&current) != version {
            return Err(changed());
        }
        if stat.st_nlink > 1 {
            let mut backup = original.try_clone()?;
            backup.seek(SeekFrom::Start(0))?;
            let mut previous = Vec::with_capacity(stat.st_size.max(0) as usize);
            backup
                .take(MAX_TEXT as u64 + 1)
                .read_to_end(&mut previous)?;
            let current = fs::statat(&temp.parent, &name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| changed())?;
            if previous.len() > MAX_TEXT
                || file_version(&fs::fstat(&original)?) != version
                || file_version(&current) != version
            {
                return Err(changed());
            }
            original.seek(SeekFrom::Start(0))?;
            let write_result = (|| -> io::Result<()> {
                original.set_len(0)?;
                original.seek(SeekFrom::Start(0))?;
                original.write_all(text.as_bytes())?;
                original.sync_all()
            })();
            if let Err(error) = write_result {
                let restore_result = (|| -> io::Result<()> {
                    original.set_len(0)?;
                    original.seek(SeekFrom::Start(0))?;
                    original.write_all(&previous)?;
                    original.sync_all()
                })();
                if restore_result.is_err() {
                    return Err(Error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "保存硬链接文件失败，恢复旧内容也失败，请立即检查该文件及其链接",
                    ));
                }
                return Err(error.into());
            }
            let committed = fs::fstat(&original)?;
            fs::fsync(&temp.parent)?;
            return Ok(SavedText {
                entry: Entry::new(path, &committed),
                version: file_version(&committed),
            });
        }
        temp.rename(&name, RenameFlags::empty())?;
        let committed = fs::fstat(&file)?;
        Ok(SavedText {
            entry: Entry::new(path, &committed),
            version: file_version(&committed),
        })
    }

    pub fn create(&self, path: &str, kind: Kind) -> Result<Entry> {
        let (parent, name) = self.parent(path)?;
        match kind {
            Kind::Directory => fs::mkdirat(&parent, &name, Mode::from_bits_truncate(0o755))?,
            Kind::File => {
                create_file(&parent, &name, 0o644)?;
            }
            _ => return Err(Error(StatusCode::BAD_REQUEST, "仅可创建普通文件或目录")),
        }
        entry_at(&parent, &name, path)
    }

    pub fn check_transfer(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        include_count: bool,
    ) -> Result<TransferCheck> {
        let paths = self.transfer_paths(mode, source, destination)?;
        let item_count = (mode == TransferMode::Copy && include_count)
            .then(|| CopySnapshot::count(paths.source()))
            .transpose()?;
        Ok(TransferCheck {
            conflict: paths.conflict(),
            item_count,
        })
    }

    #[cfg(test)]
    pub fn transfer(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        policy: Option<ConflictPolicy>,
    ) -> Result<Entry> {
        let prepared = self.prepare_transfer(mode, source, destination, policy, None)?;
        Ok(self.publish_transfer(prepared)?.finish()?.entry)
    }

    pub(crate) fn prepare_transfer(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        policy: Option<ConflictPolicy>,
        copy_progress: Option<Arc<CopyProgress>>,
    ) -> Result<PreparedTransfer> {
        if policy.is_none() {
            check_destination(source, destination)?;
        }
        let paths = self.transfer_paths(mode, source, destination)?;
        if let Some(policy) = policy {
            let conflict = paths
                .conflict()
                .ok_or_else(|| Error::conflict("目标已不存在，请重新检查冲突后重试"))?;
            match (policy, conflict) {
                (ConflictPolicy::Rename, _)
                | (ConflictPolicy::Overwrite, TransferConflict::File) => {}
                (
                    ConflictPolicy::Overwrite,
                    TransferConflict::SameEntry | TransferConflict::Other,
                ) => {
                    return Err(Error::conflict("此冲突只允许重命名"));
                }
                (ConflictPolicy::Overwrite, TransferConflict::Directory) => {
                    return Err(Error::conflict("只能覆盖同名的普通文件"));
                }
            }
        } else if paths.target.is_some() {
            return Err(Errno::EXIST.into());
        }

        let source_item = paths.source();
        let (temp, move_source, source_manifest) = match mode {
            TransferMode::Copy => {
                let (temp, manifest) = CopySnapshot::stage(
                    source_item,
                    rustix::io::dup(&paths.to)?,
                    source,
                    copy_progress,
                )?;
                (Some(temp), None, Some(manifest))
            }
            TransferMode::Move
                if move_source::mount_id(&paths.from)? != move_source::mount_id(&paths.to)? =>
            {
                let tree = MoveSource::capture(source_item)?;
                let temp = Temp::copy_from(source_item, rustix::io::dup(&paths.to)?, Some(&tree))?;
                (Some(temp), Some(tree), None)
            }
            TransferMode::Move => (None, None, None),
        };
        Ok(PreparedTransfer {
            paths,
            source_path: source.to_owned(),
            destination: destination.to_owned(),
            mode,
            policy,
            temp,
            move_source,
            source_manifest,
        })
    }

    pub(crate) fn publish_transfer(&self, prepared: PreparedTransfer) -> Result<PublishedTransfer> {
        use ConflictPolicy::{Overwrite, Rename};
        let PreparedTransfer {
            paths,
            source_path,
            destination,
            mode,
            policy,
            temp,
            move_source,
            source_manifest,
        } = prepared;
        let (from, _) = self.parent(&source_path)?;
        let (to, new_name) = self.transfer_target(&destination, &paths.source_stat)?;
        if !same_inode(&fs::fstat(&paths.from)?, &fs::fstat(&from)?)
            || !same_inode(&fs::fstat(&paths.to)?, &fs::fstat(&to)?)
        {
            return Err(transfer_changed());
        }
        if mode == TransferMode::Move {
            let stat = fs::statat(&from, &paths.old_name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !move_source::same_version(&paths.source_stat, &stat) {
                return Err(transfer_changed());
            }
        }
        let target = stat_optional(&to, &new_name)?;
        match (&paths.target, &target) {
            (Some(expected), Some(actual)) if move_source::same_version(expected, actual) => {}
            (None, None) => {}
            _ => return Err(transfer_changed()),
        }
        let conflict = paths.conflict();
        let (changed_paths, item_count) = source_manifest.map_or((Vec::new(), 0), |manifest| {
            let (paths, count) = manifest.changed_paths(paths.source(), &source_path);
            (paths, count)
        });
        let TransferPaths {
            from,
            old_name,
            source_stat,
            to,
            new_name,
            target,
        } = paths;
        let source = TransferItem {
            parent: &from,
            name: &old_name,
            stat: &source_stat,
        };
        let mut publication = Publication::prepared(source, &to, temp, move_source);
        let entry = match policy {
            None => {
                if !publication.publish(&new_name, None)? {
                    return Err(Errno::EXIST.into());
                }
                entry_at(&to, &new_name, &destination)?
            }
            Some(policy) => {
                let conflict = conflict
                    .ok_or_else(|| Error::conflict("目标已不存在，请重新检查冲突后重试"))?;
                match (policy, conflict) {
                    (Rename, _) => {
                        let prefix_len = destination.len() - new_name.to_bytes().len();
                        let limit = MAX_PATH.saturating_sub(prefix_len);
                        let renamed = publication.publish_renamed(&new_name, limit)?;
                        let path = format!(
                            "{}{}",
                            &destination[..prefix_len],
                            renamed.to_str().map_err(|_| Error::internal())?
                        );
                        entry_at(&to, &renamed, &path)?
                    }
                    (Overwrite, TransferConflict::File) => {
                        publication.publish(&new_name, target.as_ref())?;
                        entry_at(&to, &new_name, &destination)?
                    }
                    _ => return Err(Error::conflict("冲突策略已变化，请重新检查后重试")),
                }
            }
        };
        let cleanup = publication.move_source.take().map(|tree| MoveCleanup {
            tree,
            parent: from,
            name: old_name,
            stat: source_stat,
        });
        Ok(PublishedTransfer {
            result: CopyResult {
                entry,
                item_count,
                changed_paths,
            },
            cleanup,
        })
    }

    fn transfer_paths(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
    ) -> Result<TransferPaths> {
        validate_path(destination, false)?;
        let (from, old_name) = self.parent(source)?;
        let source_stat = fs::statat(&from, &old_name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = Kind::from(&source_stat);
        if mode == TransferMode::Copy
            && FileType::from_raw_mode(source_stat.st_mode) == FileType::Unknown
        {
            return Err(unsupported_node());
        }
        if kind == Kind::Directory && is_descendant(source, destination) {
            return Err(into_descendant());
        }
        let (to, new_name) = self.transfer_target(destination, &source_stat)?;
        let target = stat_optional(&to, &new_name)?;
        Ok(TransferPaths {
            from,
            old_name,
            source_stat,
            to,
            new_name,
            target,
        })
    }

    fn transfer_target(&self, destination: &str, source_stat: &Stat) -> Result<(OwnedFd, CString)> {
        self.parent_with(destination, |dir| {
            if Kind::from(source_stat) == Kind::Directory
                && same_inode(source_stat, &fs::fstat(dir)?)
            {
                return Err(into_descendant());
            }
            Ok(())
        })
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
    }

    pub fn start_upload(&self, path: &str) -> Result<(Temp, File)> {
        let (parent, name) = self.parent(path)?;
        ensure_vacant(&parent, &name)?;
        let temp = Temp::new(parent, false)?;
        let file = temp.open_new()?;
        Ok((temp, file))
    }

    pub fn finish_upload(&self, path: &str, temp: Temp) -> Result<Entry> {
        let (parent, name) = self.parent(path)?;
        let registered = fs::fstat(&parent)?;
        let staged = fs::fstat(&temp.parent)?;
        if registered.st_dev != staged.st_dev || registered.st_ino != staged.st_ino {
            return Err(Error::conflict("上传期间目标目录已变化，请重试"));
        }
        temp.commit(&name, path)
    }
}

struct TransferPaths {
    from: OwnedFd,
    old_name: CString,
    source_stat: Stat,
    to: OwnedFd,
    new_name: CString,
    target: Option<Stat>,
}

pub(crate) struct PreparedTransfer {
    paths: TransferPaths,
    source_path: String,
    destination: String,
    mode: TransferMode,
    policy: Option<ConflictPolicy>,
    temp: Option<Temp>,
    move_source: Option<MoveSource>,
    source_manifest: Option<CopySnapshot>,
}

pub(crate) struct PublishedTransfer {
    result: CopyResult,
    cleanup: Option<MoveCleanup>,
}

struct MoveCleanup {
    tree: MoveSource,
    parent: OwnedFd,
    name: CString,
    stat: Stat,
}

impl PublishedTransfer {
    pub(crate) fn finish(self) -> Result<CopyResult> {
        if let Some(cleanup) = self.cleanup {
            let source = TransferItem {
                parent: &cleanup.parent,
                name: &cleanup.name,
                stat: &cleanup.stat,
            };
            cleanup.tree.remove(source).map_err(|_| {
                Error::conflict("目标副本已生成，但源项目未完全移除；请检查两端，不要重复移动")
            })?;
            fs::fsync(&cleanup.parent)?;
        }
        Ok(self.result)
    }
}

impl TransferPaths {
    fn source(&self) -> TransferItem<'_> {
        TransferItem {
            parent: &self.from,
            name: &self.old_name,
            stat: &self.source_stat,
        }
    }

    fn conflict(&self) -> Option<TransferConflict> {
        let target = self.target.as_ref()?;
        Some(if same_inode(&self.source_stat, target) {
            TransferConflict::SameEntry
        } else {
            match (Kind::from(&self.source_stat), Kind::from(target)) {
                (Kind::File, Kind::File) => TransferConflict::File,
                (Kind::Directory, Kind::Directory) => TransferConflict::Directory,
                _ => TransferConflict::Other,
            }
        })
    }
}

#[derive(Clone, Copy)]
struct TransferItem<'a> {
    parent: &'a OwnedFd,
    name: &'a CStr,
    stat: &'a Stat,
}

impl TransferItem<'_> {
    fn verify(self) -> Result<()> {
        let current = stat_optional(self.parent, self.name)?.ok_or_else(transfer_changed)?;
        self.verify_stat(&current)
    }

    fn verify_stat(self, current: &Stat) -> Result<()> {
        if !same_inode(self.stat, current)
            || FileType::from_raw_mode(self.stat.st_mode)
                != FileType::from_raw_mode(current.st_mode)
        {
            return Err(transfer_changed());
        }
        Ok(())
    }
}

// A copy is fully staged once, then can retry publication to different vacant names.
struct Publication<'a> {
    source: TransferItem<'a>,
    target: &'a OwnedFd,
    temp: Option<Temp>,
    move_source: Option<MoveSource>,
    defer_source_cleanup: bool,
}

impl<'a> Publication<'a> {
    #[cfg(test)]
    fn new(mode: TransferMode, source: TransferItem<'a>, target: &'a OwnedFd) -> Result<Self> {
        let temp = if mode == TransferMode::Copy {
            Some(Temp::copy_from(source, rustix::io::dup(target)?, None)?)
        } else {
            None
        };
        Ok(Self {
            source,
            target,
            temp,
            move_source: None,
            defer_source_cleanup: false,
        })
    }

    fn prepared(
        source: TransferItem<'a>,
        target: &'a OwnedFd,
        temp: Option<Temp>,
        move_source: Option<MoveSource>,
    ) -> Self {
        Self {
            source,
            target,
            temp,
            move_source,
            defer_source_cleanup: true,
        }
    }

    // EXDEV alone triggers the copy fallback; only an occupied NOREPLACE name is retried.
    fn publish(&mut self, name: &CStr, overwrite: Option<&Stat>) -> Result<bool> {
        loop {
            if let Some(tree) = &self.move_source {
                tree.verify(self.source)?;
            } else if self.temp.is_none() {
                self.source.verify()?;
            }
            let flags = if let Some(stat) = overwrite {
                let current = stat_optional(self.target, name)?.ok_or_else(transfer_changed)?;
                if Kind::from(&current) != Kind::File
                    || file_version(stat) != file_version(&current)
                {
                    return Err(transfer_changed());
                }
                RenameFlags::empty()
            } else {
                RenameFlags::NOREPLACE
            };
            let result = match &self.temp {
                Some(temp) => temp.rename(name, flags),
                None => fs::renameat_with(
                    self.source.parent,
                    self.source.name,
                    self.target,
                    name,
                    flags,
                ),
            };
            match result {
                Ok(()) => {
                    fs::fsync(self.target)?;
                    if let Some(tree) = &self.move_source
                        && !self.defer_source_cleanup
                    {
                        tree.remove(self.source).map_err(|_| {
                            Error::conflict(
                                "目标副本已生成，但源项目未完全移除；请检查两端，不要重复移动",
                            )
                        })?;
                        fs::fsync(self.source.parent)?;
                    } else if self.temp.is_none() {
                        fs::fsync(self.source.parent)?;
                    }
                    return Ok(true);
                }
                Err(Errno::EXIST) if overwrite.is_none() => return Ok(false),
                Err(Errno::XDEV) if self.temp.is_none() => {
                    if overwrite.is_none() && stat_optional(self.target, name)?.is_some() {
                        return Ok(false);
                    }
                    let tree = MoveSource::capture(self.source)?;
                    self.temp = Some(Temp::copy_from(
                        self.source,
                        rustix::io::dup(self.target)?,
                        Some(&tree),
                    )?);
                    self.move_source = Some(tree);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    fn publish_renamed(&mut self, name: &CStr, limit: usize) -> Result<CString> {
        let fs_limit = fs::fstatvfs(self.target)?.f_namemax as usize;
        let limit = limit.min(MAX_NAME).min(fs_limit);
        for _ in 0..16 {
            let id = random_id()?;
            let suffix = format!(" ({})", &id[..12]);
            let candidate = renamed_name(name, Kind::from(self.source.stat), limit, &suffix)?;
            if self.publish(&candidate, None)? {
                return Ok(candidate);
            }
        }
        Err(Error::conflict("无法生成不重复的名称，请重试"))
    }
}

fn renamed_name(name: &CStr, kind: Kind, limit: usize, suffix: &str) -> Result<CString> {
    let budget = limit
        .checked_sub(suffix.len())
        .filter(|&room| room > 0)
        .ok_or_else(|| Error::conflict("目标路径没有足够的空间生成新名称"))?;
    let bytes = name.to_bytes();
    let (stem, extension) = if kind == Kind::File {
        bytes
            .iter()
            .rposition(|&byte| byte == b'.')
            .filter(|&at| at > 0 && at + 1 < bytes.len() && bytes.len() - at < budget)
            .map_or((bytes, &[][..]), |at| bytes.split_at(at))
    } else {
        (bytes, &[][..])
    };
    let mut end = stem.len().min(budget - extension.len());
    if let Ok(text) = std::str::from_utf8(stem) {
        while !text.is_char_boundary(end) {
            end -= 1;
        }
    }
    let mut renamed = stem[..end].to_vec();
    renamed.extend_from_slice(suffix.as_bytes());
    renamed.extend_from_slice(extension);
    CString::new(renamed).map_err(|_| Error::internal())
}

pub(crate) struct Temp {
    parent: OwnedFd,
    name: CString,
    directory: bool,
    active: std::cell::Cell<bool>,
}

impl Temp {
    fn new(parent: OwnedFd, directory: bool) -> Result<Self> {
        let name = CString::new(format!("{TEMP_PREFIX}{}", random_id()?))
            .map_err(|_| Error::internal())?;
        Ok(Self {
            parent,
            name,
            directory,
            active: false.into(),
        })
    }

    fn open_new(&self) -> Result<File> {
        let file = create_file(&self.parent, &self.name, 0o600)?;
        self.active.set(true);
        Ok(file)
    }

    fn mkdir(&self) -> Result<OwnedFd> {
        fs::mkdirat(&self.parent, &self.name, Mode::from_bits_truncate(0o700))?;
        self.active.set(true);
        Ok(fs::openat(
            &self.parent,
            &self.name,
            dir_flags(),
            Mode::empty(),
        )?)
    }

    fn commit(self, dest: &CStr, path: &str) -> Result<Entry> {
        self.rename(dest, RenameFlags::NOREPLACE)?;
        entry_at(&self.parent, dest, path)
    }

    fn rename(&self, dest: &CStr, flags: RenameFlags) -> rustix::io::Result<()> {
        fs::renameat_with(&self.parent, &self.name, &self.parent, dest, flags)?;
        self.active.set(false);
        Ok(())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.active.get() {
            if self.directory {
                // Copy may create a child at MAX_DEPTH before a failed traversal.
                if let Ok(mount) = move_source::mount_id(&self.parent) {
                    let _ = remove_at(&self.parent, &self.name, MAX_DEPTH + 1, true, Some(mount));
                }
            } else {
                let _ = fs::unlinkat(&self.parent, &self.name, AtFlags::empty());
            }
        }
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
        self.remaining = self.remaining.checked_sub(1).ok_or(Error(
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

fn remove_at(
    parent: &OwnedFd,
    name: &CStr,
    remaining: usize,
    staged: bool,
    expected_mount: Option<u64>,
) -> Result<()> {
    if remaining == 0 {
        return Err(Error::bad_path());
    }
    let (pinned, stat) = pin_entry(parent, name)?;
    if let Some(mount) = expected_mount {
        if move_source::mount_id(&pinned)? != mount {
            return Err(Error::conflict("不能删除挂载点或挂载点中的内容"));
        }
    }
    if Kind::from(&stat) == Kind::Directory {
        if staged && stat.st_mode & 0o700 != 0o700 {
            // A staged move may already have restored a read-only directory's permissions.
            set_pinned_mode(&pinned, Mode::RWXU)?;
        }
        let dir = fs::openat(&pinned, c".", dir_flags(), Mode::empty())?;
        for item in Dir::read_from(&dir)? {
            let item = item?;
            if !is_dot(item.file_name()) {
                remove_at(
                    &dir,
                    item.file_name(),
                    remaining - 1,
                    staged,
                    expected_mount,
                )?;
            }
        }
        fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    } else {
        fs::unlinkat(parent, name, AtFlags::empty())?;
    }
    Ok(())
}

fn is_dot(name: &CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

fn changed() -> Error {
    Error::conflict("文件已被修改，请重新打开后再保存")
}

fn unsupported_node() -> Error {
    Error::unsupported("无法复制未知的文件系统节点类型")
}

fn text_too_large() -> Error {
    Error(StatusCode::PAYLOAD_TOO_LARGE, "文本预览和编辑上限为 16 MiB")
}

fn check_text(path: &str, stat: &Stat, as_text: bool) -> Result<()> {
    let entry = Entry::new(path, stat);
    if !matches!(
        (as_text, entry.kind, entry.mime),
        (false, Kind::File, Some("text/plain; charset=utf-8")) | (true, Kind::File, None)
    ) {
        return Err(Error::unsupported("此文件类型不支持文本预览或编辑"));
    }
    if entry.size > MAX_TEXT as u64 {
        return Err(text_too_large());
    }
    Ok(())
}

fn read_validated_text(file: &File, version: &str) -> Result<String> {
    let mut bytes = Vec::new();
    file.take(MAX_TEXT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_TEXT {
        return Err(text_too_large());
    }
    if version != file_version(&fs::fstat(file)?) {
        return Err(changed());
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "此文件不是有效的 UTF-8 文本",
        )
    })?;
    if text.contains('\0') {
        return Err(Error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "此文件包含二进制内容",
        ));
    }
    Ok(text)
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
