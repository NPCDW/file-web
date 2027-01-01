use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use axum::http::StatusCode;
use flate2::{Compression, write::GzEncoder};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use tar::{Builder, EntryType, Header};
use zip::{CompressionMethod, ZipWriter, result::ZipError, write::SimpleFileOptions};

use super::{Format, GIB, Limits};
use crate::error::{Error, Result};
use crate::files::{ArchiveEntry, Files, TEMP_PREFIX};
use crate::random_id;

pub(super) struct Quota {
    total: AtomicU64,
    limit: u64,
}

impl Quota {
    pub(super) fn new(limit: u64) -> Self {
        Self {
            total: AtomicU64::new(0),
            limit,
        }
    }

    fn reserve(&self, bytes: u64) -> io::Result<()> {
        let mut used = self.total.load(Ordering::Relaxed);
        loop {
            let next = used
                .checked_add(bytes)
                .filter(|total| *total <= self.limit)
                .ok_or(io::ErrorKind::StorageFull)?;
            match self
                .total
                .compare_exchange_weak(used, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return Ok(()),
                Err(current) => used = current,
            }
        }
    }

    fn release(&self, bytes: u64) {
        self.total.fetch_sub(bytes, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn used(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }
}

struct Reservation {
    quota: Arc<Quota>,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.quota.release(self.bytes);
    }
}

pub(super) struct Stage {
    // Keep field order: close the unlinked inode before releasing its quota.
    pub(super) file: File,
    reservation: Reservation,
    position: u64,
    limit: u64,
    deadline: Instant,
}

impl Stage {
    fn new(quota: Arc<Quota>, limit: u64, deadline: Instant) -> Result<Self> {
        let file = staged_file()?;
        Ok(Self {
            file,
            reservation: Reservation { quota, bytes: 0 },
            position: 0,
            limit,
            deadline,
        })
    }

    fn seal(mut self) -> io::Result<Self> {
        check_time(self.deadline)?;
        self.file.sync_data()?;
        check_time(self.deadline)?;
        let length = self.file.metadata()?.len();
        self.reservation
            .quota
            .release(self.reservation.bytes - length);
        self.reservation.bytes = length;
        self.seek(SeekFrom::Start(0))?;
        Ok(self)
    }

