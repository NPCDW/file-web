use std::collections::BTreeMap;

use super::*;

impl Temp {
    pub(super) fn copy_from(
        source: TransferItem<'_>,
        parent: OwnedFd,
        moving: Option<&MoveSource>,
    ) -> Result<Self> {
        let (pinned, stat) = pin_entry(source.parent, source.name)?;
        source.verify_stat(&stat)?;
        let mut copy = TreeCopy {
            moving,
            links: BTreeMap::new(),
        };
        copy.check_mount(&pinned)?;
        let kind = Kind::from(&stat);
        let temp = Self::new(parent, kind == Kind::Directory)?;
        match kind {
            Kind::File => copy.file(&pinned, &stat, &mut temp.open_new()?)?,
            Kind::Directory => copy.directory(&pinned, &temp.mkdir()?, 0)?,
            Kind::Symlink | Kind::Other => {
                copy_node(&pinned, &stat, &temp.parent, &temp.name)?;
                temp.active.set(true);
            }
        }
        if moving.is_some() {
            preserve_metadata(&temp.parent, &temp.name, &stat)?;
        }
        Ok(temp)
    }
}

struct TreeCopy<'a> {
    moving: Option<&'a MoveSource>,
    links: BTreeMap<(u64, u64), (OwnedFd, CString)>,
}

impl TreeCopy<'_> {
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

    fn directory(&mut self, source: &OwnedFd, target: &OwnedFd, depth: usize) -> Result<()> {
        if depth >= MAX_DEPTH {
            return Err(Error::bad_path());
        }
        let dir = fs::openat(source, c".", dir_flags(), Mode::empty())?;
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
            let (child, stat) = pin_entry(source, name)?;
            self.check_mount(&child)?;
            let kind = Kind::from(&stat);
            let linked = self.moving.is_some() && kind != Kind::Directory && stat.st_nlink > 1;
            let key = (stat.st_dev, stat.st_ino);
            if linked && let Some((dir, first)) = self.links.get(&key) {
                fs::linkat(dir, first, target, name, AtFlags::empty())?;
                continue;
            }
            match kind {
                Kind::Directory => {
                    fs::mkdirat(target, name, Mode::from_bits_truncate(0o755))?;
                    let dest = fs::openat(target, name, dir_flags(), Mode::empty())?;
                    self.directory(&child, &dest, depth + 1)?;
                }
                Kind::File => self.file(&child, &stat, &mut create_file(target, name, 0o644)?)?,
                Kind::Symlink | Kind::Other => copy_node(&child, &stat, target, name)?,
            }
            if self.moving.is_some() {
                preserve_metadata(target, name, &stat)?;
                if linked {
                    self.links
                        .insert(key, (rustix::io::dup(target)?, name.to_owned()));
                }
            }
        }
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
