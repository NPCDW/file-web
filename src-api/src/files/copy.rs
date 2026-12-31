use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use move_source::same_version;

pub(super) struct CopySnapshot {
    root: CopyNode,
    changes: BTreeSet<PathBuf>,
    item_count: u64,
}

impl CopySnapshot {
    pub(super) fn count(source: TransferItem<'_>) -> Result<u64> {
        let (pinned, stat) = pin_entry(source.parent, source.name)?;
        source.verify_stat(&stat)?;
        count_node(&pinned, &stat, 0)
    }

    pub(super) fn stage(
        source: TransferItem<'_>,
        target: &Destination,
        path: &str,
        progress: Option<Arc<CopyProgress>>,
    ) -> Result<(Temp, Self)> {
        let (pinned, stat) = pin_entry(source.parent, source.name)?;
        source.verify_stat(&stat)?;
        let path = Path::new(path);
        let mut changes = BTreeSet::new();
        let root = CopyNode::capture(&pinned, stat, path, 0, &mut changes)?;
        let item_count = root.count();
        if let Some(progress) = &progress {
            progress.set_total(item_count);
        }
        let mut watch = CopyWatch {
            before: Some(&root),
            path: path.to_owned(),
            changes: &mut changes,
        };
        if !same_version(source.stat, &stat) {
            watch.changed();
        }
        let temp = Temp::copy_pinned(&pinned, &stat, target, None, Some(watch), progress)?;
        Ok((
            temp,
            Self {
                root,
                changes,
                item_count,
            },
        ))
    }

    pub(super) fn changed_paths(
        mut self,
        source: TransferItem<'_>,
        path: &str,
    ) -> (Vec<String>, u64) {
        let mut watch = CopyWatch {
            before: Some(&self.root),
            path: PathBuf::from(path),
            changes: &mut self.changes,
        };
        watch.compare_current(source.parent, source.name);
        let paths = self
            .changes
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        (paths, self.item_count)
    }
}

struct CopyNode {
    stat: Stat,
    children: BTreeMap<CString, CopyNode>,
}

impl CopyNode {
    fn count(&self) -> u64 {
        1 + self.children.values().map(Self::count).sum::<u64>()
    }

    fn capture(
        fd: &OwnedFd,
        stat: Stat,
        path: &Path,
        depth: usize,
        changes: &mut BTreeSet<PathBuf>,
    ) -> Result<Self> {
        let mut children = BTreeMap::new();
        if Kind::from(&stat) == Kind::Directory {
            if depth >= MAX_DEPTH {
                return Err(Error::bad_path());
            }
            for name in copy_names(fd)? {
                let path = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
                match pin_entry(fd, &name) {
                    Ok((child, stat)) => {
                        children.insert(
                            name,
                            Self::capture(&child, stat, &path, depth + 1, changes)?,
                        );
                    }
                    Err(err) if err.0 == StatusCode::NOT_FOUND => {
                        changes.insert(path);
                    }
                    Err(err) => return Err(err),
                }
            }
            if !same_version(&stat, &fs::fstat(fd)?) {
                changes.insert(path.to_owned());
            }
        }
        Ok(Self { stat, children })
    }
}

fn count_node(fd: &OwnedFd, stat: &Stat, depth: usize) -> Result<u64> {
    if Kind::from(stat) != Kind::Directory {
        return Ok(1);
    }
    if depth >= MAX_DEPTH {
        return Err(Error::bad_path());
    }
    let mut count = 1u64;
    for name in copy_names(fd)? {
        let (child, stat) = pin_entry(fd, &name)?;
        count = count.saturating_add(count_node(&child, &stat, depth + 1)?);
    }
    Ok(count)
}

struct CopyWatch<'a> {
    before: Option<&'a CopyNode>,
    path: PathBuf,
    changes: &'a mut BTreeSet<PathBuf>,
}

impl CopyWatch<'_> {
    fn child(&mut self, name: &CStr) -> CopyWatch<'_> {
        CopyWatch {
            before: self.before.and_then(|node| node.children.get(name)),
            path: self.path.join(std::ffi::OsStr::from_bytes(name.to_bytes())),
            changes: self.changes,
        }
    }

    fn changed(&mut self) {
        self.changes.insert(self.path.clone());
    }

    fn observe(&mut self, stat: &Stat) {
        if !self
            .before
            .is_some_and(|node| same_version(&node.stat, stat))
        {
            self.changed();
        }
    }

    fn compare_current(&mut self, parent: &OwnedFd, name: &CStr) {
        let Ok((fd, stat)) = pin_entry(parent, name) else {
            // The staged bytes are already available, even if the source vanished
            // or can no longer be inspected.
            self.changed();
            return;
        };
        self.observe(&stat);
        let Some(before) = self.before else { return };
        if Kind::from(&stat) != Kind::Directory || !same_inode(&before.stat, &stat) {
            return;
        }
        let Ok(current) = copy_names(&fd) else {
            self.changed();
            return;
        };
        for name in &current {
            if !before.children.contains_key(name) {
                self.child(name).changed();
            }
        }
        for name in before.children.keys() {
            self.child(name).compare_current(&fd, name);
        }
        if !stat_optional(parent, name)
            .is_ok_and(|current| current.is_some_and(|current| same_version(&stat, &current)))
        {
            self.changed();
        }
    }
}

