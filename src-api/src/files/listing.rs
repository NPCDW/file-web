use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{
    AtFlags, Dir, Entry, Errno, Error, Files, Kind, Result, Stat, fs, random_id, validate_path,
};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 200;
const MAX_SNAPSHOTS: usize = 32;
const CACHE_BYTES: usize = 64 * 1024 * 1024;
const CURSOR_IDLE_TTL: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    nearest: bool,
    cursor: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    filter: String,
    #[serde(default)]
    sort: ListSort,
    #[serde(default)]
    descending: bool,
    #[serde(default)]
    directories_only: bool,
}

#[derive(Eq, PartialEq)]
struct ListOrder {
    filter: String,
    sort: ListSort,
    descending: bool,
    directories_only: bool,
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum ListSort {
    #[default]
    Name,
    Type,
    Size,
    Date,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    directory: Entry,
    entries: Vec<Entry>,
    total: usize,
    next_cursor: Option<String>,
}

#[derive(Default)]
pub(super) struct Listings {
    // Limit the number of concurrently allocated scan buffers. Continuations only lock the cache.
    scan: Mutex<()>,
    snapshots: Mutex<VecDeque<Snapshot>>,
}

struct Snapshot {
    id: String,
    owner: Option<String>,
    order: ListOrder,
    directory: Entry,
    identity: (u64, u64, i64, i64, u64, i64, u64),
    next_offset: usize,
    entries: Vec<Entry>,
    bytes: usize,
    accessed: Instant,
}

fn identity(stat: &Stat) -> (u64, u64, i64, i64, u64, i64, u64) {
    (
        stat.st_dev as u64,
        stat.st_ino as u64,
        stat.st_size,
        stat.st_mtime,
        stat.st_mtime_nsec,
        stat.st_ctime,
        stat.st_ctime_nsec,
    )
}

fn expired_cursor() -> Error {
    Error::conflict("目录列表游标已失效，请刷新后重试")
}

fn parse_cursor(cursor: &str) -> Result<(&str, usize)> {
    let (id, offset) = cursor.split_once('.').ok_or_else(Error::listing_query)?;
    if id.len() != 43
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(Error::listing_query());
    }
    let offset = offset.parse().map_err(|_| Error::listing_query())?;
    Ok((id, offset))
}

impl Snapshot {
    fn page(&self, start: usize, limit: usize) -> Listing {
        let total = self.entries.len();
        let end = (start + limit).min(total);
        Listing {
            directory: self.directory.clone(),
            entries: self.entries[start..end].to_vec(),
            total,
            next_cursor: (end < total).then(|| format!("{}.{end}", self.id)),
        }
    }
}

impl Files {
    pub(crate) fn list_page(&self, query: ListQuery, owner: Option<String>) -> Result<Listing> {
        let ListQuery {
            path,
            nearest,
            cursor,
            limit,
            filter,
            sort,
            descending,
            directories_only,
        } = query;
        validate_path(&path, true)?;
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) || filter.len() > 512 {
            return Err(Error::listing_query());
        }
        let order = ListOrder {
            filter: filter.trim().to_lowercase(),
            sort,
            descending,
            directories_only,
        };
        if let Some(cursor) = cursor {
            if nearest {
                return Err(Error::listing_query());
            }
            let (id, start) = parse_cursor(&cursor)?;
            let mut snapshots = self
                .listings
                .snapshots
                .lock()
                .map_err(|_| Error::internal())?;
            snapshots.retain(|snapshot| snapshot.accessed.elapsed() < CURSOR_IDLE_TTL);
            let index = snapshots
                .iter()
                .position(|snapshot| snapshot.id == id)
                .ok_or_else(expired_cursor)?;
            let snapshot = &snapshots[index];
            if snapshot.owner != owner {
                return Err(expired_cursor());
            }
            if path != snapshot.directory.path
                || order != snapshot.order
                || start != snapshot.next_offset
                || start >= snapshot.entries.len()
            {
                return Err(Error::listing_query());
            }
            let (dir, _) = self
                .resolve_directory(&path, false, |_| Ok(()))
                .map_err(|_| expired_cursor())?;
            if identity(&fs::fstat(&dir)?) != snapshot.identity {
                snapshots.remove(index);
                return Err(expired_cursor());
            }
            let mut snapshot = snapshots.remove(index).expect("snapshot exists");
            let page = snapshot.page(start, limit);
            snapshot.next_offset = (start + limit).min(snapshot.entries.len());
            snapshot.accessed = Instant::now();
            snapshots.push_back(snapshot);
            return Ok(page);
        }

