use std::collections::BTreeMap;

use super::*;

pub(super) struct MoveSource {
    mount: u64,
    root: Node,
}

impl MoveSource {
    pub(super) fn capture(source: TransferItem<'_>) -> Result<Self> {
        // Start at the parent mount, not the entry's mount: the source itself may be mounted.
        let mount = mount_id(source.parent)?;
        let (fd, stat) = pin_on_mount(source.parent, source.name, mount)?;
        require(same_version(source.stat, &stat))?;
        Ok(Self {
            mount,
            root: Node::capture(&fd, stat, mount, 0)?,
        })
    }

    pub(super) fn verify_mount(&self, fd: &OwnedFd) -> Result<()> {
        check_mount(fd, self.mount)
    }

    pub(super) fn verify(&self, source: TransferItem<'_>) -> Result<()> {
        self.root.verify(source.parent, source.name, self.mount)
    }

    pub(super) fn remove(&self, source: TransferItem<'_>) -> Result<()> {
        let mut removed = false;
        self.root
            .remove(
                source.parent,
                source.name,
                self.mount,
                &mut BTreeMap::new(),
                &mut removed,
            )
            .map_err(|error| {
                if removed {
                    error
                        .code("removeIncomplete")
                        .write(WriteOutcome::Partial, [])
                } else {
                    error
                }
            })
    }
}

struct Node {
    stat: Stat,
    children: BTreeMap<CString, Node>,
}

impl Node {
    fn capture(fd: &OwnedFd, stat: Stat, mount: u64, depth: usize) -> Result<Self> {
        let mut children = BTreeMap::new();
        if Kind::from(&stat) == Kind::Directory {
            if depth >= MAX_DEPTH {
                return Err(Error::bad_path());
            }
            for name in names(fd)? {
                let (child, stat) = pin_on_mount(fd, &name, mount)?;
                children.insert(name, Self::capture(&child, stat, mount, depth + 1)?);
            }
            require(same_version(&stat, &fs::fstat(fd)?))?;
        }
        Ok(Self { stat, children })
    }

    fn verify(&self, parent: &OwnedFd, name: &CStr, mount: u64) -> Result<()> {
        let (fd, stat) = pin_on_mount(parent, name, mount)?;
        require(same_version(&self.stat, &stat))?;
        if Kind::from(&stat) == Kind::Directory {
            require(names(&fd)?.iter().eq(self.children.keys()))?;
            for (child_name, child) in &self.children {
                child.verify(&fd, child_name, mount)?;
            }
            // The directory may have changed or been rebound while its children were checked.
            require(same_version(&stat, &pin_on_mount(parent, name, mount)?.1))?;
        }
        Ok(())
    }

    fn remove(
        &self,
        parent: &OwnedFd,
        name: &CStr,
        mount: u64,
        unlinked: &mut BTreeMap<(u64, u64), Stat>,
        removed: &mut bool,
    ) -> Result<()> {
        let (fd, stat) = pin_on_mount(parent, name, mount)?;
        if Kind::from(&self.stat) == Kind::Directory {
            require(same_node(&self.stat, &stat))?;
            // A copy can start outside the write lock after the last verification.
            let _guard = lock_directory(&fd)?;
            // Never enumerate for deletion. In a changed directory only individually verified
            // children are candidates; the directory itself is not ours to remove anymore.
            for (child_name, child) in &self.children {
                child.remove(&fd, child_name, mount, unlinked, removed)?;
            }
            require(same_version(&self.stat, &stat))?;
            let after = fs::fstat(&fd)?;
            require(same_node(&stat, &after))?;
            if self.children.is_empty() {
                require(same_version(&stat, &after))?;
            }
            unlink_checked(parent, name, &after, AtFlags::REMOVEDIR)?;
            *removed = true;
            return Ok(());
        }

        let key = (self.stat.st_dev, self.stat.st_ino);
        let expected = unlinked.get(&key).unwrap_or(&self.stat);
        require(same_data(&self.stat, &stat) && same_link_version(expected, &stat))?;
        unlink_checked(parent, name, &stat, AtFlags::empty())?;
        *removed = true;
        if stat.st_nlink > 1 {
            // Our unlink changes ctime on *all* aliases. Take its new value from the still
            // pinned inode, only after confirming the expected link loss and unchanged data.
            let after = fs::fstat(&fd)?;
            require(after.st_nlink == stat.st_nlink - 1 && same_data(&stat, &after))?;
            unlinked.insert(key, after);
        }
        Ok(())
    }
}

fn lock_directory(fd: &OwnedFd) -> Result<OwnedFd> {
    let dir = fs::openat(fd, c".", dir_flags(), Mode::empty())?;
    // Staged writes hold a shared lock on their final parent.
    fs::flock(&dir, fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| Error::conflict("目录正被使用或有未完成的临时写入"))?;
    Ok(dir)
}

