use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::AsRawFd;
use std::path::Path;

use rustix::fs;
use serde::Serialize;

use super::{Files, validate_path};
use crate::error::Result;

#[derive(Clone, Copy, Serialize)]
struct StorageCapacity {
    total: u64,
    used: u64,
    available: u64,
}

#[derive(Serialize)]
struct StorageVolume {
    path: String,
    #[serde(flatten)]
    capacity: StorageCapacity,
}

#[derive(Serialize)]
pub(crate) struct Storage {
    #[serde(flatten)]
    capacity: StorageCapacity,
    volumes: Vec<StorageVolume>,
}

impl Files {
    pub fn storage(&self) -> Result<Storage> {
        // Resolve the pinned root's current location, including after a rename.
        let root_path = self.root_path().unwrap_or_default();
        let mountinfo = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        self.storage_for_mounts(&root_path, &mountinfo)
    }

    fn root_path(&self) -> std::io::Result<std::path::PathBuf> {
        std::fs::read_link(format!("/proc/self/fd/{}", self.root.as_raw_fd()))
    }

    pub(super) fn visit_mounts(&self, mut visit: impl FnMut(&rustix::fd::OwnedFd)) {
        visit(&self.root);
        let (Ok(root), Ok(info)) = (self.root_path(), std::fs::read("/proc/self/mountinfo")) else {
            return;
        };
        // Bind mounts may have the same device number. Check the visible mount ID
        // after reopening the path, including when mounts are stacked or detached.
        for mount in mounts(&root, &info) {
            if let Ok((dir, _)) = self.resolve_directory(&mount.path, false, |_| Ok(()))
                && super::move_source::mount_id(&dir).is_ok_and(|id| id == mount.id)
            {
                visit(&dir);
            }
        }
    }

    fn storage_for_mounts(&self, root_path: &Path, mountinfo: impl AsRef<[u8]>) -> Result<Storage> {
        let capacity = storage_from_statvfs(&fs::fstatvfs(&self.root)?);
        let mut volumes = vec![StorageVolume {
            path: String::new(),
            capacity,
        }];
        let mut devices = BTreeSet::from([fs::fstat(&self.root)?.st_dev]);
        for (path, device) in mount_paths(root_path, mountinfo) {
            // Mount metadata is only a hint. Reopen every component through the root fd.
            let Ok((dir, _)) = self.resolve_directory(&path, false, |_| Ok(())) else {
                continue;
            };
            let Ok(stat) = fs::fstat(&dir) else {
                continue;
            };
            if stat.st_dev != device || devices.contains(&device) {
                continue;
            }
            let Ok(statvfs) = fs::fstatvfs(&dir) else {
                continue;
            };
            let capacity = storage_from_statvfs(&statvfs);
            if capacity.total == 0 {
                continue;
            }
            devices.insert(device);
            volumes.push(StorageVolume { path, capacity });
        }
        Ok(Storage { capacity, volumes })
    }
}

fn mount_paths(root: &Path, mountinfo: impl AsRef<[u8]>) -> BTreeMap<String, fs::Dev> {
    mounts(root, mountinfo.as_ref())
        .filter(|mount| mount.physical)
        .map(|mount| (mount.path, mount.device))
        .collect()
}

struct Mount {
    id: u64,
    path: String,
    device: fs::Dev,
    physical: bool,
}

fn mounts<'a>(root: &'a Path, mountinfo: &'a [u8]) -> impl Iterator<Item = Mount> + 'a {
    mountinfo
        .split(|byte| *byte == b'\n')
        .filter_map(move |line| {
            if !root.is_absolute() {
                return None;
            }
            let separator = line.windows(3).position(|window| window == b" - ")?;
            let (mount_fields, filesystem_fields) = line.split_at(separator);
            let filesystem_fields = &filesystem_fields[3..];
            let fields: Vec<_> = mount_fields
                .split(|byte| byte.is_ascii_whitespace())
                .filter(|field| !field.is_empty())
                .collect();
            let id = std::str::from_utf8(fields.first()?).ok()?.parse().ok()?;
            let device = *fields.get(2)?;
            let colon = device.iter().position(|byte| *byte == b':')?;
            let (major, minor) = device.split_at(colon);
            let minor = &minor[1..];
            let major = std::str::from_utf8(major).ok()?.parse().ok()?;
            let minor = std::str::from_utf8(minor).ok()?.parse().ok()?;
            let mount = std::str::from_utf8(fields.get(4)?)
                .ok()?
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\");
            let filesystem_fields: Vec<_> = filesystem_fields
                .split(|byte| byte.is_ascii_whitespace())
                .filter(|field| !field.is_empty())
                .collect();
            let physical =
                std::str::from_utf8(filesystem_fields.get(1)?).is_ok_and(is_physical_block_device);
            let path = Path::new(&mount).strip_prefix(root).ok()?.to_str()?;
            validate_path(path, false).ok()?;
            Some(Mount {
                id,
                path: path.to_owned(),
                device: fs::makedev(major, minor),
                physical,
            })
        })
}

