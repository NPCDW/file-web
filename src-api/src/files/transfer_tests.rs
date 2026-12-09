use super::*;
use std::fs as disk;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use tempfile::TempDir;

fn dir(path: &Path) -> OwnedFd {
    fs::open(path, dir_flags(), Mode::empty()).unwrap()
}

fn volumes() -> Option<(TempDir, TempDir)> {
    let from = tempfile::tempdir_in("/tmp").unwrap();
    let Ok(to) = tempfile::tempdir_in("/dev/shm") else {
        eprintln!("skipping EXDEV test: no writable /dev/shm");
        return None;
    };
    if from.path().metadata().unwrap().dev() == to.path().metadata().unwrap().dev() {
        eprintln!("skipping EXDEV test: temporary directories share a filesystem");
        return None;
    }
    disk::write(from.path().join("probe"), b"").unwrap();
    assert_eq!(
        fs::renameat_with(
            dir(from.path()),
            c"probe",
            dir(to.path()),
            c"probe",
            RenameFlags::NOREPLACE
        ),
        Err(Errno::XDEV)
    );
    Some((from, to))
}

fn with_source<T>(parent: &OwnedFd, name: &CStr, f: impl FnOnce(TransferItem<'_>) -> T) -> T {
    let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    f(TransferItem {
        parent,
        name,
        stat: &stat,
    })
}

#[test]
fn exdev_moves_a_tree_to_a_vacant_name_without_following_or_reading_nodes() {
    let Some((from, to)) = volumes() else { return };
    let source = from.path().join("tree");
    disk::create_dir(&source).unwrap();
    disk::write(source.join("program"), b"program").unwrap();
    disk::set_permissions(source.join("program"), disk::Permissions::from_mode(0o751)).unwrap();
    disk::hard_link(source.join("program"), source.join("alias")).unwrap();
    symlink("missing", source.join("link")).unwrap();
    fs::mkfifoat(dir(&source), c"pipe", Mode::RUSR | Mode::WUSR).unwrap();
    let _listener = UnixListener::bind(source.join("socket")).unwrap();
    disk::write(to.path().join("occupied"), b"keep").unwrap();

    let name = with_source(&dir(from.path()), c"tree", |item| {
        let target = dir(to.path());
        let mut publication = Publication::new(TransferMode::Move, item, &target).unwrap();
        assert!(!publication.publish(c"occupied", None).unwrap());
        assert!(source.exists());
        publication.publish_renamed(c"occupied", MAX_NAME).unwrap()
    });
    let copy = to.path().join(name.to_str().unwrap());
    assert!(!source.exists());
    assert_eq!(disk::read(to.path().join("occupied")).unwrap(), b"keep");
    assert_eq!(disk::read(copy.join("program")).unwrap(), b"program");
    let program = copy.join("program").metadata().unwrap();
    assert_eq!(program.mode() & 0o777, 0o751);
    assert_eq!(program.ino(), copy.join("alias").metadata().unwrap().ino());
    assert_eq!(
        disk::read_link(copy.join("link")).unwrap(),
        Path::new("missing")
    );
    assert!(
        copy.join("pipe")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_fifo()
    );
    assert!(
        copy.join("socket")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_socket()
    );
    assert_eq!(
        UnixStream::connect(copy.join("socket")).unwrap_err().kind(),
        io::ErrorKind::ConnectionRefused
    );
}

#[test]
fn exdev_publishes_confirmed_overwrite_but_keeps_source_on_staging_failure() {
    let Some((from, to)) = volumes() else { return };
    let target = dir(to.path());
    disk::write(from.path().join("input"), b"new").unwrap();
    disk::write(to.path().join("output"), b"old").unwrap();
    disk::hard_link(to.path().join("output"), to.path().join("old-alias")).unwrap();
    with_source(&dir(from.path()), c"input", |item| {
        let previous = stat_optional(&target, c"output").unwrap().unwrap();
        let mut publication = Publication::new(TransferMode::Move, item, &target).unwrap();
        assert!(publication.publish(c"output", Some(&previous)).unwrap());
    });
    assert!(!from.path().join("input").exists());
    assert_eq!(disk::read(to.path().join("output")).unwrap(), b"new");
    assert_eq!(disk::read(to.path().join("old-alias")).unwrap(), b"old");

    let source = from.path().join("in-progress");
    disk::create_dir(&source).unwrap();
    let partial = source.join(format!("{TEMP_PREFIX}upload"));
    disk::write(&partial, b"unfinished").unwrap();
    with_source(&dir(from.path()), c"in-progress", |item| {
        let mut publication = Publication::new(TransferMode::Move, item, &target).unwrap();
        assert_eq!(
            publication.publish(c"copy", None).unwrap_err().0,
            StatusCode::CONFLICT
        );
    });
    assert_eq!(disk::read(partial).unwrap(), b"unfinished");
    assert_eq!(disk::read_dir(to.path()).unwrap().count(), 2);
}

#[test]
fn exdev_reports_the_installed_copy_if_source_unlink_is_denied() {
    let Some((from, to)) = volumes() else { return };
    let source = from.path().join("input");
    disk::write(&source, b"complete").unwrap();
    let probe = from.path().join("unlink-probe");
    disk::write(&probe, b"").unwrap();
    disk::set_permissions(from.path(), disk::Permissions::from_mode(0o555)).unwrap();
    let can_unlink = disk::remove_file(probe).is_ok();
    let moved = with_source(&dir(from.path()), c"input", |item| {
        let target = dir(to.path());
        Publication::new(TransferMode::Move, item, &target)
            .unwrap()
            .publish(c"output", None)
    });
    disk::set_permissions(from.path(), disk::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(disk::read(to.path().join("output")).unwrap(), b"complete");
    if can_unlink {
        assert!(moved.unwrap());
        assert!(!source.exists());
    } else {
        let error = moved.unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert!(error.1.contains("目标副本已生成"));
        assert_eq!(disk::read(source).unwrap(), b"complete");
    }
}

#[test]
fn copying_a_character_node_obeys_the_same_kernel_permission_as_mknod() {
    let dest = tempfile::tempdir().unwrap();
    let target = dir(dest.path());
    // Only inspect /dev/null; neither open it for I/O nor move the system's node.
    with_source(&dir(Path::new("/dev")), c"null", |item| {
        assert!(FileType::from_raw_mode(item.stat.st_mode) == FileType::CharacterDevice);
        let probe = fs::mknodat(
            &target,
            c"control",
            FileType::CharacterDevice,
            Mode::RUSR,
            item.stat.st_rdev,
        );
        let result = Publication::new(TransferMode::Copy, item, &target)
            .and_then(|mut publication| publication.publish(c"copy", None));
        match probe {
            Ok(()) => {
                assert!(result.unwrap());
                let copied = stat_optional(&target, c"copy").unwrap().unwrap();
                assert!(FileType::from_raw_mode(copied.st_mode) == FileType::CharacterDevice);
                assert_eq!(copied.st_rdev, item.stat.st_rdev);
            }
            Err(Errno::PERM | Errno::ACCESS) => {
                assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
                assert_eq!(disk::read_dir(dest.path()).unwrap().count(), 0);
            }
            Err(Errno::OPNOTSUPP | Errno::NOSYS) => {
                assert_eq!(result.unwrap_err().0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
                assert_eq!(disk::read_dir(dest.path()).unwrap().count(), 0);
            }
            Err(err) => panic!("unexpected mknodat error: {err}"),
        }
    });
}
