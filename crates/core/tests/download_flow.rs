//! 多线程 HTTP Range 下载引擎与断点续传集成测试（本地 Mock，零外部网络）。

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::DownloadConfig;
use pandesk_core::DownloadManager;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::FsId;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use pandesk_core::TransferStatus;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

fn make_payload(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 37 + (i >> 8) * 13) % 256).unwrap_or(0))
        .collect()
}

fn parse_range_header(req: &str, total: usize) -> Option<(usize, usize)> {
    for line in req.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("range: bytes=") {
            let (s, e) = rest.trim().split_once('-')?;
            let start = s.parse::<usize>().ok()?;
            let end = if e.is_empty() {
                total.saturating_sub(1)
            } else {
                e.parse::<usize>().ok()?.min(total.saturating_sub(1))
            };
            if start <= end && start < total {
                return Some((start, end));
            }
        }
    }
    None
}

async fn spawn_range_mock(payload: Arc<Vec<u8>>, chunk_delay_ms: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock port");
    let addr = listener.local_addr().expect("local addr");
    let base = format!("http://{addr}");
    let base_srv = base.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let data = Arc::clone(&payload);
            let url_base = base_srv.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");

                if first_line.contains("/rest/2.0/membership/user/info") {
                    let body =
                        br#"{"errno":0,"user_info":{"uk":50001,"username":"dluser","is_svip":1}}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                } else if first_line.contains("/api/quota") {
                    let body = br#"{"errno":0,"total":100000,"used":1000}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                } else if first_line.contains("/rest/2.0/pcs/file") {
                    let body = format!(
                        r#"{{"errno":0,"urls":[{{"url":"{url_base}/file/big.bin","encrypt":0}}]}}"#
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                } else if first_line.contains("/file/big.bin") {
                    if !req.contains("BDUSS=MOCK_DL_BDUSS") {
                        let _ = stream
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let total = data.len();
                    let (start, end, status) = match parse_range_header(&req, total) {
                        Some((s, e)) => {
                            if e - s + 1 > 2 * 1024 * 1024 {
                                let _ = stream
                                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 14\r\nConnection: close\r\n\r\nrange too big!")
                                    .await;
                                return;
                            }
                            (s, e, "206 Partial Content")
                        }
                        None => (0, total.saturating_sub(1), "200 OK"),
                    };
                    let slice = &data[start..=end];
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    if chunk_delay_ms == 0 {
                        let _ = stream.write_all(slice).await;
                    } else {
                        for part in slice.chunks(64 * 1024) {
                            if stream.write_all(part).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(chunk_delay_ms)).await;
                        }
                    }
                } else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        }
    });

    base
}