fn is_physical_block_device(source: &str) -> bool {
    let Some(device) = source.strip_prefix("/dev/") else {
        return false;
    };
    let device_name = device.split('/').next().unwrap_or_default();
    !(device_name == "fuse"
        || device_name.starts_with("loop")
        || device_name.starts_with("ram")
        || device_name.starts_with("zram"))
}

fn storage_from_statvfs(stat: &fs::StatVfs) -> StorageCapacity {
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize
    } else {
        stat.f_bsize
    };
    let bytes = |blocks: u64| {
        u128::from(blocks)
            .saturating_mul(u128::from(unit))
            .min(u128::from(u64::MAX)) as u64
    };
    let total = bytes(stat.f_blocks);
    let free = bytes(stat.f_bfree);
    let available = bytes(stat.f_bavail).min(total);
    let used = total.saturating_sub(free);
    StorageCapacity {
        total,
        used,
        available,
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    fn mount_line(path: &Path, device: fs::Dev) -> String {
        mount_line_with(path, device, "ext4", "/dev/test")
    }

    fn mount_line_with(path: &Path, device: fs::Dev, filesystem: &str, source: &str) -> String {
        let path = path
            .to_str()
            .unwrap()
            .replace('\\', "\\134")
            .replace(' ', "\\040")
            .replace('\t', "\\011")
            .replace('\n', "\\012");
        format!(
            "1 0 {}:{} / {path} rw - {filesystem} {source} rw\n",
            fs::major(device),
            fs::minor(device)
        )
    }

    #[test]
    fn mount_paths_are_relative_scoped_sorted_and_unescaped() {
        let mountinfo = r"1 0 8:1 / /data rw - ext4 /dev/a rw
2 1 8:2 / /data/磁盘\040B rw - ext4 /dev/b rw
3 1 8:3 / /data/磁盘A/nested rw - ext4 /dev/c rw
4 1 8:4 / /database/outside rw - ext4 /dev/d rw
5 1 8:5 / /data/../outside rw - ext4 /dev/e rw
6 1 8:6 / /data/back\134040slash rw - ext4 /dev/f rw
7 1 invalid / /data/invalid rw - ext4 /dev/g rw
8 1 8:8 / /data/line\012break rw - ext4 /dev/h rw
malformed";
        let paths = mount_paths(Path::new("/data"), mountinfo);
        assert_eq!(
            paths,
            BTreeMap::from([
                ("磁盘 B".into(), fs::makedev(8, 2)),
                ("磁盘A/nested".into(), fs::makedev(8, 3)),
                ("line\nbreak".into(), fs::makedev(8, 8)),
            ])
        );
        assert!(mount_paths(Path::new(""), mountinfo).is_empty());
    }

    #[test]
    fn mount_paths_only_include_physical_block_device_mounts() {
        let root = Path::new("/data");
        let mountinfo = [
            mount_line_with(&root.join("disk"), fs::makedev(8, 1), "ext4", "/dev/sda1"),
            mount_line_with(
                &root.join("docker"),
                fs::makedev(0, 40),
                "overlay",
                "overlay",
            ),
            mount_line_with(
                &root.join("temporary"),
                fs::makedev(0, 41),
                "tmpfs",
                "tmpfs",
            ),
            mount_line_with(&root.join("loop"), fs::makedev(7, 0), "ext4", "/dev/loop0"),
            mount_line_with(
                &root.join("network"),
                fs::makedev(0, 42),
                "nfs4",
                "server:/exports/data",
            ),
            mount_line_with(&root.join("raid"), fs::makedev(9, 0), "xfs", "/dev/md0"),
            mount_line_with(
                &root.join("fuseblk"),
                fs::makedev(8, 17),
                "fuseblk",
                "/dev/sdb1",
            ),
        ]
        .concat();

        assert_eq!(
            mount_paths(root, &mountinfo),
            BTreeMap::from([
                ("disk".into(), fs::makedev(8, 1)),
                ("fuseblk".into(), fs::makedev(8, 17)),
                ("raid".into(), fs::makedev(9, 0)),
            ])
        );
    }

    #[test]
    fn mount_paths_keep_valid_records_when_other_lines_are_non_utf8() {
        let root = Path::new("/data");
        let unicode_space = root.join("disk\u{2003}archive");
        let valid = mount_line(&unicode_space, fs::makedev(8, 1));
        let mut bytes = valid.into_bytes();
        bytes.extend_from_slice(b"bad \xff mount line\n");
        assert_eq!(
            mount_paths(root, bytes),
            BTreeMap::from([("disk\u{2003}archive".into(), fs::makedev(8, 1))])
        );
    }

    #[test]
    fn storage_rechecks_devices_and_skips_links_files_and_missing_mounts() {
        let root = tempfile::tempdir().unwrap();
        let device = root.path().metadata().unwrap().dev();
        let different_device = fs::makedev(fs::major(device) + 1, fs::minor(device));
        std::fs::create_dir(root.path().join("same-device")).unwrap();
        std::fs::create_dir(root.path().join("changed-device")).unwrap();
        std::fs::write(root.path().join("file"), b"").unwrap();
        symlink("/dev", root.path().join("link")).unwrap();
        let dev_device = Path::new("/dev").metadata().unwrap().dev();
        let mountinfo = [
            mount_line(&root.path().join("same-device"), device),
            mount_line(&root.path().join("changed-device"), different_device),
            mount_line(&root.path().join("file"), device),
            mount_line(&root.path().join("link"), dev_device),
            mount_line(&root.path().join("link/shm"), dev_device),
            mount_line(&root.path().join("missing"), different_device),
        ]
        .concat();
        let files = Files::new(root.path()).unwrap();
        let storage = files.storage_for_mounts(root.path(), &mountinfo).unwrap();
        assert_eq!(storage.volumes.len(), 1);
        assert_eq!(storage.volumes[0].path, "");
        assert_eq!(storage.capacity.total, storage.volumes[0].capacity.total);
        assert_eq!(
            files
                .storage_for_mounts(Path::new(""), &mountinfo)
                .unwrap()
                .volumes
                .len(),
            1
        );
    }

    #[test]
    fn storage_lists_each_filesystem_once_and_preserves_root_capacity() {
        let Ok(disk) = tempfile::tempdir_in("/dev/shm") else {
            eprintln!("skipping multi-filesystem storage test: no writable /dev/shm");
            return;
        };
        std::fs::create_dir(disk.path().join("alias")).unwrap();
        let device = disk.path().metadata().unwrap().dev();
        let root_device = Path::new("/").metadata().unwrap().dev();
        if device == root_device {
            eprintln!("skipping multi-filesystem storage test: / and /dev/shm share a filesystem");
            return;
        }
        let mountinfo =
            mount_line(disk.path(), device) + &mount_line(&disk.path().join("alias"), device);
        let files = Files::new(Path::new("/")).unwrap();
        let storage = files
            .storage_for_mounts(Path::new("/"), &mountinfo)
            .unwrap();
        assert_eq!(storage.volumes.len(), 2);
        assert_eq!(storage.volumes[0].path, "");
        assert_eq!(
            storage.volumes[1].path,
            disk.path().strip_prefix("/").unwrap().to_str().unwrap()
        );
        let expected = storage_from_statvfs(&fs::fstatvfs(&files.root).unwrap());
        assert_eq!(storage.capacity.total, expected.total);
        assert_eq!(storage.volumes[0].capacity.total, expected.total);
        assert!(storage.volumes[1].capacity.total > 0);
        assert!(storage.volumes[1].capacity.used <= storage.volumes[1].capacity.total);
        assert!(storage.volumes[1].capacity.available <= storage.volumes[1].capacity.total);
    }

    fn statvfs(bsize: u64, frsize: u64, blocks: u64, bfree: u64, bavail: u64) -> fs::StatVfs {
        fs::StatVfs {
            f_bsize: bsize,
            f_frsize: frsize,
            f_blocks: blocks,
            f_bfree: bfree,
            f_bavail: bavail,
            f_files: 0,
            f_ffree: 0,
            f_favail: 0,
            f_fsid: 0,
            f_flag: fs::StatVfsMountFlags::empty(),
            f_namemax: 255,
        }
    }

    #[test]
    fn storage_uses_frsize_and_separates_reserved_blocks_from_used() {
        let storage = storage_from_statvfs(&statvfs(8192, 4096, 1000, 300, 250));
        assert_eq!(storage.total, 4_096_000);
        assert_eq!(storage.used, 2_867_200);
        assert_eq!(storage.available, 1_024_000);
    }

    #[test]
    fn storage_falls_back_to_bsize_and_clamps_overflow() {
        let fallback = storage_from_statvfs(&statvfs(4096, 0, 100, 120, 150));
        assert_eq!(fallback.total, 409_600);
        assert_eq!(fallback.used, 0);
        assert_eq!(fallback.available, 409_600);

        let clamped = storage_from_statvfs(&statvfs(4096, 4096, u64::MAX, 0, 0));
        assert_eq!(clamped.total, u64::MAX);
        assert_eq!(clamped.used, u64::MAX);
        assert_eq!(clamped.available, 0);
    }
}
