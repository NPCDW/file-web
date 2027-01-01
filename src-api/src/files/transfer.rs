use super::*;

impl Files {
    pub fn check_transfer(
        &self,
        mode: TransferMode,
        source: &str,
        destination: &str,
        include_count: bool,
    ) -> Result<TransferCheck> {
        let paths = self.transfer_paths(mode, source, destination)?;
        let item_count = (mode == TransferMode::Copy && include_count)
            .then(|| CopySnapshot::count(paths.source(), destination))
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
                    &paths.to,
                    source,
                    destination,
                    copy_progress,
                )?;
                (Some(temp), None, Some(manifest))
            }
            TransferMode::Move
                if move_source::mount_id(&paths.from)?
                    != move_source::mount_id(&paths.to.parent)? =>
            {
                let tree = MoveSource::capture(source_item)?;
                let temp = Temp::copy_from(source_item, &paths.to, Some(&tree))?;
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
        let (to, new_name) = self.destination(&destination, Some(&paths.source_stat))?;
        if !same_directory(&paths.from, &from)? || !same_directory(&paths.to.parent, &to.parent)? {
            return Err(transfer_changed());
        }
        if mode == TransferMode::Move {
            let stat = fs::statat(&from, &paths.old_name, AtFlags::SYMLINK_NOFOLLOW)?;
            if !move_source::same_version(&paths.source_stat, &stat) {
                return Err(transfer_changed());
            }
        }
        let target = stat_optional(&to.parent, &new_name)?;
        match (&paths.target, &target) {
            (Some(expected), Some(actual)) if move_source::same_version(expected, actual) => {}
            (None, None) => {}
            _ => return Err(transfer_changed()),
        }
        let conflict = paths.conflict();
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
                if !publication
                    .publish_at(&new_name, None, &destination)
                    .map_err(|error| error.attach_write_path(&source_path))?
                {
                    return Err(Errno::EXIST.into());
                }
                publication.inspect_published(&new_name, &destination, &source_path)?
            }
            Some(policy) => {
                let conflict = conflict
                    .ok_or_else(|| Error::conflict("目标已不存在，请重新检查冲突后重试"))?;
                match (policy, conflict) {
                    (Rename, _) => {
                        let prefix_len = destination.len() - new_name.to_bytes().len();
                        let suffix_bytes = source_manifest
                            .as_ref()
                            .map_or(0, CopySnapshot::max_suffix_bytes);
                        let limit = MAX_PATH.saturating_sub(prefix_len + suffix_bytes);
                        let renamed = publication
                            .publish_renamed_at(&new_name, limit, &destination[..prefix_len])
                            .map_err(|error| error.attach_write_path(&source_path))?;
                        let path = format!(
                            "{}{}",
                            &destination[..prefix_len],
                            renamed.to_str().map_err(|_| Error::internal())?
                        );
                        publication.inspect_published(&renamed, &path, &source_path)?
                    }
                    (Overwrite, TransferConflict::File) => {
                        publication
                            .publish_at(&new_name, target.as_ref(), &destination)
                            .map_err(|error| error.attach_write_path(&source_path))?;
                        publication.inspect_published(&new_name, &destination, &source_path)?
                    }
                    _ => return Err(Error::conflict("冲突策略已变化，请重新检查后重试")),
                }
            }
        };
        Ok(PublishedTransfer {
            entry,
            move_source: publication.move_source.take(),
            source_manifest,
            source_path,
            parent: from,
            name: old_name,
            stat: source_stat,
        })
    }

    pub(super) fn transfer_paths(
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
        let (to, new_name) = self.destination(destination, Some(&source_stat))?;
        let target = stat_optional(&to.parent, &new_name)?;
        Ok(TransferPaths {
            from,
            old_name,
            source_stat,
            to,
            new_name,
            target,
        })
    }
}