fn copy_names(fd: &OwnedFd) -> Result<BTreeSet<CString>> {
    let dir = fs::openat(fd, c".", dir_flags(), Mode::empty())?;
    let mut names = BTreeSet::new();
    for item in Dir::new(dir)? {
        let item = item?;
        let name = item.file_name();
        if !is_dot(name) && !name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

impl Temp {
    pub(super) fn copy_from(
        source: TransferItem<'_>,
        target: &Destination,
        moving: Option<&MoveSource>,
    ) -> Result<Self> {
        let (pinned, stat) = pin_entry(source.parent, source.name)?;
        source.verify_stat(&stat)?;
        Self::copy_pinned(&pinned, &stat, target, moving, None, None)
    }

    fn copy_pinned(
        pinned: &OwnedFd,
        stat: &Stat,
        target: &Destination,
        moving: Option<&MoveSource>,
        mut watch: Option<CopyWatch<'_>>,
        progress: Option<Arc<CopyProgress>>,
    ) -> Result<Self> {
        let mut copy = TreeCopy {
            moving,
            links: BTreeMap::new(),
            progress: progress.clone(),
        };
        copy.check_mount(pinned)?;
        let kind = Kind::from(stat);
        let temp = Self::new(target, kind == Kind::Directory)?;
        match kind {
            Kind::File => {
                copy.file(pinned, stat, &mut temp.open_new()?)?;
                copy.copied();
            }
            Kind::Directory => {
                copy.directory(pinned, &temp.mkdir()?, 0, watch.as_mut())?;
                copy.copied();
            }
            Kind::Symlink | Kind::Other => {
                copy_node(pinned, stat, &temp.parent, &temp.name)?;
                temp.active.set(true);
                copy.copied();
            }
        }
        preserve_metadata(&temp.parent, &temp.name, stat)?;
        sync_entry(&temp.parent, &temp.name, stat)?;
        fs::fsync(&temp.parent)?;
        if let Some(watch) = &mut watch {
            watch.observe(&fs::fstat(pinned)?);
        }
        Ok(temp)
    }
}

struct TreeCopy<'a> {
    moving: Option<&'a MoveSource>,
    links: BTreeMap<(u64, u64), (OwnedFd, CString)>,
    progress: Option<Arc<CopyProgress>>,
}

impl TreeCopy<'_> {
    fn copied(&self) {
        if let Some(progress) = &self.progress {
            progress.increment();
        }
    }

    fn check_mount(&self, fd: &OwnedFd) -> Result<()> {
        if let Some(tree) = self.moving {
            tree.verify_mount(fd)?;
        }
        Ok(())
    }

    fn file(&self, pinned: &OwnedFd, stat: &Stat, dest: &mut File) -> Result<()> {
        let written = io::copy(&mut reopen_pinned(pinned, OFlags::RDONLY)?, dest)?;
        if self.moving.is_some() {
            if u64::try_from(stat.st_size) != Ok(written) {
                return Err(transfer_changed());
            }
            // Surface delayed write errors before authorizing removal of the source.
            dest.sync_data()?;
        }
        Ok(())
    }

    fn directory(
        &mut self,
        source: &OwnedFd,
        target: &OwnedFd,
        depth: usize,
        mut watch: Option<&mut CopyWatch<'_>>,
    ) -> Result<()> {
        if depth >= MAX_DEPTH {
            return Err(Error::bad_path());
        }
        let dir = fs::openat(source, c".", dir_flags(), Mode::empty())?;
        let mut seen = BTreeSet::new();
        for item in Dir::new(dir)? {
            let item = item?;
            let name = item.file_name();
            if is_dot(name) {
                continue;
            }
            if name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
                if self.moving.is_some() {
                    return Err(transfer_changed());
                }
                continue;
            }
            if watch.is_some() && !seen.insert(name.to_owned()) {
                continue;
            }
            let mut watch = watch.as_mut().map(|watch| watch.child(name));
            let (child, stat) = match pin_entry(source, name) {
                Ok(entry) => entry,
                Err(err) if err.0 == StatusCode::NOT_FOUND && watch.is_some() => {
                    watch.as_mut().unwrap().changed();
                    continue;
                }
                Err(err) => return Err(err),
            };
            if let Some(watch) = &mut watch {
                watch.observe(&stat);
            }
            self.check_mount(&child)?;
            let kind = Kind::from(&stat);
            let linked = self.moving.is_some() && kind != Kind::Directory && stat.st_nlink > 1;
            let key = (stat.st_dev, stat.st_ino);
            if linked && let Some((dir, first)) = self.links.get(&key) {
                fs::linkat(dir, first, target, name, AtFlags::empty())?;
                self.copied();
                continue;
            }
            match kind {
                Kind::Directory => {
                    fs::mkdirat(target, name, Mode::from_bits_truncate(0o755))?;
                    let dest = fs::openat(target, name, dir_flags(), Mode::empty())?;
                    self.directory(&child, &dest, depth + 1, watch.as_mut())?;
                    self.copied();
                }
                Kind::File => {
                    self.file(&child, &stat, &mut create_file(target, name, 0o644)?)?;
                    self.copied();
                }
                Kind::Symlink | Kind::Other => {
                    copy_node(&child, &stat, target, name)?;
                    self.copied();
                }
            }
            preserve_metadata(target, name, &stat)?;
            sync_entry(target, name, &stat)?;
            if let Some(watch) = &mut watch {
                watch.observe(&fs::fstat(&child)?);
            }
            if linked {
                self.links
                    .insert(key, (rustix::io::dup(target)?, name.to_owned()));
            }
        }
        if let Some(watch) = watch
            && let Some(before) = watch.before
        {
            for name in before.children.keys() {
                if !seen.contains(name) {
                    watch.child(name).changed();
                }
            }
        }
        fs::fsync(target)?;
        Ok(())
    }
}

