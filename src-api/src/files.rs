use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;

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

#[derive(Serialize)]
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
pub(crate) struct Listing {
    directory: Entry,
    entries: Vec<Entry>,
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

pub(crate) struct OpenFile {
    pub file: File,
    pub size: u64,
    pub entry: Entry,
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
#[serde(rename_all = "kebab-case")]
pub(crate) enum ConflictPolicy {
    Overwrite,
    Rename,
    MergeOverwrite,
    MergeRename,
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
pub(crate) struct TransferCheck {
    conflict: Option<TransferConflict>,
}

impl Files {
    pub fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: fs::open(root, dir_flags(), Mode::empty())?,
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

    pub fn list(&self, path: &str, nearest: bool) -> Result<Listing> {
        validate_path(path, true)?;
        let (dir, path) = self.resolve_directory(path, nearest, |_| Ok(()))?;
        let directory = Entry::new(path, &fs::fstat(&dir)?);
        let mut entries = Vec::new();
        for item in Dir::read_from(&dir)? {
            let item = item?;
            let name = item.file_name();
            let Ok(display_name) = name.to_str() else {
                continue;
            };
            let child = if path.is_empty() {
                display_name.into()
            } else {
                format!("{path}/{display_name}")
            };
            if validate_path(&child, false).is_err() {
                continue;
            }
            match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => entries.push(Entry::new(&child, &stat)),
                Err(Errno::NOENT) => continue,
                Err(err) => return Err(err.into()),
            }
        }
        entries.sort_unstable_by(|a, b| {
            (a.kind != Kind::Directory)
                .cmp(&(b.kind != Kind::Directory))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Listing { directory, entries })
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
        let access = if as_text {
            OFlags::RDWR
        } else {
            OFlags::WRONLY
        };
        let (original, stat) = open_regular(&parent, &name, access)?;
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

    pub fn move_entry(&self, source: &str, destination: &str) -> Result<Entry> {
        check_destination(source, destination)?;
        let (from, old_name) = self.parent(source)?;
        let (to, new_name) = self.parent(destination)?;
        fs::renameat_with(&from, &old_name, &to, &new_name, RenameFlags::NOREPLACE)?;
        entry_at(&to, &new_name, destination)
    }

    pub fn copy(&self, source: &str, destination: &str) -> Result<Entry> {
        check_destination(source, destination)?;
        let (from, old_name) = self.parent(source)?;
        let (to, new_name) = self.parent(destination)?;
        ensure_vacant(&to, &new_name)?;
        let src_stat = fs::statat(&from, &old_name, AtFlags::SYMLINK_NOFOLLOW)?;
        let is_dir = match Kind::from(&src_stat) {
            Kind::Directory => true,
            Kind::File => false,
            _ => return Err(copy_unsupported()),
        };
        let temp = Temp::new(to, is_dir)?;
        if is_dir {
            let source_dir = fs::openat(&from, &old_name, dir_flags(), Mode::empty())?;
            let dest_dir = temp.mkdir()?;
            copy_dir(&source_dir, &dest_dir, 0)?;
        } else {
            io::copy(
                &mut regular_file(&from, &old_name)?.0,
                &mut temp.open_new()?,
            )?;
        }
        temp.commit(&new_name, destination)
    }

    pub fn check_transfer(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
    ) -> Result<TransferCheck> {
        let paths = self.transfer_paths(mode, source, destination, false)?;
        Ok(TransferCheck {
            conflict: paths.conflict(),
        })
    }

    pub fn transfer_with_policy(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        policy: ConflictPolicy,
    ) -> Result<Entry> {
        use ConflictPolicy::{MergeOverwrite, MergeRename, Overwrite, Rename};
        let merging = matches!(policy, MergeOverwrite | MergeRename);
        // The check endpoint is advisory. Resolve and classify again under the write lock.
        let paths = self.transfer_paths(mode, source, destination, merging)?;
        let conflict = paths
            .conflict()
            .ok_or_else(|| Error::conflict("目标已不存在，请重新检查冲突后重试"))?;
        let item = paths.source();
        let target = paths.target.as_ref().ok_or_else(Error::internal)?;
        match (policy, conflict) {
            (Rename, _) => {
                let prefix_len = destination.len() - paths.new_name.as_bytes().len();
                let limit = MAX_PATH - prefix_len;
                let publication = Publication::new(mode, item, &paths.to)?;
                let name = publication.publish_renamed(&paths.new_name, limit, |_| false)?;
                let path = format!(
                    "{}{}",
                    &destination[..prefix_len],
                    name.to_str().map_err(|_| Error::internal())?
                );
                entry_at(&paths.to, &name, &path)
            }
            (Overwrite, TransferConflict::File) => {
                Publication::new(mode, item, &paths.to)?.publish(&paths.new_name, Some(target))?;
                entry_at(&paths.to, &paths.new_name, destination)
            }
            (MergeOverwrite | MergeRename, TransferConflict::Directory) => {
                if paths.into_ancestor {
                    return Err(Error::conflict("不能将目录合并到其上级目录"));
                }
                let options = MergeOptions {
                    mode,
                    rename_files: matches!(policy, MergeRename),
                };
                let target = TransferItem {
                    parent: &paths.to,
                    name: &paths.new_name,
                    stat: target,
                };
                options.merge(item, target, destination)
            }
            (_, TransferConflict::SameEntry | TransferConflict::Other) => {
                Err(Error::conflict("此冲突只允许重命名"))
            }
            (Overwrite, _) => Err(Error::conflict("只能覆盖同名的普通文件")),
            (MergeOverwrite | MergeRename, _) => Err(Error::conflict("只能合并同名的目录")),
        }
    }

    fn transfer_paths(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        merging: bool,
    ) -> Result<TransferPaths> {
        validate_path(destination, false)?;
        let mut source_ancestors = Vec::new();
        let (from, old_name) = self.parent_with(source, |dir| {
            if merging {
                source_ancestors.push(fs::fstat(dir)?);
            }
            Ok(())
        })?;
        let source_stat = fs::statat(&from, &old_name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = Kind::from(&source_stat);
        if mode == TransferMode::Copy && !matches!(kind, Kind::File | Kind::Directory) {
            return Err(copy_unsupported());
        }
        if kind == Kind::Directory && is_descendant(source, destination) {
            return Err(into_descendant());
        }
        let (to, new_name) = self.parent_with(destination, |dir| {
            if kind == Kind::Directory && same_inode(&source_stat, &fs::fstat(dir)?) {
                return Err(into_descendant());
            }
            Ok(())
        })?;
        let target = stat_optional(&to, &new_name)?;
        let into_ancestor = kind == Kind::Directory
            && target.as_ref().is_some_and(|target| {
                is_descendant(destination, source)
                    || source_ancestors
                        .iter()
                        .any(|ancestor| same_inode(ancestor, target))
            });
        Ok(TransferPaths {
            from,
            old_name,
            source_stat,
            to,
            new_name,
            target,
            into_ancestor,
        })
    }

    pub fn delete(&self, path: &str) -> Result<()> {
        let (parent, name) = self.parent(path)?;
        remove_at(&parent, &name, MAX_DEPTH)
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
    into_ancestor: bool,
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
        if !same_inode(self.stat, current) || Kind::from(self.stat) != Kind::from(current) {
            return Err(transfer_changed());
        }
        Ok(())
    }

    fn open_directory(self) -> Result<OwnedFd> {
        let dir = fs::openat(self.parent, self.name, dir_flags(), Mode::empty())?;
        self.verify_stat(&fs::fstat(&dir)?)?;
        Ok(dir)
    }
}

// A copy is fully staged once, then can retry publication to different vacant names.
struct Publication<'a> {
    source: TransferItem<'a>,
    target: &'a OwnedFd,
    temp: Option<Temp>,
}

impl<'a> Publication<'a> {
    fn new(mode: TransferMode, source: TransferItem<'a>, target: &'a OwnedFd) -> Result<Self> {
        let temp = if mode == TransferMode::Copy {
            let kind = Kind::from(source.stat);
            let temp = Temp::new(rustix::io::dup(target)?, kind == Kind::Directory)?;
            match kind {
                Kind::Directory => copy_dir(&source.open_directory()?, &temp.mkdir()?, 0)?,
                Kind::File => {
                    let (file, stat) = regular_file(source.parent, source.name)?;
                    source.verify_stat(&stat)?;
                    io::copy(&mut &file, &mut temp.open_new()?)?;
                }
                _ => return Err(copy_unsupported()),
            }
            Some(temp)
        } else {
            None
        };
        Ok(Self {
            source,
            target,
            temp,
        })
    }

