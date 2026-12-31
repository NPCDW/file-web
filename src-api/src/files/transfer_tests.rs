use super::*;
use std::fs as disk;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use tempfile::TempDir;

fn dir(path: &Path) -> OwnedFd {
    fs::open(path, dir_flags(), Mode::empty()).unwrap()
}

#[test]
fn startup_cleanup_removes_stale_temps_and_delete_preflights_them() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("nested");
    disk::create_dir(&nested).unwrap();
    let files = Files::new(root.path()).unwrap();
    files.cleanup_temps();
    let stage = root.path().join(&files.temp_dir);
    assert!(!stage.exists());
    let (upload, _file) = files.start_upload("nested/new").unwrap();
    let active = stage.join(upload.name.to_str().unwrap());
    assert!(active.is_file());
    assert_eq!(disk::metadata(&stage).unwrap().mode() & 0o777, 0o700);
    assert_eq!(disk::read_dir(&nested).unwrap().count(), 0);
    let stale = stage.join(random_id().unwrap());
    disk::write(&stale, b"stale").unwrap();
    let stale_tree = stage.join(random_id().unwrap());
    disk::create_dir(&stale_tree).unwrap();
    disk::write(stale_tree.join("child"), b"stale").unwrap();
    let legacy = nested.join(format!("{}-{}", files.temp_dir, random_id().unwrap()));
    disk::write(&legacy, b"keep").unwrap();
    let unrelated = nested.join(&files.temp_dir);
    disk::create_dir(&unrelated).unwrap();
    disk::set_permissions(&unrelated, disk::Permissions::from_mode(0o700)).unwrap();
    let nested_file = unrelated.join(random_id().unwrap());
    disk::write(&nested_file, b"keep").unwrap();
    let invalid = stage.join("!".repeat(43));
    disk::write(&invalid, b"keep").unwrap();
    let other = Files::for_instance(root.path(), "other").unwrap();
    drop(other.start_upload("other").unwrap());
    let other_file = root.path().join(&other.temp_dir).join(random_id().unwrap());
    disk::write(&other_file, b"keep").unwrap();
    let restarted = Files::new(root.path()).unwrap();
    restarted.cleanup_temps();
    assert!(active.exists());
    assert!(stale.exists());
    drop(upload);
    assert!(!active.exists());
    restarted.cleanup_temps();
    assert!(!stale.exists());
    assert!(!stale_tree.exists());
    for keep in [invalid, nested_file, other_file, legacy] {
        assert_eq!(disk::read(keep).unwrap(), b"keep");
    }

    let tree = root.path().join("tree");
    disk::create_dir(&tree).unwrap();
    disk::write(tree.join("ordinary"), b"keep").unwrap();
    disk::write(tree.join(format!("{TEMP_PREFIX}active")), b"active").unwrap();
    assert_eq!(files.delete("tree").unwrap_err().0, StatusCode::CONFLICT);
    assert_eq!(disk::read(tree.join("ordinary")).unwrap(), b"keep");
}

