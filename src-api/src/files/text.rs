use super::*;

impl Files {
    pub fn read_text(&self, path: &str, as_text: bool) -> Result<Text> {
        let (parent, name) = self.parent(path)?;
        let (file, stat) = regular_file(&parent, &name)?;
        check_text(path, &stat, as_text)?;
        let version = file_version(&stat);
        let text = read_validated_text(&file, &version)?;
        Ok(Text { text, version })
    }

    pub fn save(&self, path: &str, text: &str, version: &str, as_text: bool) -> Result<SavedText> {
        self.save_with(path, text, version, as_text, text_metadata::preserve)
    }

    pub(super) fn save_with(
        &self,
        path: &str,
        text: &str,
        version: &str,
        as_text: bool,
        preserve: impl FnOnce(&File, &File, &Stat) -> Result<()>,
    ) -> Result<SavedText> {
        if text.len() > MAX_TEXT {
            return Err(text_too_large());
        }
        if text.contains('\0') {
            return Err(Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "文本不能包含 NUL 字符",
            ));
        }
        let (to, name) = self.destination(path, None)?;
        let (mut original, stat) = open_regular(&to.parent, &name, OFlags::RDWR)?;
        check_text(path, &stat, as_text)?;
        if file_version(&stat) != version {
            return Err(changed());
        }
        if as_text {
            // Validate the same pinned inode whose version we checked, not a fresh path lookup.
            read_validated_text(&original, version)?;
        }
        let staged = if stat.st_nlink == 1 {
            let temp = Temp::for_text_replacement(&to)?;
            let mut file = temp.open_new()?;
            file.write_all(text.as_bytes())?;
            preserve(&original, &file, &stat)?;
            file.sync_all()?;
            Some((temp, file))
        } else {
            None
        };
        let (parent, _) = self.parent(path)?;
        if !same_directory(&parent, &to.parent)? {
            return Err(changed());
        }
        let current = fs::statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        if file_version(&current) != version {
            return Err(changed());
        }
        if stat.st_nlink > 1 {
            let mut backup = original.try_clone()?;
            backup.seek(SeekFrom::Start(0))?;
            let mut previous = Vec::with_capacity(stat.st_size.max(0) as usize);
            backup
                .take(MAX_TEXT as u64 + 1)
                .read_to_end(&mut previous)?;
            let current =
                fs::statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| changed())?;
            if previous.len() > MAX_TEXT
                || file_version(&fs::fstat(&original)?) != version
                || file_version(&current) != version
            {
                return Err(changed());
            }
            original.seek(SeekFrom::Start(0))?;
            let write_result = (|| -> io::Result<()> {
                original.set_len(0)?;
                original.seek(SeekFrom::Start(0))?;
                original.write_all(text.as_bytes())?;
                original.sync_all()
            })();
            if let Err(error) = write_result {
                let restore_result = (|| -> io::Result<()> {
                    original.set_len(0)?;
                    original.seek(SeekFrom::Start(0))?;
                    original.write_all(&previous)?;
                    original.sync_all()
                })();
                if restore_result.is_err() {
                    return Err(Error::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "保存硬链接文件失败，恢复旧内容也失败，请立即检查该文件及其链接",
                    )
                    .code("restoreFailed")
                    .write(WriteOutcome::Unknown, [path.to_owned()]));
                }
                return Err(error.into());
            }
            let committed =
                fs::fstat(&original).map_err(|error| Error::from(error).published(path))?;
            sync_published(path, || fs::fsync(&parent))?;
            return Ok(SavedText {
                entry: Entry::new(path, &committed),
                version: file_version(&committed),
            });
        }
        let (temp, file) = staged.ok_or_else(Error::internal)?;
        temp.rename(&name, RenameFlags::empty())?;
        temp.sync(path)?;
        let committed = fs::fstat(&file).map_err(|error| Error::from(error).published(path))?;
        Ok(SavedText {
            entry: Entry::new(path, &committed),
            version: file_version(&committed),
        })
    }
}

fn changed() -> Error {
    Error::conflict("文件已被修改，请重新打开后再保存").code("versionConflict")
}

fn text_too_large() -> Error {
    Error::new(StatusCode::PAYLOAD_TOO_LARGE, "文本预览和编辑上限为 16 MiB")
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
        Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "此文件不是有效的 UTF-8 文本",
        )
    })?;
    if text.contains('\0') {
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "此文件包含二进制内容",
        ));
    }
    Ok(text)
}