    // Returns false only for an occupied NOREPLACE destination, so random-name retries
    // cannot swallow errors such as a cross-filesystem move.
    fn publish(&self, name: &CStr, overwrite: Option<&Stat>) -> Result<bool> {
        self.source.verify()?;
        let flags = if let Some(stat) = overwrite {
            TransferItem {
                parent: self.target,
                name,
                stat,
            }
            .verify()?;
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
            Ok(()) => Ok(true),
            Err(Errno::EXIST) if overwrite.is_none() => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn publish_renamed(
        &self,
        name: &CStr,
        limit: usize,
        reserved: impl Fn(&CStr) -> bool,
    ) -> Result<CString> {
        let fs_limit = fs::fstatvfs(self.target)?.f_namemax as usize;
        let limit = limit.min(MAX_NAME).min(fs_limit);
        for _ in 0..16 {
            let id = random_id()?;
            let suffix = format!(" ({})", &id[..12]);
            let candidate = renamed_name(name, Kind::from(self.source.stat), limit, &suffix)?;
            if !reserved(&candidate) && self.publish(&candidate, None)? {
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

struct MergeOptions {
    mode: TransferMode,
    rename_files: bool,
}

struct MergeChild {
    name: CString,
    source: Stat,
    target: MergeTarget,
}

enum MergeTarget {
    Vacant,
    File(Stat),
    Directory(Stat, Vec<MergeChild>),
}

impl MergeOptions {
    fn merge(
        &self,
        source: TransferItem<'_>,
        target: TransferItem<'_>,
        destination: &str,
    ) -> Result<Entry> {
        let from = source.open_directory()?;
        let to = target.open_directory()?;
        // Validate even non-overlapping source subtrees before changing any entries.
        let plan = self.plan(&from, Some(&to), 0)?;
        self.apply_plan(source, target, destination, &plan)
    }

    fn apply_plan(
        &self,
        source: TransferItem<'_>,
        target: TransferItem<'_>,
        destination: &str,
        plan: &[MergeChild],
    ) -> Result<Entry> {
        let mut changed = false;
        let result = (|| {
            self.apply(source, target, plan, &mut changed)?;
            let stat = stat_optional(target.parent, target.name)?.ok_or_else(transfer_changed)?;
            target.verify_stat(&stat)?;
            Ok(Entry::new(destination, &stat))
        })();
        result.map_err(|error: Error| {
            if changed {
                Error(
                    error.0,
                    "合并未完成，部分项目已处理；请检查源目录和目标目录后重试",
                )
            } else {
                error
            }
        })
    }

    fn plan(&self, from: &OwnedFd, to: Option<&OwnedFd>, depth: usize) -> Result<Vec<MergeChild>> {
        if depth >= MAX_DEPTH {
            return Err(Error::bad_path());
        }
        let mut plan = Vec::new();
        for item in Dir::read_from(from)? {
            let item = item?;
            let name = item.file_name();
            if is_dot(name) {
                continue;
            }
            if name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
                // Copy skips internal upload staging just like a normal directory copy.
                if self.mode == TransferMode::Copy {
                    continue;
                }
                return Err(Error::conflict("源目录包含临时项目，请稍后再合并"));
            }
            let source = fs::statat(from, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let source_item = TransferItem {
                parent: from,
                name,
                stat: &source,
            };
            let occupied = match to {
                Some(dir) => stat_optional(dir, name)?.map(|stat| (dir, stat)),
                None => None,
            };
            let target = match (Kind::from(&source), occupied) {
                (Kind::File, None) => MergeTarget::Vacant,
                (Kind::Directory, None) => {
                    self.plan(&source_item.open_directory()?, None, depth + 1)?;
                    MergeTarget::Vacant
                }
                (Kind::File, Some((_, target))) if Kind::from(&target) == Kind::File => {
                    if !self.rename_files && same_inode(&source, &target) {
                        return Err(Error::conflict(
                            "合并时不能覆盖同一文件的硬链接，请改用合并并重命名",
                        ));
                    }
                    MergeTarget::File(target)
                }
                (Kind::Directory, Some((dir, target)))
                    if Kind::from(&target) == Kind::Directory =>
                {
                    if same_inode(&source, &target) {
                        return Err(Error::conflict("不能将目录合并到自身"));
                    }
                    let target_item = TransferItem {
                        parent: dir,
                        name,
                        stat: &target,
                    };
                    let children = self.plan(
                        &source_item.open_directory()?,
                        Some(&target_item.open_directory()?),
                        depth + 1,
                    )?;
                    MergeTarget::Directory(target, children)
                }
                (_, Some(_)) => {
                    return Err(Error::conflict(
                        "合并中存在类型不同的同名项目、符号链接或特殊文件；未覆盖这些项目",
                    ));
                }
                (_, None) => {
                    return Err(Error::unsupported("合并的源目录不能包含符号链接或特殊文件"));
                }
            };
            if to.is_some() {
                plan.push(MergeChild {
                    name: name.to_owned(),
                    source,
                    target,
                });
            }
        }
        Ok(plan)
    }

    fn apply(
        &self,
        source: TransferItem<'_>,
        target: TransferItem<'_>,
        plan: &[MergeChild],
        changed: &mut bool,
    ) -> Result<()> {
        let from = source.open_directory()?;
        let to = target.open_directory()?;
        let reserved: BTreeSet<&CStr> = if self.rename_files {
            plan.iter().map(|child| child.name.as_c_str()).collect()
        } else {
            BTreeSet::new()
        };
        // Install vacant siblings first, including on case-insensitive filesystems.
        // Also reserve source names, so a randomly named file cannot take a sibling's path.
        for child in plan
            .iter()
            .filter(|child| !matches!(child.target, MergeTarget::File(_)))
            .chain(
                plan.iter()
                    .filter(|child| matches!(child.target, MergeTarget::File(_))),
            )
        {
            let name = &child.name;
            let item = TransferItem {
                parent: &from,
                name,
                stat: &child.source,
            };
            match &child.target {
                MergeTarget::Vacant => {
                    if !Publication::new(self.mode, item, &to)?.publish(name, None)? {
                        return Err(transfer_changed());
                    }
                }
                MergeTarget::File(stat) if self.rename_files => {
                    TransferItem {
                        parent: &to,
                        name,
                        stat,
                    }
                    .verify()?;
                    Publication::new(self.mode, item, &to)?.publish_renamed(
                        name,
                        MAX_NAME,
                        |candidate| reserved.contains(candidate),
                    )?;
                }
                MergeTarget::File(stat) => {
                    Publication::new(self.mode, item, &to)?.publish(name, Some(stat))?;
                }
                MergeTarget::Directory(stat, children) => {
                    let target_item = TransferItem {
                        parent: &to,
                        name,
                        stat,
                    };
                    self.apply(item, target_item, children, changed)?;
                    continue;
                }
            }
            *changed = true;
        }
        if self.mode == TransferMode::Move {
            source.verify()?;
            // Do not delete any new or unplanned entries; rmdir must see an empty directory.
            fs::unlinkat(source.parent, source.name, AtFlags::REMOVEDIR)?;
            *changed = true;
        }
        Ok(())
    }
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
                // copy_dir can create a child at MAX_DEPTH before a failed traversal.
                let _ = remove_at(&self.parent, &self.name, MAX_DEPTH + 1);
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

fn copy_dir(source: &OwnedFd, target: &OwnedFd, depth: usize) -> Result<()> {
    if depth >= MAX_DEPTH {
        return Err(Error::bad_path());
    }
    for item in Dir::read_from(source)? {
        let item = item?;
        let name = item.file_name();
        if is_dot(name) || name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
            continue;
        }
        let stat = fs::statat(source, name, AtFlags::SYMLINK_NOFOLLOW)?;
        match Kind::from(&stat) {
            Kind::Directory => {
                let child = fs::openat(source, name, dir_flags(), Mode::empty())?;
                fs::mkdirat(target, name, Mode::from_bits_truncate(0o755))?;
                let dest = fs::openat(target, name, dir_flags(), Mode::empty())?;
                copy_dir(&child, &dest, depth + 1)?;
            }
            Kind::File => {
                io::copy(
                    &mut regular_file(source, name)?.0,
                    &mut create_file(target, name, 0o644)?,
                )?;
            }
            _ => return Err(copy_unsupported()),
        }
    }
    Ok(())
}

fn remove_at(parent: &OwnedFd, name: &CStr, remaining: usize) -> Result<()> {
    if remaining == 0 {
        return Err(Error::bad_path());
    }
    let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if Kind::from(&stat) == Kind::Directory {
        let dir = fs::openat(parent, name, dir_flags(), Mode::empty())?;
        for item in Dir::read_from(&dir)? {
            let item = item?;
            if !is_dot(item.file_name()) {
                remove_at(&dir, item.file_name(), remaining - 1)?;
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

fn copy_unsupported() -> Error {
    Error::unsupported("不能复制符号链接或特殊文件，也不能复制包含它们的目录")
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

#[cfg(test)]
mod transfer_tests {
    use super::*;

    #[test]
    fn merge_reports_partial_progress_and_keeps_unplanned_source_entries() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("from");
        let to = root.path().join("to");
        std::fs::create_dir(&from).unwrap();
        std::fs::create_dir(&to).unwrap();
        std::fs::write(from.join("planned"), b"planned").unwrap();

        let files = Files::new(root.path()).unwrap();
        let paths = files
            .transfer_paths(TransferMode::Move, "from", "to", true)
            .unwrap();
        let source = paths.source();
        let target = TransferItem {
            parent: &paths.to,
            name: &paths.new_name,
            stat: paths.target.as_ref().unwrap(),
        };
        let options = MergeOptions {
            mode: TransferMode::Move,
            rename_files: false,
        };
        let plan = options
            .plan(
                &source.open_directory().unwrap(),
                Some(&target.open_directory().unwrap()),
                0,
            )
            .unwrap();
        // Model a filesystem writer outside the API adding an entry after planning.
        std::fs::write(from.join("late"), b"do not remove").unwrap();
        let error = options
            .apply_plan(source, target, "to", &plan)
            .err()
            .unwrap();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert!(error.1.contains("部分项目已处理"));
        assert_eq!(std::fs::read(from.join("late")).unwrap(), b"do not remove");
        assert!(!from.join("planned").exists());
        assert_eq!(std::fs::read(to.join("planned")).unwrap(), b"planned");
        assert!(!to.join("late").exists());
    }
}