fn names(fd: &OwnedFd) -> Result<BTreeSet<CString>> {
    let mut names = BTreeSet::new();
    let dir = lock_directory(fd)?;
    fs::flock(&dir, fs::FlockOperation::Unlock)?;
    for item in Dir::new(dir)? {
        let item = item?;
        let name = item.file_name();
        if !is_dot(name) {
            require(names.insert(name.to_owned()))?;
        }
    }
    Ok(names)
}

fn pin_on_mount(parent: &OwnedFd, name: &CStr, mount: u64) -> Result<(OwnedFd, Stat)> {
    if name.to_bytes().starts_with(TEMP_PREFIX.as_bytes()) {
        return Err(Error::conflict(
            "源含有未完成的上传或临时项目，不能跨文件系统移动",
        ));
    }
    let (fd, stat) = pin_entry(parent, name).map_err(|err| {
        if err.0 == StatusCode::NOT_FOUND {
            transfer_changed()
        } else {
            err
        }
    })?;
    check_mount(&fd, mount)?;
    Ok((fd, stat))
}

fn check_mount(fd: &OwnedFd, mount: u64) -> Result<()> {
    if mount_id(fd)? != mount {
        return Err(Error::conflict(
            "源是挂载点或包含嵌套挂载，不能跨文件系统移动",
        ));
    }
    Ok(())
}

pub(super) fn mount_id(fd: &OwnedFd) -> Result<u64> {
    let field = fs::StatxFlags::MNT_ID;
    if let Ok(stat) = fs::statx(
        fd,
        c"",
        AtFlags::EMPTY_PATH | AtFlags::SYMLINK_NOFOLLOW,
        field,
    ) && stat.stx_mask & field.bits() != 0
    {
        return Ok(stat.stx_mnt_id);
    }
    // Older kernels/containers may lack STATX_MNT_ID. Never substitute st_dev: bind
    // mounts share it. fdinfo uses only our live descriptor number, not a source pathname.
    std::fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()))
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
        })
        .ok_or_else(|| Error::conflict("无法确认文件系统的挂载边界"))
}

fn require(matches: bool) -> Result<()> {
    if matches {
        Ok(())
    } else {
        Err(transfer_changed())
    }
}

fn same_node(a: &Stat, b: &Stat) -> bool {
    same_inode(a, b)
        && a.st_mode == b.st_mode
        && a.st_rdev == b.st_rdev
        && a.st_uid == b.st_uid
        && a.st_gid == b.st_gid
}

fn same_data(a: &Stat, b: &Stat) -> bool {
    same_node(a, b)
        && a.st_size == b.st_size
        && a.st_mtime == b.st_mtime
        && a.st_mtime_nsec == b.st_mtime_nsec
}

fn same_link_version(a: &Stat, b: &Stat) -> bool {
    a.st_nlink == b.st_nlink && a.st_ctime == b.st_ctime && a.st_ctime_nsec == b.st_ctime_nsec
}

pub(super) fn same_version(a: &Stat, b: &Stat) -> bool {
    same_data(a, b) && same_link_version(a, b)
}

