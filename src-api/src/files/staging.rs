use super::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use move_source::mount_id;
use rustix::fs::FlockOperation;

pub(super) struct Destination {
    pub(super) parent: OwnedFd,
    mount_root: OwnedFd,
    pub(super) temp_dir: String,
}

impl Files {
    pub(super) fn destination(
        &self,
        path: &str,
        source: Option<&Stat>,
    ) -> Result<(Destination, CString)> {
        // The managed root is the first usable boundary, even when it is a subdirectory.
        let mut boundary = None;
        let (parent, name) = self.parent_with(path, |dir| {
            if let Some(source) = source
                && Kind::from(source) == Kind::Directory
                && same_inode(source, &fs::fstat(dir)?)
            {
                return Err(into_descendant());
            }
            let id = mount_id(dir)?;
            if boundary
                .as_ref()
                .is_none_or(|(previous, _)| *previous != id)
            {
                boundary = Some((id, rustix::io::dup(dir)?));
            }
            Ok(())
        })?;
        let (_, mount_root) = boundary.ok_or_else(Error::internal)?;
        Ok((
            Destination {
                parent,
                mount_root,
                temp_dir: self.temp_dir.clone(),
            },
            name,
        ))
    }

    pub(crate) fn cleanup_temps(&self) {
        self.visit_mounts(|root| {
            let Ok(dir) = open_staging(root, &self.temp_dir) else {
                return;
            };
            // Each operation holds a shared lock on this directory until publication
            // or rollback. A second process must skip it while any work is live.
            if fs::flock(&dir, FlockOperation::NonBlockingLockExclusive).is_err() {
                return;
            }
            let Ok(mount) = mount_id(&dir) else { return };
            let Ok(items) = Dir::read_from(&dir) else {
                return;
            };
            for item in items.flatten() {
                let name = item.file_name();
                let id = name.to_bytes();
                if id.len() == 43 && URL_SAFE_NO_PAD.decode(id).is_ok() {
                    let _ = remove_staged(&dir, name, MAX_DEPTH + 2, mount);
                }
            }
        });
    }
}

pub(super) fn same_directory(a: &OwnedFd, b: &OwnedFd) -> Result<bool> {
    Ok(same_inode(&fs::fstat(a)?, &fs::fstat(b)?) && mount_id(a)? == mount_id(b)?)
}

fn staging_error(err: Errno) -> Error {
    match err {
        Errno::ACCESS | Errno::PERM | Errno::ROFS | Errno::NOTDIR | Errno::LOOP => Error::new(
            StatusCode::FORBIDDEN,
            "无法使用挂载根下的暂存目录，请检查目录类型、服务用户和 0700 权限",
        ),
        _ => err.into(),
    }
}

fn open_staging(root: &OwnedFd, name: &str) -> Result<OwnedFd> {
    let dir = fs::openat(root, name, dir_flags(), Mode::empty()).map_err(staging_error)?;
    let stat = fs::fstat(&dir)?;
    if stat.st_uid != rustix::process::geteuid().as_raw()
        || stat.st_mode & 0o777 != 0o700
        || mount_id(&dir)? != mount_id(root)?
    {
        return Err(staging_error(Errno::ACCESS));
    }
    Ok(dir)
}

pub(crate) struct Temp {
    pub(super) target: OwnedFd,
    pub(super) parent: OwnedFd,
    pub(super) name: CString,
    directory: bool,
    pub(super) active: std::cell::Cell<bool>,
    _workspace: Option<PrivateWorkspace>,
}

impl Temp {
    pub(super) fn new(to: &Destination, directory: bool) -> Result<Self> {
        Self::create(to, directory, true)
    }

    pub(super) fn for_text_replacement(to: &Destination) -> Result<Self> {
        Self::create(to, false, false)
    }

    fn create(to: &Destination, directory: bool, inherit: bool) -> Result<Self> {
        // Open a distinct file description: dup of the managed root would keep its
        // flock alive for the whole process. MoveSource probes this lock before removal.
        let target = fs::openat(&to.parent, c".", dir_flags(), Mode::empty())?;
        fs::accessat(
            &target,
            c".",
            fs::Access::WRITE_OK | fs::Access::EXEC_OK,
            AtFlags::EACCESS,
        )?;
        fs::flock(&target, FlockOperation::NonBlockingLockShared)
            .map_err(|_| Error::conflict("无法锁定目标目录，请稍后重试"))?;
        let parent = match open_staging(&to.mount_root, &to.temp_dir) {
            Err(error) if error.0 == StatusCode::NOT_FOUND => {
                match fs::mkdirat(&to.mount_root, &to.temp_dir, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(err) => return Err(staging_error(err)),
                }
                open_staging(&to.mount_root, &to.temp_dir)?
            }
            result => result?,
        };
        fs::flock(&parent, FlockOperation::NonBlockingLockShared)
            .map_err(|_| Error::conflict("无法锁定挂载根下的暂存目录，请稍后重试"))?;
        let name = CString::new(random_id()?).map_err(|_| Error::internal())?;
        let (parent, workspace) = if inherit {
            staging_parent(parent, &target, &name)?
        } else {
            (parent, None)
        };
        Ok(Self {
            target,
            parent,
            name,
            _workspace: workspace,
            directory,
            active: false.into(),
        })
    }

    pub(super) fn open_new(&self) -> Result<File> {
        let file = create_file(&self.parent, &self.name, 0o600)?;
        self.active.set(true);
        Ok(file)
    }