    pub(super) fn size(&self) -> u64 {
        self.reservation.bytes
    }
}

fn staged_file() -> Result<File> {
    let dir = fs::open(
        std::env::temp_dir(),
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mode = Mode::RUSR | Mode::WUSR;
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::EXCL;
    let file = match fs::openat(&dir, ".", flags | OFlags::TMPFILE, mode) {
        Ok(fd) => fd,
        Err(Errno::OPNOTSUPP | Errno::ISDIR | Errno::NOENT | Errno::INVAL) => {
            // Some filesystems don't support O_TMPFILE. Use the Files-reserved prefix so
            // this name can't be used through file APIs even if TMPDIR is under the root.
            let name = format!("{TEMP_PREFIX}{}", random_id()?);
            let fd = fs::openat(&dir, &name, flags | OFlags::CREATE | OFlags::NOFOLLOW, mode)?;
            fs::unlinkat(&dir, &name, AtFlags::empty())?;
            fd
        }
        Err(error) => return Err(error.into()),
    };
    if fs::fstat(&file)?.st_nlink != 0 {
        return Err(Error::internal());
    }
    Ok(file.into())
}

impl Write for Stage {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        check_time(self.deadline)?;
        if buf.is_empty() {
            return Ok(0);
        }
        let end = self
            .position
            .checked_add(buf.len() as u64)
            .filter(|end| *end <= self.limit)
            .ok_or(io::ErrorKind::StorageFull)?;
        let extra = end.saturating_sub(self.reservation.bytes);
        // ZIP also seeks back and patches its headers; only charge increases in file extent.
        if extra > 0 {
            self.reservation.quota.reserve(extra)?;
            self.reservation.bytes += extra;
        }
        let bytes = self.file.write(buf)?;
        self.position += bytes as u64;
        Ok(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        check_time(self.deadline)?;
        self.file.flush()
    }
}

impl Seek for Stage {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        self.position = self.file.seek(target)?;
        Ok(self.position)
    }
}

pub(super) fn build(
    files: &Files,
    paths: &[String],
    format: Format,
    quota: Arc<Quota>,
    limits: Limits,
    deadline: Instant,
) -> Result<Stage> {
    let mut out = Stage::new(quota, limits.archive_bytes, deadline)?;
    match format {
        Format::Zip => {
            let mut zip = ZipWriter::new(&mut out);
            traverse(files, paths, limits, deadline, |path, data| {
                if let Some(mut data) = data {
                    zip.start_file(path, zip_options(data.remaining))
                        .map_err(zip_error)?;
                    io::copy(&mut data, &mut zip).map_err(archive_io)?;
                } else {
                    zip.add_directory(path, SimpleFileOptions::default().unix_permissions(0o755))
                        .map_err(zip_error)?;
                }
                Ok(())
            })?;
            zip.finish().map_err(zip_error)?;
        }
        Format::TarGz => {
            let mut tar = Builder::new(GzEncoder::new(&mut out, Compression::fast()));
            traverse(files, paths, limits, deadline, |path, data| {
                let mut header = Header::new_gnu();
                if let Some(data) = data {
                    header.set_entry_type(EntryType::Regular);
                    header.set_mode(0o644);
                    header.set_size(data.remaining);
                    tar.append_data(&mut header, path, data)
                        .map_err(archive_io)?;
                } else {
                    header.set_entry_type(EntryType::Directory);
                    header.set_mode(0o755);
                    header.set_size(0);
                    tar.append_data(&mut header, path, io::empty())
                        .map_err(archive_io)?;
                }
                Ok(())
            })?;
            tar.into_inner()
                .map_err(archive_io)?
                .finish()
                .map_err(archive_io)?;
        }
    }
    out.seal().map_err(archive_io)
}

fn common_parent(paths: &[String]) -> &Path {
    let empty = Path::new("");
    let mut parents = paths
        .iter()
        .map(|path| Path::new(path).parent().unwrap_or(empty));
    let mut root = parents.next().unwrap_or(empty);
    for parent in parents {
        while !parent.starts_with(root) {
            root = root.parent().unwrap_or(empty);
        }
    }
    root
}

fn traverse(
    files: &Files,
    paths: &[String],
    limits: Limits,
    deadline: Instant,
    mut visit: impl FnMut(&str, Option<ExactFile>) -> Result<()>,
) -> Result<()> {
    let empty = Path::new("");
    let mut prefix = if paths.len() > 1 {
        // Keep the common parent itself as the top-level directory.
        common_parent(paths).parent().unwrap_or(empty)
    } else {
        empty
    };
    let mut remaining = limits.source_bytes;
    files.walk_archive(paths, limits.entries, |path, entry| {
        check_time(deadline).map_err(archive_io)?;
        let data = match entry {
            ArchiveEntry::File(file, size) => {
                remaining = remaining.checked_sub(size).ok_or(Error::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "归档源文件总大小超过服务器上限",
                ))?;
                Some(ExactFile {
                    file,
                    remaining: size,
                    deadline,
                })
            }
            ArchiveEntry::Directory => {
                if let [source] = paths
                    && path == source
                {
                    prefix = Path::new(source).parent().unwrap_or(empty);
                }
                None
            }
        };
        let member = Path::new(path)
            .strip_prefix(prefix)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(Error::internal)?;
        visit(member, data)
    })
}

pub(super) fn zip_options(size: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
        .unix_permissions(0o644)
        // Reserve ZIP64 in the local header before writing, with headroom for Deflate
        // expansion. The ZIP writer handles the central directory offsets separately.
        .large_file(size >= 3 * GIB)
}

struct ExactFile {
    file: File,
    remaining: u64,
    deadline: Instant,
}

impl Read for ExactFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.remaining.min(buf.len() as u64) as usize;
        if len == 0 {
            return Ok(0);
        }
        check_time(self.deadline)?;
        let bytes = self.file.read(&mut buf[..len])?;
        if bytes == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= bytes as u64;
        Ok(bytes)
    }
}

fn check_time(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

fn archive_io(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::StorageFull => Error::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "归档超过暂存空间上限或服务器磁盘空间不足",
        ),
        io::ErrorKind::TimedOut => Error::new(StatusCode::REQUEST_TIMEOUT, "准备归档超时"),
        io::ErrorKind::UnexpectedEof => Error::conflict("源文件在归档期间缩短，请重试"),
        _ => error.into(),
    }
}

fn zip_error(error: ZipError) -> Error {
    match error {
        ZipError::Io(error) => archive_io(error),
        _ => Error::internal(),
    }
}