pub(super) struct TransferPaths {
    from: OwnedFd,
    old_name: CString,
    source_stat: Stat,
    pub(super) to: Destination,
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
    entry: Entry,
    move_source: Option<MoveSource>,
    source_manifest: Option<CopySnapshot>,
    source_path: String,
    parent: OwnedFd,
    name: CString,
    stat: Stat,
}

impl PublishedTransfer {
    pub(crate) fn path(&self) -> &str {
        &self.entry.path
    }

    pub(crate) fn finish(self) -> Result<CopyResult> {
        let source = TransferItem {
            parent: &self.parent,
            name: &self.name,
            stat: &self.stat,
        };
        if let Some(tree) = self.move_source {
            tree.remove(source).map_err(|_| {
                move_cleanup_error(&self.entry.path).attach_write_path(&self.source_path)
            })?;
            sync_published(&self.entry.path, || fs::fsync(&self.parent))
                .map_err(|error| error.attach_write_path(&self.source_path))?;
        }
        // Ordinary copies only report changes. Scan the pinned source after publication
        // so a large tree does not hold up unrelated writes.
        let (changed_paths, item_count) =
            self.source_manifest.map_or((Vec::new(), 0), |manifest| {
                manifest.changed_paths(source, &self.source_path)
            });
        Ok(CopyResult {
            entry: self.entry,
            item_count,
            changed_paths,
        })
    }
}

impl TransferPaths {
    pub(super) fn source(&self) -> TransferItem<'_> {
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
pub(super) struct TransferItem<'a> {
    pub(super) parent: &'a OwnedFd,
    pub(super) name: &'a CStr,
    pub(super) stat: &'a Stat,
}

impl TransferItem<'_> {
    fn verify(self) -> Result<()> {
        let current = stat_optional(self.parent, self.name)?.ok_or_else(transfer_changed)?;
        self.verify_stat(&current)
    }

    pub(super) fn verify_stat(self, current: &Stat) -> Result<()> {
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
    target: &'a Destination,
    temp: Option<Temp>,
    move_source: Option<MoveSource>,
    defer_source_cleanup: bool,
}

impl<'a> Publication<'a> {
    fn inspect_published(&self, name: &CStr, path: &str, source: &str) -> Result<Entry> {
        entry_at(&self.target.parent, name, path).map_err(|error| {
            self.after_publication_error(error.published(path))
                .attach_write_path(source)
        })
    }

    fn after_publication_error(&self, error: Error) -> Error {
        if self.move_source.is_some() {
            error
                .code("sourceCleanupPending")
                .write(WriteOutcome::Partial, [])
        } else {
            error
        }
    }