#[test]
fn staging_rejects_links_and_shared_directories_without_touching_contents() {
    let root = tempfile::tempdir().unwrap();
    let files = Files::new(root.path()).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let stage = root.path().join(&files.temp_dir);
    let stale = outside.path().join(random_id().unwrap());
    disk::write(&stale, b"keep").unwrap();
    symlink(outside.path(), &stage).unwrap();
    files.cleanup_temps();
    assert_eq!(
        files.start_upload("new").err().unwrap().0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(disk::read(&stale).unwrap(), b"keep");
    disk::remove_file(&stage).unwrap();
    disk::create_dir(&stage).unwrap();
    disk::set_permissions(&stage, disk::Permissions::from_mode(0o755)).unwrap();
    let shared = stage.join(random_id().unwrap());
    disk::write(&shared, b"keep").unwrap();
    files.cleanup_temps();
    assert_eq!(
        files.start_upload("new").err().unwrap().0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(disk::read(shared).unwrap(), b"keep");
}

#[test]
fn upload_rechecks_the_original_parent_and_protects_concurrent_writes() {
    let root = tempfile::tempdir().unwrap();
    let files = Files::new(root.path()).unwrap();
    let sub = root.path().join("tree/sub");
    disk::create_dir_all(&sub).unwrap();
    let (upload, _) = files.start_upload("tree/sub/upload").unwrap();
    disk::write(root.path().join("input"), b"input").unwrap();
    let copy = files
        .prepare_transfer(TransferMode::Copy, "input", "tree/sub/copy", None, None)
        .unwrap();
    assert_eq!(files.delete("tree").unwrap_err().0, StatusCode::CONFLICT);
    disk::rename(&sub, root.path().join("old")).unwrap();
    disk::create_dir(&sub).unwrap();
    assert_eq!(
        files
            .finish_upload("tree/sub/upload", upload)
            .err()
            .unwrap()
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(files.delete("old").unwrap_err().0, StatusCode::CONFLICT);
    assert_eq!(
        files.publish_transfer(copy).err().unwrap().0,
        StatusCode::CONFLICT
    );
    assert_eq!(disk::read_dir(&sub).unwrap().count(), 0);
    assert_eq!(disk::read_dir(root.path().join("old")).unwrap().count(), 0);
    assert_eq!(
        disk::read_dir(root.path().join(&files.temp_dir))
            .unwrap()
            .count(),
        0
    );
    files.delete("old").unwrap();
}

#[test]
fn nested_mount_uses_its_own_stage_for_writes_and_restart_cleanup() {
    // /dev/shm is normally a nested tmpfs. Keep all writes in private tempdirs.
    let Ok(folder) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let base = dir(Path::new("/dev"));
    let shm = dir(Path::new("/dev/shm"));
    if move_source::mount_id(&base).unwrap() == move_source::mount_id(&shm).unwrap() {
        return;
    }
    let stage = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempdir_in("/dev/shm")
        .unwrap();
    disk::set_permissions(stage.path(), disk::Permissions::from_mode(0o700)).unwrap();
    let instance = stage
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix(TEMP_PREFIX)
        .unwrap();
    let files = Files::for_instance(Path::new("/dev"), instance).unwrap();
    let path = folder
        .path()
        .strip_prefix("/dev")
        .unwrap()
        .join("upload.txt");
    let path = path.to_str().unwrap();
    let (upload, mut file) = files.start_upload(path).unwrap();
    assert!(stage.path().join(upload.name.to_str().unwrap()).is_file());
    file.write_all(b"original").unwrap();
    files.finish_upload(path, upload).unwrap();
    let version = files.read_text(path, false).unwrap().version;
    files.save(path, "edited", &version, false).unwrap();
    assert_eq!(
        disk::read(folder.path().join("upload.txt")).unwrap(),
        b"edited"
    );
    let source = tempfile::tempdir_in("/tmp").unwrap();
    let input = source.path().join("input");
    let output = folder.path().join("output");
    disk::write(&input, b"move me").unwrap();
    let between_mounts = Files::for_instance(Path::new("/"), instance).unwrap();
    let prepared = between_mounts
        .prepare_transfer(
            TransferMode::Move,
            input.strip_prefix("/").unwrap().to_str().unwrap(),
            output.strip_prefix("/").unwrap().to_str().unwrap(),
            None,
            None,
        )
        .unwrap();
    assert_eq!(disk::read_dir(stage.path()).unwrap().count(), 1);
    assert!(input.exists());
    assert!(!output.exists());
    between_mounts
        .publish_transfer(prepared)
        .unwrap()
        .finish()
        .unwrap();
    assert_eq!(disk::read(output).unwrap(), b"move me");
    assert!(!input.exists());
    let stale = stage.path().join(random_id().unwrap());
    disk::write(&stale, b"stale").unwrap();
    files.cleanup_temps();
    assert!(!stale.exists());
    assert_eq!(disk::read_dir(stage.path()).unwrap().count(), 0);
}

#[test]
fn copy_inherits_destination_default_acl_in_a_private_workspace() {
    let root = tempfile::tempdir().unwrap();
    let files = Files::new(root.path()).unwrap();
    let sub = root.path().join("sub");
    disk::create_dir(&sub).unwrap();
    disk::create_dir(root.path().join("tree")).unwrap();
    disk::write(root.path().join("tree/file"), b"data").unwrap();
    // Linux POSIX ACL xattr version 2 with owner, group and other entries.
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, permissions) in [(1u16, 7u16), (4, 5), (32, 0)] {
        acl.extend(tag.to_le_bytes());
        acl.extend(permissions.to_le_bytes());
        acl.extend(u32::MAX.to_le_bytes());
    }
    let attr = c"system.posix_acl_default";
    match fs::fsetxattr(dir(&sub), attr, &acl, fs::XattrFlags::empty()) {
        Err(Errno::OPNOTSUPP | Errno::PERM) => return,
        result => result.unwrap(),
    }
    let prepared = files
        .prepare_transfer(TransferMode::Copy, "tree", "sub/tree", None, None)
        .unwrap();
    let (upload, _) = files.start_upload("parallel").unwrap();
    files.finish_upload("parallel", upload).unwrap();
    files.publish_transfer(prepared).unwrap().finish().unwrap();
    let mut inherited = vec![0; acl.len()];
    fs::fgetxattr(dir(&sub.join("tree")), attr, &mut inherited[..]).unwrap();
    assert_eq!(inherited, acl);
    let stage = root.path().join(&files.temp_dir);
    assert_eq!(disk::read_dir(&stage).unwrap().count(), 0);
    assert_eq!(fs::fgetxattr_query(dir(&stage), attr), Err(Errno::NODATA));
}

#[test]
fn ordinary_copy_preserves_executable_and_private_mode_bits() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("program");
    disk::write(&source, b"program").unwrap();
    disk::set_permissions(&source, disk::Permissions::from_mode(0o751)).unwrap();
    let files = Files::new(root.path()).unwrap();
    files
        .transfer(TransferMode::Copy, "program", "copy", None)
        .unwrap();
    assert_eq!(
        disk::metadata(root.path().join("copy")).unwrap().mode() & 0o777,
        0o751
    );
}

#[test]
fn staged_copy_publishes_a_file_replaced_at_the_source() {
    let root = tempfile::tempdir().unwrap();
    disk::write(root.path().join("file"), b"copied bytes").unwrap();
    let files = Files::new(root.path()).unwrap();
    let prepared = files
        .prepare_transfer(TransferMode::Copy, "file", "copy", None, None)
        .unwrap();
    disk::write(root.path().join("new-version"), b"updated source").unwrap();
    disk::rename(root.path().join("new-version"), root.path().join("file")).unwrap();

    let result = files.publish_transfer(prepared).unwrap().finish().unwrap();
    assert_eq!(result.changed_paths, ["file"]);
    assert_eq!(
        disk::read(root.path().join("copy")).unwrap(),
        b"copied bytes"
    );
    assert_eq!(
        disk::read(root.path().join("file")).unwrap(),
        b"updated source"
    );
}

#[test]
fn staged_copy_reports_nested_edits_additions_and_removals() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("tree/sub");
    disk::create_dir_all(&sub).unwrap();
    disk::write(sub.join("edited"), b"before").unwrap();
    disk::write(sub.join("removed"), b"old").unwrap();
    disk::write(sub.join("stable"), b"stable").unwrap();
    let files = Files::new(root.path()).unwrap();
    let prepared = files
        .prepare_transfer(TransferMode::Copy, "tree", "copy", None, None)
        .unwrap();
    disk::write(sub.join("edited"), b"after staging").unwrap();
    disk::remove_file(sub.join("removed")).unwrap();
    let published = files.publish_transfer(prepared).unwrap();
    disk::write(sub.join("added"), b"new").unwrap();

    let result = published.finish().unwrap();
    assert_eq!(
        result.changed_paths,
        [
            "tree/sub",
            "tree/sub/added",
            "tree/sub/edited",
            "tree/sub/removed"
        ]
    );
    let copied = root.path().join("copy/sub");
    assert_eq!(disk::read(copied.join("edited")).unwrap(), b"before");
    assert_eq!(disk::read(copied.join("removed")).unwrap(), b"old");
    assert!(!copied.join("added").exists());
}