    pub(super) fn mkdir(&self) -> Result<OwnedFd> {
        fs::mkdirat(&self.parent, &self.name, Mode::from_bits_truncate(0o700))?;
        self.active.set(true);
        Ok(fs::openat(
            &self.parent,
            &self.name,
            dir_flags(),
            Mode::empty(),
        )?)
    }

    pub(super) fn commit(self, dest: &CStr, path: &str) -> Result<Entry> {
        self.rename(dest, RenameFlags::NOREPLACE)?;
        self.sync(path)?;
        entry_at(&self.target, dest, path).map_err(|error| error.published(path))
    }

    pub(super) fn rename(&self, dest: &CStr, flags: RenameFlags) -> rustix::io::Result<()> {
        fs::renameat_with(&self.parent, &self.name, &self.target, dest, flags)?;
        self.active.set(false);
        Ok(())
    }

    pub(super) fn sync(&self, path: &str) -> Result<()> {
        sync_published(path, || {
            let target = fs::fsync(&self.target);
            let stage = fs::fsync(&self.parent);
            target.and(stage)
        })
    }
}

pub(super) fn sync_published(
    path: &str,
    sync: impl FnOnce() -> rustix::io::Result<()>,
) -> Result<()> {
    sync().map_err(|error| Error::from(error).published(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::WriteOutcome;

    #[test]
    fn a_post_publication_sync_failure_identifies_the_installed_path() {
        let error = sync_published("folder/file.txt", || Err(Errno::IO)).unwrap_err();
        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(error.outcome(), Some(WriteOutcome::Published));
        assert_eq!(
            error.detail(),
            ("postCommitCheckFailed", &["folder/file.txt".to_owned()][..])
        );
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.active.get() {
            if self.directory {
                // Copy may create a child at MAX_DEPTH before a failed traversal.
                if let Ok(mount) = move_source::mount_id(&self.parent) {
                    let _ = remove_staged(&self.parent, &self.name, MAX_DEPTH + 1, mount);
                }
            } else {
                let _ = fs::unlinkat(&self.parent, &self.name, AtFlags::empty());
            }
        }
    }
}

fn remove_staged(parent: &OwnedFd, name: &CStr, remaining: usize, mount: u64) -> Result<()> {
    if remaining == 0 {
        return Err(Error::bad_path());
    }
    let (pinned, stat) = pin_entry(parent, name)?;
    if mount_id(&pinned)? != mount {
        return Err(Error::conflict("不能删除挂载点或挂载点中的内容"));
    }
    if Kind::from(&stat) == Kind::Directory {
        if stat.st_mode & 0o700 != 0o700 {
            // A staged move may already have restored a read-only directory's permissions.
            set_pinned_mode(&pinned, Mode::RWXU)?;
        }
        let dir = fs::openat(&pinned, c".", dir_flags(), Mode::empty())?;
        for item in Dir::read_from(&dir)? {
            let item = item?;
            if !is_dot(item.file_name()) {
                remove_staged(&dir, item.file_name(), remaining - 1, mount)?;
            }
        }
        fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    } else {
        fs::unlinkat(parent, name, AtFlags::empty())?;
    }
    Ok(())
}

// POSIX default ACLs and setgid groups are inherited at creation, not at rename.
// When the defaults differ, isolate this operation's settings from other writers.
struct PrivateWorkspace {
    stage: OwnedFd,
    name: CString,
}

impl Drop for PrivateWorkspace {
    fn drop(&mut self) {
        let _ = fs::unlinkat(&self.stage, &self.name, AtFlags::REMOVEDIR);
    }
}

const DEFAULT_ACL: &CStr = c"system.posix_acl_default";

fn default_acl(dir: &OwnedFd) -> Result<Vec<u8>> {
    let size = match fs::fgetxattr_query(dir, DEFAULT_ACL) {
        Ok(size) => size,
        Err(Errno::NODATA | Errno::OPNOTSUPP) => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut acl = vec![0; size];
    let len = fs::fgetxattr(dir, DEFAULT_ACL, &mut acl[..])?;
    acl.truncate(len);
    Ok(acl)
}

fn inherited_group(dir: &OwnedFd) -> Result<Option<u32>> {
    let stat = fs::fstat(dir)?;
    Ok((stat.st_mode & Mode::SGID.bits() != 0).then_some(stat.st_gid))
}

fn staging_parent(
    stage: OwnedFd,
    target: &OwnedFd,
    name: &CStr,
) -> Result<(OwnedFd, Option<PrivateWorkspace>)> {
    let group = inherited_group(target)?;
    let acl = default_acl(target)?;
    if inherited_group(&stage)? == group && default_acl(&stage)? == acl {
        return Ok((stage, None));
    }
    fs::mkdirat(&stage, name, Mode::RWXU)?;
    let workspace = PrivateWorkspace {
        stage,
        name: name.to_owned(),
    };
    let dir = fs::openat(&workspace.stage, name, dir_flags(), Mode::empty())?;
    if let Some(gid) = group {
        if fs::fstat(&dir)?.st_gid != gid {
            fs::fchown(&dir, None, Some(fs::Gid::from_raw(gid)))?;
        }
        fs::fchmod(&dir, Mode::RWXU | Mode::SGID)?;
    } else {
        fs::fchmod(&dir, Mode::RWXU)?;
    }
    if inherited_group(&dir)? != group {
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "暂存项目无法继承目标目录的用户组",
        ));
    }
    if !acl.is_empty() {
        fs::fsetxattr(&dir, DEFAULT_ACL, &acl, fs::XattrFlags::empty())?;
    } else if !default_acl(&dir)?.is_empty() {
        fs::fremovexattr(&dir, DEFAULT_ACL)?;
    }
    Ok((dir, Some(workspace)))
}