    #[cfg(test)]
    fn new(mode: TransferMode, source: TransferItem<'a>, target: &'a Destination) -> Result<Self> {
        let temp = if mode == TransferMode::Copy {
            Some(Temp::copy_from(source, target, None)?)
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
        target: &'a Destination,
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
    #[cfg(test)]
    fn publish(&mut self, name: &CStr, overwrite: Option<&Stat>) -> Result<bool> {
        self.publish_at(name, overwrite, &name.to_string_lossy())
    }

    fn publish_at(&mut self, name: &CStr, overwrite: Option<&Stat>, path: &str) -> Result<bool> {
        self.publish_at_with_sync(name, overwrite, path, |target, source| {
            let target = fs::fsync(target);
            let source = fs::fsync(source);
            target.and(source)
        })
    }

    fn publish_at_with_sync(
        &mut self,
        name: &CStr,
        overwrite: Option<&Stat>,
        path: &str,
        sync_directories: impl FnOnce(&OwnedFd, &OwnedFd) -> rustix::io::Result<()>,
    ) -> Result<bool> {
        loop {
            if let Some(tree) = &self.move_source {
                tree.verify(self.source)?;
            } else if self.temp.is_none() {
                self.source.verify()?;
            }
            let flags = if let Some(stat) = overwrite {
                let current =
                    stat_optional(&self.target.parent, name)?.ok_or_else(transfer_changed)?;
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
                    &self.target.parent,
                    name,
                    flags,
                ),
            };
            match result {
                Ok(()) => {
                    let synced = if let Some(temp) = &self.temp {
                        temp.sync(path)
                    } else {
                        sync_published(path, || {
                            sync_directories(&self.target.parent, self.source.parent)
                        })
                    };
                    synced.map_err(|error| self.after_publication_error(error))?;
                    if let Some(tree) = &self.move_source
                        && !self.defer_source_cleanup
                    {
                        tree.remove(self.source)
                            .map_err(|_| move_cleanup_error(path))?;
                        sync_published(path, || fs::fsync(self.source.parent))?;
                    }
                    return Ok(true);
                }
                Err(Errno::EXIST) if overwrite.is_none() => return Ok(false),
                Err(Errno::XDEV) if self.temp.is_none() => {
                    if overwrite.is_none() && stat_optional(&self.target.parent, name)?.is_some() {
                        return Ok(false);
                    }
                    let tree = MoveSource::capture(self.source)?;
                    self.temp = Some(Temp::copy_from(self.source, self.target, Some(&tree))?);
                    self.move_source = Some(tree);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    #[cfg(test)]
    fn publish_renamed(&mut self, name: &CStr, limit: usize) -> Result<CString> {
        self.publish_renamed_at(name, limit, "")
    }

    fn publish_renamed_at(&mut self, name: &CStr, limit: usize, prefix: &str) -> Result<CString> {
        let fs_limit = fs::fstatvfs(&self.target.parent)?.f_namemax as usize;
        let limit = limit.min(MAX_NAME).min(fs_limit);
        for _ in 0..16 {
            let id = random_id()?;
            let suffix = format!(" ({})", &id[..12]);
            let candidate = renamed_name(name, Kind::from(self.source.stat), limit, &suffix)?;
            let path = format!(
                "{prefix}{}",
                candidate.to_str().map_err(|_| Error::internal())?
            );
            if self.publish_at(&candidate, None, &path)? {
                return Ok(candidate);
            }
        }
        Err(Error::conflict("无法生成不重复的名称，请重试"))
    }
}

fn move_cleanup_error(path: &str) -> Error {
    Error::conflict("目标副本已生成，但源项目未完全移除；请检查两端，不要重复移动")
        .code("sourceCleanupIncomplete")
        .write(WriteOutcome::Partial, [path.to_owned()])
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

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;

#[cfg(test)]
mod write_outcome_tests {
    use super::*;
    use axum::{body::to_bytes, response::IntoResponse};

    #[tokio::test]
    async fn rename_publishes_before_a_directory_sync_error_and_reports_destination() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("before.txt");
        let to = root.path().join("after.txt");
        std::fs::write(&from, b"keep this body").unwrap();
        let files = Files::new(root.path()).unwrap();
        let paths = files
            .transfer_paths(TransferMode::Move, "before.txt", "after.txt")
            .unwrap();
        let mut publication = Publication::prepared(paths.source(), &paths.to, None, None);
        let error = publication
            .publish_at_with_sync(&paths.new_name, None, "after.txt", |_, _| {
                assert!(!from.exists());
                assert_eq!(std::fs::read(&to).unwrap(), b"keep this body");
                Err(Errno::IO)
            })
            .unwrap_err();
        let response = error.attach_write_path("before.txt").into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], "postCommitCheckFailed");
        assert_eq!(payload["outcome"], "published");
        assert_eq!(
            payload["paths"],
            serde_json::json!(["after.txt", "before.txt"])
        );
        assert!(!from.exists());
        assert_eq!(std::fs::read(to).unwrap(), b"keep this body");
    }

    #[test]
    fn cross_filesystem_source_cleanup_failure_is_partial_and_names_both_paths() {
        let error = move_cleanup_error("destination/item").attach_write_path("source/item");
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(error.detail().0, "sourceCleanupIncomplete");
        assert_eq!(error.outcome(), Some(WriteOutcome::Partial));
        assert_eq!(error.detail().1, &["destination/item", "source/item"]);
    }
}