        let _scan = self.listings.scan.lock().map_err(|_| Error::internal())?;
        let (dir, path) = self.resolve_directory(&path, nearest, |_| Ok(()))?;
        let stat = fs::fstat(&dir)?;
        let directory = Entry::new(path, &stat);
        let mut entries = Vec::new();
        let mut string_bytes = 0;
        for item in Dir::read_from(&dir)? {
            let item = item?;
            let name = item.file_name();
            let Ok(display_name) = name.to_str() else {
                continue;
            };
            let child = if path.is_empty() {
                display_name.into()
            } else {
                format!("{path}/{display_name}")
            };
            if validate_path(&child, false).is_err()
                || (!order.filter.is_empty()
                    && !display_name.to_lowercase().contains(&order.filter))
            {
                continue;
            }
            let stat = match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => continue,
                Err(err) => return Err(err.into()),
            };
            if order.directories_only && Kind::from(&stat) != Kind::Directory {
                continue;
            }
            let entry = Entry::new(&child, &stat);
            string_bytes +=
                entry.path.capacity() + entry.name.capacity() + entry.permissions.capacity();
            entries.push(entry);
            if string_bytes + entries.capacity() * size_of::<Entry>() > CACHE_BYTES {
                return Err(Error(
                    StatusCode::INSUFFICIENT_STORAGE,
                    "目录列表过大，请缩小搜索范围",
                ));
            }
        }
        entries.sort_unstable_by(|left, right| {
            let group = (left.kind != Kind::Directory).cmp(&(right.kind != Kind::Directory));
            if group != std::cmp::Ordering::Equal {
                return group;
            }
            let by_name = left.name.cmp(&right.name);
            let comparison = match order.sort {
                ListSort::Name => by_name,
                ListSort::Type => super::entry_type_name(left)
                    .cmp(super::entry_type_name(right))
                    .then(by_name),
                ListSort::Size => left.size.cmp(&right.size).then(by_name),
                ListSort::Date => left.modified_at.cmp(&right.modified_at).then(by_name),
            };
            if !order.descending {
                return comparison;
            }
            let descending = match order.sort {
                ListSort::Name => by_name.reverse(),
                ListSort::Type => super::entry_type_name(left)
                    .cmp(super::entry_type_name(right))
                    .reverse()
                    .then(by_name.reverse()),
                ListSort::Size => left.size.cmp(&right.size).reverse().then(by_name.reverse()),
                ListSort::Date => left
                    .modified_at
                    .cmp(&right.modified_at)
                    .reverse()
                    .then(by_name.reverse()),
            };
            descending
        });
        let total = entries.len();
        if total <= limit {
            return Ok(Listing {
                directory,
                entries,
                total,
                next_cursor: None,
            });
        }
        let snapshot = Snapshot {
            id: random_id()?,
            owner,
            order,
            directory,
            identity: identity(&stat),
            next_offset: limit,
            bytes: string_bytes + entries.capacity() * size_of::<Entry>(),
            entries,
            accessed: Instant::now(),
        };
        let page = snapshot.page(0, limit);
        let mut snapshots = self
            .listings
            .snapshots
            .lock()
            .map_err(|_| Error::internal())?;
        snapshots.retain(|snapshot| snapshot.accessed.elapsed() < CURSOR_IDLE_TTL);
        let mut bytes = snapshots
            .iter()
            .map(|snapshot| snapshot.bytes)
            .sum::<usize>();
        while bytes + snapshot.bytes > CACHE_BYTES || snapshots.len() >= MAX_SNAPSHOTS {
            bytes -= snapshots
                .pop_front()
                .expect("new snapshot fits the cache")
                .bytes;
        }
        snapshots.push_back(snapshot);
        Ok(page)
    }
}