#[tokio::test]
async fn multithreaded_range_download_completes_and_matches_bytes() {
    let payload = Arc::new(make_payload(6 * 1024 * 1024 + 137));
    let base = spawn_range_mock(Arc::clone(&payload), 0).await;

    let tmp = tempdir().expect("tempdir");
    let target_dir = tmp.path().join("downloads");
    let store_path = tmp.path().join("transfers.json");

    let auth = Arc::new(AuthService::with_options(
        Arc::new(MemoryCredentialStore::new()),
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let _ = auth
        .import_cookie("BDUSS=MOCK_DL_BDUSS")
        .await
        .expect("import cookie");

    let config = DownloadConfig {
        threads_per_task: 2,
        max_concurrent_tasks: 2,
        auto_resume_on_restart: true,
        ..Default::default()
    };
    let manager = DownloadManager::new(auth, store_path, config);

    let entry = FileEntry {
        fs_id: FsId::new(9001),
        name: "big.bin".to_owned(),
        path: RemotePath::try_new("/big.bin").expect("valid path"),
        is_dir: false,
        category: FileCategory::Other,
        size_bytes: payload.len() as u64,
        modified_at: 1_700_000_000,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let task_id = manager
        .enqueue(&entry, &target_dir)
        .expect("enqueue download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (tasks, _) = manager.snapshot();
        let task = tasks.iter().find(|t| t.id == task_id).expect("task exists");
        if task.status == TransferStatus::Completed {
            break;
        }
        if task.status == TransferStatus::Failed {
            panic!("download failed unexpectedly: {:?}", task.error_message);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "download timed out: {:?}",
            task
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let final_path = target_dir.join("big.bin");
    let part_path = target_dir.join("big.bin.pandesk.part");
    assert!(!part_path.exists(), "part file should be renamed away");
    let downloaded = fs::read(&final_path).expect("read final file");
    assert_eq!(downloaded, *payload);
}

#[tokio::test]
async fn pause_persists_progress_and_resume_finishes_from_part_file() {
    let payload = Arc::new(make_payload(2 * 1024 * 1024));
    let base = spawn_range_mock(Arc::clone(&payload), 35).await;

    let tmp = tempdir().expect("tempdir");
    let target_dir = tmp.path().join("downloads");
    let store_path = tmp.path().join("transfers.json");

    let auth = Arc::new(AuthService::with_options(
        Arc::new(MemoryCredentialStore::new()),
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let _ = auth
        .import_cookie("BDUSS=MOCK_DL_BDUSS")
        .await
        .expect("import cookie");

    let config = DownloadConfig {
        threads_per_task: 2,
        max_concurrent_tasks: 2,
        auto_resume_on_restart: true,
        ..Default::default()
    };
    let manager = DownloadManager::new(Arc::clone(&auth), store_path.clone(), config.clone());

    let entry = FileEntry {
        fs_id: FsId::new(9002),
        name: "resume.bin".to_owned(),
        path: RemotePath::try_new("/resume.bin").expect("valid path"),
        is_dir: false,
        category: FileCategory::Other,
        size_bytes: payload.len() as u64,
        modified_at: 1_700_000_000,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let task_id = manager
        .enqueue(&entry, &target_dir)
        .expect("enqueue download");

    tokio::time::sleep(Duration::from_millis(220)).await;
    manager.pause(task_id);

    let pause_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let (tasks, _) = manager.snapshot();
        let task = tasks.iter().find(|t| t.id == task_id).expect("task exists");
        if task.status == TransferStatus::Paused {
            break;
        }
        assert!(
            tokio::time::Instant::now() < pause_deadline,
            "pause timed out: {:?}",
            task
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    assert!(store_path.exists(), "transfers.json must be persisted");
    assert!(
        target_dir.join("resume.bin.pandesk.part").exists(),
        "part file must remain after pause"
    );

    // 模拟重启恢复：使用相同 transfers.json 新建 DownloadManager，手动恢复并等待完成。
    drop(manager);
    let restarted = DownloadManager::new(auth, store_path, config);
    restarted.resume(task_id);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let (tasks, _) = restarted.snapshot();
        let task = tasks.iter().find(|t| t.id == task_id).expect("task exists");
        if task.status == TransferStatus::Completed {
            break;
        }
        if task.status == TransferStatus::Failed {
            panic!("resume failed unexpectedly: {:?}", task.error_message);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "resume timed out: {:?}",
            task
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    let downloaded = fs::read(target_dir.join("resume.bin")).expect("read resumed file");
    assert_eq!(downloaded, *payload);
}

#[tokio::test]
async fn folder_download_preserves_nested_directory_structure() {
    let payload_a = Arc::new(make_payload(64 * 1024));
    let payload_b = Arc::new(make_payload(128 * 1024 + 17));
    let data_a = Arc::clone(&payload_a);
    let data_b = Arc::clone(&payload_b);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock port");
    let addr = listener.local_addr().expect("local addr");
    let base = format!("http://{addr}");
    let base_srv = base.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let url_base = base_srv.clone();
            let a = Arc::clone(&data_a);
            let b = Arc::clone(&data_b);
            tokio::spawn(async move {
                let mut buf = [0_u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                if first_line.contains("/rest/2.0/membership/user/info") {
                    let body =
                        br#"{"errno":0,"user_info":{"uk":50002,"username":"folduser","is_svip":1}}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                } else if first_line.contains("/api/quota") {
                    let body = br#"{"errno":0,"total":100000,"used":1000}"#;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                } else if first_line.contains("/rest/2.0/xpan/multimedia")
                    && first_line.contains("method=listall")
                {
                    let body = format!(
                        r#"{{"errno":0,"has_more":0,"cursor":3,"list":[
                            {{"fs_id":1,"path":"/course/sub","size":0,"isdir":1,"server_mtime":1700000001}},
                            {{"fs_id":2,"path":"/course/a.txt","size":{},"isdir":0,"server_mtime":1700000002}},
                            {{"fs_id":3,"path":"/course/sub/b.bin","size":{},"isdir":0,"server_mtime":1700000003}}
                        ]}}"#,
                        a.len(),
                        b.len()
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                } else if first_line.contains("/rest/2.0/pcs/file") {
                    let target = if req.contains("a.txt") {
                        "a.txt"
                    } else {
                        "b.bin"
                    };
                    let body = format!(
                        r#"{{"errno":0,"urls":[{{"url":"{url_base}/dl/{target}","encrypt":0}}]}}"#
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                } else if first_line.contains("/dl/a.txt") || first_line.contains("/dl/b.bin") {
                    let data = if first_line.contains("/dl/a.txt") {
                        &a
                    } else {
                        &b
                    };
                    let total = data.len();
                    let (start, end, status) = match parse_range_header(&req, total) {
                        Some((s, e)) => {
                            if e - s + 1 > 2 * 1024 * 1024 {
                                let _ = stream
                                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 14\r\nConnection: close\r\n\r\nrange too big!")
                                    .await;
                                return;
                            }
                            (s, e, "206 Partial Content")
                        }
                        None => (0, total.saturating_sub(1), "200 OK"),
                    };
                    let slice = &data[start..=end];
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(slice).await;
                } else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        }
    });

    let tmp = tempdir().expect("tempdir");
    let target_dir = tmp.path().join("downloads");
    let store_path = tmp.path().join("transfers.json");
    let auth = Arc::new(AuthService::with_options(
        Arc::new(MemoryCredentialStore::new()),
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let _ = auth
        .import_cookie("BDUSS=MOCK_FOLDER_BDUSS")
        .await
        .expect("import cookie");

    let manager = DownloadManager::new(auth, store_path, DownloadConfig::default());
    let folder = FileEntry {
        fs_id: FsId::new(9010),
        name: "course".to_owned(),
        path: RemotePath::try_new("/course").expect("valid path"),
        is_dir: true,
        category: FileCategory::Folder,
        size_bytes: 0,
        modified_at: 1_700_000_000,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let queued = manager
        .enqueue_folder(&folder, &target_dir)
        .await
        .expect("enqueue folder");
    assert_eq!(queued, 2);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (tasks, _) = manager.snapshot();
        assert!(
            tasks.iter().all(|t| t.status != TransferStatus::Failed),
            "folder child download failed: {:?}",
            tasks
        );
        if tasks.iter().all(|t| t.status == TransferStatus::Completed) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "folder download timed out"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    assert_eq!(
        fs::read(target_dir.join("course").join("a.txt")).expect("read a.txt"),
        *payload_a
    );
    assert_eq!(
        fs::read(target_dir.join("course").join("sub").join("b.bin")).expect("read b.bin"),
        *payload_b
    );
}