fn unlink_checked(parent: &OwnedFd, name: &CStr, expected: &Stat, flags: AtFlags) -> Result<()> {
    // Linux has no unlink-if-inode syscall. Keep the last no-follow name check adjacent
    // to unlinkat; REMOVEDIR additionally requires emptiness at the instant of removal.
    let current = stat_optional(parent, name)?.ok_or_else(transfer_changed)?;
    require(same_version(expected, &current))?;
    Ok(fs::unlinkat(parent, name, flags)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as disk;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    fn with_item<T>(parent: &OwnedFd, name: &CStr, test: impl FnOnce(TransferItem<'_>) -> T) -> T {
        let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        test(TransferItem {
            parent,
            name,
            stat: &stat,
        })
    }

    #[test]
    fn capture_refuses_an_active_nested_upload() {
        let tmp = tempdir().unwrap();
        disk::create_dir_all(tmp.path().join("src/sub")).unwrap();
        let files = Files::new(tmp.path()).unwrap();
        let path = "src/sub/incoming";
        let (temp, mut upload) = files.start_upload(path).unwrap();
        upload.write_all(b"upload").unwrap();
        let err = with_item(&files.root, c"src", MoveSource::capture)
            .err()
            .unwrap();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(err.1.contains("临时"));
        files.finish_upload(path, temp).unwrap();
        assert_eq!(disk::read(tmp.path().join(path)).unwrap(), b"upload");
    }

    #[test]
    fn cleanup_removes_only_manifest_entries_and_not_link_targets() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        disk::create_dir(&src).unwrap();
        let outside = tmp.path().join("outside");
        disk::write(&outside, b"outside").unwrap();
        symlink(&outside, src.join("link")).unwrap();
        disk::write(src.join("copied"), b"copied").unwrap();
        let files = Files::new(tmp.path()).unwrap();
        with_item(&files.root, c"src", |item| {
            let tree = MoveSource::capture(item).unwrap();
            tree.verify(item).unwrap();
            disk::write(src.join("later"), b"new").unwrap();
            let reserved = src.join(format!("{TEMP_PREFIX}later"));
            disk::write(&reserved, b"in progress").unwrap();
            assert!(tree.verify(item).is_err());
            assert!(tree.remove(item).is_err());
            assert_eq!(disk::read(reserved).unwrap(), b"in progress");
        });
        assert!(!src.join("copied").exists());
        assert!(!src.join("link").is_symlink());
        assert_eq!(disk::read(src.join("later")).unwrap(), b"new");
        assert_eq!(disk::read(outside).unwrap(), b"outside");
    }

    #[test]
    fn edited_files_and_replaced_subtrees_are_left_alone() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        let sub = src.join("sub");
        disk::create_dir_all(&sub).unwrap();
        let file = sub.join("data");
        disk::write(&file, b"old").unwrap();
        let files = Files::new(tmp.path()).unwrap();
        with_item(&files.root, c"src", |item| {
            let tree = MoveSource::capture(item).unwrap();
            disk::write(&file, b"edited in place").unwrap();
            assert!(tree.verify(item).is_err());
            assert!(tree.remove(item).is_err());
            assert_eq!(disk::read(&file).unwrap(), b"edited in place");

            let tree = MoveSource::capture(item).unwrap();
            disk::rename(&sub, tmp.path().join("original")).unwrap();
            disk::create_dir(&sub).unwrap();
            disk::write(&file, b"replacement").unwrap();
            assert!(tree.verify(item).is_err());
            assert!(tree.remove(item).is_err());
            assert_eq!(disk::read(&file).unwrap(), b"replacement");
            assert_eq!(
                disk::read(tmp.path().join("original/data")).unwrap(),
                b"edited in place"
            );
        });
    }

    #[test]
    fn planned_hard_link_unlinks_work_across_subdirectories() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        disk::create_dir_all(src.join("sub")).unwrap();
        let a = src.join("a");
        disk::write(&a, b"original").unwrap();
        disk::hard_link(&a, src.join("sub/b")).unwrap();
        let outside = tmp.path().join("outside");
        disk::hard_link(&a, &outside).unwrap();
        let files = Files::new(tmp.path()).unwrap();
        with_item(&files.root, c"src", |item| {
            let tree = MoveSource::capture(item).unwrap();
            assert_eq!(disk::read(&a).unwrap(), b"original");
            tree.verify(item).unwrap();
            tree.remove(item).unwrap();
        });
        assert!(!src.exists());
        assert_eq!(disk::read(outside).unwrap(), b"original");
    }

    #[test]
    fn an_edit_between_planned_unlinks_is_not_authorized_by_the_first_unlink() {
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        disk::write(&a, b"old").unwrap();
        disk::hard_link(&a, &b).unwrap();
        let files = Files::new(tmp.path()).unwrap();
        let first = with_item(&files.root, c"a", MoveSource::capture).unwrap();
        let second = with_item(&files.root, c"b", MoveSource::capture).unwrap();
        let mut unlinked = BTreeMap::new();
        first
            .root
            .remove(&files.root, c"a", first.mount, &mut unlinked, &mut false)
            .unwrap();
        let f = File::options().write(true).open(&b).unwrap();
        let mtime = f.metadata().unwrap().modified().unwrap();
        disk::write(&b, b"new").unwrap();
        // Restore size and mtime. Wait for an observable ctime tick on coarse clocks.
        let last = unlinked.values().next().unwrap();
        let start = std::time::Instant::now();
        loop {
            f.set_modified(mtime).unwrap();
            if !same_link_version(last, &fs::fstat(&f).unwrap()) {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            second
                .root
                .remove(&files.root, c"b", second.mount, &mut unlinked, &mut false)
                .is_err()
        );
        assert_eq!(disk::read(b).unwrap(), b"new");
    }

    #[test]
    fn mount_check_rejects_a_different_mount_even_on_the_same_device() {
        let tmp = tempdir().unwrap();
        disk::write(tmp.path().join("file"), b"file").unwrap();
        let files = Files::new(tmp.path()).unwrap();
        let mut tree = with_item(&files.root, c"file", MoveSource::capture).unwrap();
        let (fd, _) = pin_entry(&files.root, c"file").unwrap();
        tree.verify_mount(&fd).unwrap();
        tree.mount ^= 1;
        assert!(tree.verify_mount(&fd).unwrap_err().1.contains("挂载"));

        // Many container runtimes bind-mount /proc/sys read-only. When available, also
        // exercise capture at a real same-device mount boundary without mount privileges.
        let Ok(proc) = fs::open("/proc", dir_flags(), Mode::empty()) else {
            return;
        };
        let Ok((sys, stat)) = pin_entry(&proc, c"sys") else {
            return;
        };
        if stat.st_dev == fs::fstat(&proc).unwrap().st_dev
            && mount_id(&sys).unwrap() != mount_id(&proc).unwrap()
        {
            let err = with_item(&proc, c"sys", MoveSource::capture).err().unwrap();
            assert!(err.1.contains("挂载"));
        }
    }
}