fn copy_node(pinned: &OwnedFd, stat: &Stat, target: &OwnedFd, name: &CStr) -> Result<()> {
    let kind = FileType::from_raw_mode(stat.st_mode);
    let dev = match kind {
        FileType::Symlink => {
            // An empty pathname reads the pinned link itself, including a dangling link.
            let contents = fs::readlinkat(pinned, c"", Vec::new())?;
            return Ok(fs::symlinkat(&contents, target, name)?);
        }
        FileType::Fifo | FileType::Socket => 0,
        FileType::CharacterDevice | FileType::BlockDevice => stat.st_rdev,
        _ => return Err(unsupported_node()),
    };
    fs::mknodat(
        target,
        name,
        kind,
        Mode::from_bits_truncate(stat.st_mode & 0o777),
        dev,
    )
    .map_err(|err| match err {
        Errno::PERM | Errno::ACCESS => Error(
            StatusCode::FORBIDDEN,
            "服务权限或目标文件系统不允许创建此类节点",
        ),
        Errno::OPNOTSUPP | Errno::NOSYS => Error::unsupported("目标环境不支持创建此类节点"),
        _ => err.into(),
    })
}

fn preserve_metadata(parent: &OwnedFd, name: &CStr, stat: &Stat) -> Result<()> {
    if Kind::from(stat) != Kind::Symlink {
        let (fd, dest) = pin_entry(parent, name)?;
        if FileType::from_raw_mode(dest.st_mode) != FileType::from_raw_mode(stat.st_mode) {
            return Err(transfer_changed());
        }
        set_pinned_mode(&fd, Mode::from_bits_truncate(stat.st_mode & 0o777))?;
    }
    let times = fs::Timestamps {
        last_access: fs::Timespec {
            tv_sec: stat.st_atime,
            tv_nsec: stat.st_atime_nsec as _,
        },
        last_modification: fs::Timespec {
            tv_sec: stat.st_mtime,
            tv_nsec: stat.st_mtime_nsec as _,
        },
    };
    Ok(fs::utimensat(
        parent,
        name,
        &times,
        AtFlags::SYMLINK_NOFOLLOW,
    )?)
}

fn sync_entry(parent: &OwnedFd, name: &CStr, stat: &Stat) -> Result<()> {
    match FileType::from_raw_mode(stat.st_mode) {
        FileType::RegularFile => {
            let (pinned, _) = pin_entry(parent, name)?;
            reopen_pinned(&pinned, OFlags::RDONLY)?.sync_all()?;
        }
        FileType::Directory => {
            let (pinned, _) = pin_entry(parent, name)?;
            let directory = fs::openat(&pinned, c".", dir_flags(), Mode::empty())?;
            fs::fsync(&directory)?;
        }
        _ => fs::fsync(parent)?,
    }
    Ok(())
}
