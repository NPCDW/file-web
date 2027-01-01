use super::*;

const ACCESS_ACL: &CStr = c"system.posix_acl_access";

pub(super) fn preserve(original: &File, staged: &File, stat: &Stat) -> Result<()> {
    copy_metadata(original, staged, stat).map_err(|error| {
        Error::new(
            error.0,
            "无法保留原文件的属主、权限、访问 ACL 或用户扩展属性，原文件未替换",
        )
    })
}

fn copy_metadata(original: &File, staged: &File, stat: &Stat) -> Result<()> {
    let target = fs::fstat(staged)?;
    if target.st_uid != stat.st_uid || target.st_gid != stat.st_gid {
        fs::fchown(
            staged,
            (target.st_uid != stat.st_uid).then(|| fs::Uid::from_raw(stat.st_uid)),
            (target.st_gid != stat.st_gid).then(|| fs::Gid::from_raw(stat.st_gid)),
        )?;
    }
    let mode = stat.st_mode & 0o777;
    fs::fchmod(staged, Mode::from_bits_truncate(mode))?;

    // A file created in staging can already have an ACL inherited from that directory.
    let acl = xattr(original, ACCESS_ACL)?;
    if xattr(staged, ACCESS_ACL)? != acl {
        match &acl {
            Some(acl) => fs::fsetxattr(staged, ACCESS_ACL, acl, fs::XattrFlags::empty())?,
            None => fs::fremovexattr(staged, ACCESS_ACL)?,
        }
    }
    let bytes = match fs::flistxattr_query(original) {
        Ok(size) => size,
        Err(Errno::OPNOTSUPP) => 0,
        Err(error) => return Err(error.into()),
    };
    if bytes != 0 {
        let mut names = vec![0; bytes];
        let len = fs::flistxattr(original, &mut names[..])?;
        for name in names[..len].split_inclusive(|&byte| byte == 0) {
            if !name.starts_with(b"user.") {
                continue;
            }
            let name = CStr::from_bytes_with_nul(name).map_err(|_| Error::internal())?;
            let value = xattr(original, name)?.ok_or_else(Error::internal)?;
            fs::fsetxattr(staged, name, &value, fs::XattrFlags::empty())?;
            if xattr(staged, name)?.as_ref() != Some(&value) {
                return Err(Error::internal());
            }
        }
    }
    let target = fs::fstat(staged)?;
    if target.st_uid != stat.st_uid
        || target.st_gid != stat.st_gid
        || target.st_mode & 0o777 != mode
        || xattr(staged, ACCESS_ACL)? != acl
    {
        return Err(Error::internal());
    }
    Ok(())
}

fn xattr(file: &File, name: &CStr) -> Result<Option<Vec<u8>>> {
    let size = match fs::fgetxattr_query(file, name) {
        Ok(size) => size,
        Err(Errno::NODATA | Errno::OPNOTSUPP) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut value = vec![0; size];
    let len = fs::fgetxattr(file, name, &mut value[..])?;
    value.truncate(len);
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as disk;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn access_acl() -> Vec<u8> {
        let mut value = 2_u32.to_le_bytes().to_vec();
        for (tag, permissions, id) in [
            (1_u16, 6_u16, u32::MAX),
            (4, 4, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ] {
            value.extend_from_slice(&tag.to_le_bytes());
            value.extend_from_slice(&permissions.to_le_bytes());
            value.extend_from_slice(&id.to_le_bytes());
        }
        value
    }

    fn default_acl() -> Vec<u8> {
        access_acl()
    }

    fn read_xattr(file: &File, name: &CStr) -> Option<Vec<u8>> {
        let size = fs::fgetxattr_query(file, name).ok()?;
        let mut value = vec![0; size];
        let length = fs::fgetxattr(file, name, &mut value).ok()?;
        value.truncate(length);
        Some(value)
    }

    #[test]
    fn replacement_keeps_owner_group_mode_access_acl_and_user_attributes_with_default_acl_parent() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("folder");
        disk::create_dir(&directory).unwrap();
        let path = directory.join("note.txt");
        disk::write(&path, "before").unwrap();
        disk::set_permissions(&path, disk::Permissions::from_mode(0o640)).unwrap();
        let original = File::options().read(true).write(true).open(&path).unwrap();
        let acl = access_acl();
        fs::fsetxattr(&original, ACCESS_ACL, &acl, fs::XattrFlags::empty()).unwrap();
        fs::fsetxattr(&original, c"user.comment", b"memo", fs::XattrFlags::empty()).unwrap();
        let parent = File::open(&directory).unwrap();
        fs::fsetxattr(
            &parent,
            c"system.posix_acl_default",
            &default_acl(),
            fs::XattrFlags::empty(),
        )
        .unwrap();
        let before = original.metadata().unwrap();
        let files = Files::new(root.path()).unwrap();
        let opened = files.open_file("folder/note.txt").unwrap();

        let saved = files
            .save("folder/note.txt", "after", &opened.version, false)
            .unwrap();
        let replacement = File::open(&path).unwrap();
        let after = replacement.metadata().unwrap();
        assert_eq!(disk::read_to_string(&path).unwrap(), "after");
        assert_eq!(
            saved.version,
            files.open_file("folder/note.txt").unwrap().version
        );
        assert_eq!(after.uid(), before.uid());
        assert_eq!(after.gid(), before.gid());
        assert_eq!(after.mode() & 0o777, before.mode() & 0o777);
        assert_eq!(read_xattr(&replacement, ACCESS_ACL), Some(acl));
        assert_eq!(
            read_xattr(&replacement, c"user.comment"),
            Some(b"memo".to_vec())
        );

        let current = files.open_file("folder/note.txt").unwrap();
        let error = match files.save_with(
            "folder/note.txt",
            "broken",
            &current.version,
            false,
            |_original, _staged, _stat| Err(Error::internal()),
        ) {
            Ok(_) => panic!("metadata failure should stop before publishing"),
            Err(error) => error,
        };
        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(disk::read_to_string(&path).unwrap(), "after");
        let stage = root.path().join(format!("{TEMP_PREFIX}test"));
        assert!(disk::read_dir(stage).unwrap().next().is_none());

        assert!(
            files
                .save("folder/note.txt", "stale", &opened.version, false)
                .is_err()
        );
        assert_eq!(disk::read_to_string(&path).unwrap(), "after");
    }
}
