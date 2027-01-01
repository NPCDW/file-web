use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;

use axum::body::to_bytes;
use zip::{ZipArchive, ZipWriter};

use super::output::zip_options;
use super::*;

fn request(path: &str, format: Format) -> Create {
    Create {
        paths: vec![path.into()],
        format,
        request_id: None,
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Files>) {
    let root = tempfile::tempdir().unwrap();
    let files = Arc::new(Files::new(root.path()).unwrap());
    fs::write(
        root.path().join("a.txt"),
        b"example payload for quota testing",
    )
    .unwrap();
    (root, files)
}

async fn terminal(archives: &Archives, owner: &str, id: &str) -> Status {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = archives.status(owner, id).unwrap();
            if !matches!(status, Status::Preparing) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap()
}

async fn wait_for(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

fn assert_failed(status: Status, message: &str) {
    assert!(
        matches!(status, Status::Failed { error } if error.contains(message)),
        "{}",
        serde_json::to_string(&status).unwrap()
    );
}

#[tokio::test]
async fn admission_and_idle_expiration_reclaim_job_slots_and_staging() {
    let (_root, files) = fixture();
    let archives = Archives::new(Limits {
        preparing: 1,
        jobs: 2,
        session_jobs: 1,
        ttl: Duration::from_millis(400),
        sweep: Duration::from_millis(10),
        ..Limits::default()
    });
    let submit = |owner: &str, path| {
        archives.submit(owner.into(), files.clone(), request(path, Format::Zip))
    };
    let first = submit("first", "a.txt").unwrap();
    let mut retry = request("a.txt", Format::Zip);
    retry.request_id = Some(first.id.clone());
    assert_eq!(
        archives
            .submit("first".into(), files.clone(), retry)
            .unwrap()
            .id,
        first.id
    );
    assert!(matches!(
        archives.status("first", &first.id),
        Ok(Status::Preparing)
    ));
    assert_eq!(
        submit("second", "a.txt").err().unwrap().0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert!(matches!(
        terminal(&archives, "first", &first.id).await,
        Status::Ready { .. }
    ));
    assert!(archives.0.quota.used() > 0);
    assert_eq!(
        submit("first", "a.txt").err().unwrap().0,
        StatusCode::TOO_MANY_REQUESTS
    );
    let second = submit("second", "missing").unwrap();
    assert_failed(terminal(&archives, "second", &second.id).await, "不存在");
    let third = submit("third", "a.txt").unwrap();
    assert!(matches!(
        terminal(&archives, "third", &third.id).await,
        Status::Ready { .. }
    ));
    wait_for(|| archives.0.jobs.lock().unwrap().is_empty()).await;
    assert_eq!(archives.0.quota.used(), 0);
    assert_eq!(
        archives.status("first", &first.id).err().unwrap().0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        archives
            .download("first", &first.id, false)
            .err()
            .unwrap()
            .0,
        StatusCode::NOT_FOUND
    );
    assert!(submit("first", "a.txt").is_ok());
}

#[tokio::test]
async fn failed_archives_do_not_occupy_active_slots_and_have_bounded_retention() {
    let (_root, files) = fixture();
    let archives = Archives::new(Limits {
        jobs: 1,
        session_jobs: 1,
        failed_jobs: 2,
        ..Limits::default()
    });
    let mut failed_ids = Vec::new();
    for _ in 0..4 {
        let job = archives
            .submit(
                "owner".into(),
                files.clone(),
                request("missing", Format::Zip),
            )
            .unwrap();
        assert_failed(terminal(&archives, "owner", &job.id).await, "不存在");
        failed_ids.push(job.id);
    }
    let jobs = archives.0.jobs.lock().unwrap();
    assert_eq!(
        jobs.values()
            .filter(|job| matches!(job.outcome, Outcome::Failed(_)))
            .count(),
        2
    );
    drop(jobs);
    assert_eq!(
        archives.status("owner", &failed_ids[0]).err().unwrap().0,
        StatusCode::NOT_FOUND
    );
    let ready = archives
        .submit("owner".into(), files, request("a.txt", Format::Zip))
        .unwrap();
    assert!(matches!(
        terminal(&archives, "owner", &ready.id).await,
        Status::Ready { .. }
    ));
}

#[tokio::test]
async fn archive_size_and_shared_disk_limits_release_quota() {
    let (_root, files) = fixture();
    let archives = Archives::new(Limits {
        archive_bytes: 256,
        disk_bytes: 256,
        ..Limits::default()
    });
    let submit = || {
        archives
            .submit("owner".into(), files.clone(), request("a.txt", Format::Zip))
            .unwrap()
    };
    let first = submit();
    assert!(matches!(
        terminal(&archives, "owner", &first.id).await,
        Status::Ready { .. }
    ));
    let bytes = archives.0.quota.used();
    assert!((129..=256).contains(&bytes));
    let second = submit();
    assert_failed(terminal(&archives, "owner", &second.id).await, "暂存空间");
    assert_eq!(archives.0.quota.used(), bytes);
    {
        let jobs = archives.0.jobs.lock().unwrap();
        let Outcome::Ready(stage) = &jobs[&first.id].outcome else {
            panic!("not ready")
        };
        let meta = stage.file.metadata().unwrap();
        assert_eq!(meta.nlink(), 0);
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(meta.len(), bytes);
    }
    let download = archives.download("owner", &first.id, false).unwrap();
    assert_eq!(download.length, bytes);
    assert_eq!(
        to_bytes(download.body, 256).await.unwrap().len() as u64,
        bytes
    );
    wait_for(|| archives.0.quota.used() == 0).await;
    let third = submit();
    assert!(matches!(
        terminal(&archives, "owner", &third.id).await,
        Status::Ready { .. }
    ));

    let limited = Archives::new(Limits {
        archive_bytes: 30,
        ..Limits::default()
    });
    let job = limited
        .submit("owner".into(), files, request("a.txt", Format::TarGz))
        .unwrap();
    assert_failed(terminal(&limited, "owner", &job.id).await, "暂存空间");
    assert_eq!(limited.0.quota.used(), 0);
}

#[tokio::test]
async fn too_many_entries_or_source_bytes_fail_without_an_artifact() {
    let (root, files) = fixture();
    fs::create_dir(root.path().join("dir")).unwrap();
    fs::write(root.path().join("dir/one"), b"").unwrap();
    fs::write(root.path().join("dir/two"), b"").unwrap();
    let archives = Archives::new(Limits {
        entries: 2,
        source_bytes: 16,
        ..Limits::default()
    });
    for (path, reason) in [("dir", "数量"), ("a.txt", "源文件总大小")] {
        let job = archives
            .submit("owner".into(), files.clone(), request(path, Format::Zip))
            .unwrap();
        assert_failed(terminal(&archives, "owner", &job.id).await, reason);
        assert_eq!(
            archives.download("owner", &job.id, false).err().unwrap().0,
            StatusCode::CONFLICT
        );
        assert_eq!(archives.0.quota.used(), 0);
    }
}

#[tokio::test]
async fn stalled_or_disconnected_downloads_release_the_file_and_slot() {
    let (root, files) = fixture();
    let mut seed = 123456789u32;
    let content: Vec<_> = (0..256 * 1024)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    fs::write(root.path().join("big.bin"), &content).unwrap();
    let archives = Archives::new(Limits {
        downloads: 1,
        download_time: Duration::from_millis(300),
        ..Limits::default()
    });
    let submit = || {
        archives
            .submit(
                "owner".into(),
                files.clone(),
                request("big.bin", Format::Zip),
            )
            .unwrap()
    };
    let first = submit();
    let second = submit();
    for id in [&first.id, &second.id] {
        assert!(matches!(
            terminal(&archives, "owner", id).await,
            Status::Ready { .. }
        ));
    }
    let stalled = archives.download("owner", &first.id, false).unwrap();
    assert!(stalled.length > DOWNLOAD_CHUNK);
    assert_eq!(
        archives
            .download("owner", &second.id, false)
            .err()
            .unwrap()
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    let before = archives.0.quota.used();
    wait_for(|| archives.0.downloads.available_permits() == 1).await;
    assert_eq!(archives.0.quota.used(), before - stalled.length);
    let disconnected = archives.download("owner", &second.id, false).unwrap();
    drop(disconnected.body);
    wait_for(|| archives.0.quota.used() == 0 && archives.0.downloads.available_permits() == 1)
        .await;
    drop(stalled.body);
}

#[test]
fn zip64_sizes_and_offset_only_entries_have_matching_headers() {
    // Exercise the production preflight choice without reading several GiB of data.
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("large", zip_options(5 * GIB)).unwrap();
    zip.write_all(b"sample").unwrap();
    let contents = zip.finish().unwrap().into_inner();
    assert_eq!(&contents[18..26], &[255; 8]);
    let mut archive = ZipArchive::new(Cursor::new(contents)).unwrap();
    let mut data = Vec::new();
    archive
        .by_name("large")
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, b"sample");

    // The leading hole gives a naturally positioned, small entry a ZIP64 offset but
    // not ZIP64 sizes. Inspect its central record as well as reading it back.
    let mut sparse = tempfile::tempfile().unwrap();
    let offset = u64::from(u32::MAX) + 16;
    sparse.seek(SeekFrom::Start(offset)).unwrap();
    let mut zip = ZipWriter::new(sparse);
    zip.start_file("offset", zip_options(6)).unwrap();
    zip.write_all(b"offset").unwrap();
    let sparse = zip.finish().unwrap();
    let mut archive = ZipArchive::new(sparse).unwrap();
    let mut entry = archive.by_name("offset").unwrap();
    assert_eq!(entry.header_start(), offset);
    assert_eq!(entry.size(), 6);
    let central = entry.central_header_start();
    data.clear();
    entry.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"offset");
    drop(entry);
    let mut sparse = archive.into_inner();
    sparse.seek(SeekFrom::Start(central)).unwrap();
    let mut header = [0; 46 + 6 + 12];
    sparse.read_exact(&mut header).unwrap();
    assert_eq!(&header[..4], b"PK\x01\x02");
    assert_eq!(&header[24..28], &6_u32.to_le_bytes());
    assert_eq!(&header[42..46], &[255; 4]);
    assert_eq!(&header[52..56], &[1, 0, 8, 0]);
    assert_eq!(&header[56..64], &offset.to_le_bytes());
}