#[test]
fn copy_still_rejects_a_changed_destination_after_staging() {
    let root = tempfile::tempdir().unwrap();
    disk::write(root.path().join("file"), b"source").unwrap();
    disk::write(root.path().join("copy"), b"original target").unwrap();
    let files = Files::new(root.path()).unwrap();
    let prepared = files
        .prepare_transfer(
            TransferMode::Copy,
            "file",
            "copy",
            Some(ConflictPolicy::Overwrite),
            None,
        )
        .unwrap();
    disk::write(root.path().join("file"), b"changed source").unwrap();
    disk::write(root.path().join("copy"), b"changed target").unwrap();

    assert_eq!(
        files.publish_transfer(prepared).err().unwrap().0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        disk::read(root.path().join("copy")).unwrap(),
        b"changed target"
    );
    assert_eq!(
        disk::read_dir(root.path().join(&files.temp_dir))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn staged_copy_refuses_a_source_parent_replaced_before_publication() {
    let root = tempfile::tempdir().unwrap();
    disk::create_dir(root.path().join("source")).unwrap();
    disk::write(root.path().join("source/file"), b"original").unwrap();
    let files = Files::new(root.path()).unwrap();
    let prepared = files
        .prepare_transfer(TransferMode::Copy, "source/file", "copy", None, None)
        .unwrap();
    disk::rename(root.path().join("source"), root.path().join("old-source")).unwrap();
    disk::create_dir(root.path().join("source")).unwrap();
    disk::write(root.path().join("source/file"), b"replacement").unwrap();

    assert_eq!(
        files.publish_transfer(prepared).err().unwrap().0,
        StatusCode::CONFLICT
    );
    assert!(!root.path().join("copy").exists());
    assert_eq!(
        disk::read(root.path().join("old-source/file")).unwrap(),
        b"original"
    );
    assert_eq!(
        disk::read(root.path().join("source/file")).unwrap(),
        b"replacement"
    );
}

fn destination(path: &Path) -> Destination {
    Files::new(path)
        .unwrap()
        .destination("output", None)
        .unwrap()
        .0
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
        let target = destination(to.path());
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
    let target = destination(to.path());
    disk::write(from.path().join("input"), b"new").unwrap();
    disk::write(to.path().join("output"), b"old").unwrap();
    disk::hard_link(to.path().join("output"), to.path().join("old-alias")).unwrap();
    with_source(&dir(from.path()), c"input", |item| {
        let previous = stat_optional(&target.parent, c"output").unwrap().unwrap();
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
    assert_eq!(
        disk::read_dir(to.path().join(&target.temp_dir))
            .unwrap()
            .count(),
        0
    );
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
        let target = destination(to.path());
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
    let target = destination(dest.path());
    // Only inspect /dev/null; neither open it for I/O nor move the system's node.
    with_source(&dir(Path::new("/dev")), c"null", |item| {
        assert!(FileType::from_raw_mode(item.stat.st_mode) == FileType::CharacterDevice);
        let probe = fs::mknodat(
            &target.parent,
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
                let copied = stat_optional(&target.parent, c"copy").unwrap().unwrap();
                assert!(FileType::from_raw_mode(copied.st_mode) == FileType::CharacterDevice);
                assert_eq!(copied.st_rdev, item.stat.st_rdev);
            }
            Err(Errno::PERM | Errno::ACCESS) => {
                assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
                assert_eq!(
                    disk::read_dir(dest.path().join(&target.temp_dir))
                        .unwrap()
                        .count(),
                    0
                );
            }
            Err(Errno::OPNOTSUPP | Errno::NOSYS) => {
                assert_eq!(result.unwrap_err().0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
                assert_eq!(
                    disk::read_dir(dest.path().join(&target.temp_dir))
                        .unwrap()
                        .count(),
                    0
                );
            }
            Err(err) => panic!("unexpected mknodat error: {err}"),
        }
    });
}
