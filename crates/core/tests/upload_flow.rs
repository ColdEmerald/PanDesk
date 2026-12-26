//! 上传引擎（秒传、多分片 `superfile2`、断点续传、安全取消与文件夹上传）集成测试。

use std::fs;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::PersistedUploadRecord;
use pandesk_core::RemotePath;
use pandesk_core::TaskId;
use pandesk_core::TransferDirection;
use pandesk_core::TransferStatus;
use pandesk_core::TransferTask;
use pandesk_core::UploadConfig;
use pandesk_core::UploadManager;
use pandesk_core::UploadQueueStore;
use pandesk_core::compute_upload_hashes;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct CapturedReq {
    first_line: String,
    body_bytes: Vec<u8>,
}

impl CapturedReq {
    fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body_bytes).into_owned()
    }
}

async fn spawn_upload_mock_server<F>(handler: F) -> (String, Arc<Mutex<Vec<CapturedReq>>>)
where
    F: Fn(&CapturedReq) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind upload mock server");
    let addr = listener.local_addr().expect("mock addr");
    let handler = Arc::new(handler);
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_bg = Arc::clone(&captured);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            let captured_bg = Arc::clone(&captured_bg);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 8192];
                let head_end;
                loop {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        head_end = pos;
                        break;
                    }
                }
                let header_text = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let content_len = header_text
                    .lines()
                    .find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let total_needed = head_end + 4 + content_len;
                while raw.len() < total_needed {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
                let first_line = header_text.lines().next().unwrap_or("").to_owned();
                let body_bytes = if raw.len() >= head_end + 4 {
                    raw[head_end + 4..raw.len().min(total_needed)].to_vec()
                } else {
                    Vec::new()
                };
                let req = CapturedReq {
                    first_line,
                    body_bytes,
                };
                captured_bg.lock().expect("lock captured").push(req.clone());
                let (status, extra_headers, resp_body) = handler(&req);
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    (format!("http://{addr}"), captured)
}

async fn setup_auth_service(base: &str) -> (Arc<AuthService>, AccountId) {
    let store = Arc::new(MemoryCredentialStore::new());
    let service = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let snap = service
        .import_cookie("BDUSS=TEST_BDUSS; STOKEN=TEST_STOKEN")
        .await
        .expect("import mock cookie");
    let acc_id = snap.accounts[0].id.clone();
    (service, acc_id)
}

async fn wait_for_completed(manager: &UploadManager, task_id: TaskId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (tasks, _) = manager.snapshot();
        if let Some(t) = tasks.iter().find(|t| t.id == task_id) {
            match t.status {
                TransferStatus::Completed => return,
                TransferStatus::Failed => {
                    panic!("upload failed unexpectedly: {:?}", t.error_message)
                }
                _ => {}
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for upload completion"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn json_ok(body: &str) -> (String, String, Vec<u8>) {
    (
        "200 OK".to_owned(),
        "Content-Type: application/json\r\n".to_owned(),
        body.as_bytes().to_vec(),
    )
}

fn common_mock_response(req: &CapturedReq) -> Option<(String, String, Vec<u8>)> {
    if req.first_line.contains("/rest/2.0/membership/user/info") {
        return Some(json_ok(
            r#"{"errno":0,"user_info":{"uk":30001,"username":"uploader","is_svip":1},"total":10000,"used":10}"#,
        ));
    }
    if req.first_line.contains("/disk/home") {
        return Some((
            "200 OK".to_owned(),
            "Set-Cookie: PANPSC=MOCK_PAN; Path=/\r\nContent-Type: text/html\r\n".to_owned(),
            b"<html></html>".to_vec(),
        ));
    }
    if req.first_line.contains("/api/loginStatus") {
        return Some(json_ok(
            r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#,
        ));
    }
    None
}

#[tokio::test]
async fn rapid_upload_completes_without_chunk_transfer() {
    let (base, captured) = spawn_upload_mock_server(|req| {
        if let Some(resp) = common_mock_response(req) {
            return resp;
        }
        if req.first_line.contains("/api/rapidupload") {
            return json_ok(r#"{"errno":0,"fs_id":101,"path":"/up/hit.bin","mtime":1700000001}"#);
        }
        ("404 Not Found".to_owned(), String::new(), Vec::new())
    })
    .await;

    let dir = tempdir().expect("tempdir");
    let local_file = dir.path().join("hit.bin");
    fs::write(&local_file, vec![0x42_u8; 270 * 1024]).expect("write sample file");

    let (auth, acc_id) = setup_auth_service(&base).await;
    let manager = UploadManager::new(
        auth,
        dir.path().join("uploads.json"),
        UploadConfig::default(),
    );
    let mut completed_rx = manager.subscribe_completed();
    let task_id = manager
        .enqueue_file(
            acc_id,
            &local_file,
            &RemotePath::try_new("/up").expect("remote dir"),
        )
        .expect("enqueue rapid");

    wait_for_completed(&manager, task_id).await;
    let notice = completed_rx.recv().await.expect("completed notice");
    assert!(notice.was_rapid);
    assert_eq!(notice.file_name, "hit.bin");

    let reqs = captured.lock().expect("lock captured");
    assert!(
        reqs.iter()
            .any(|r| r.first_line.contains("/api/rapidupload"))
    );
    assert!(!reqs.iter().any(|r| r.first_line.contains("superfile2")));
}

#[tokio::test]
async fn multichunk_upload_precreate_superfile2_and_create() {
    let chunk_size = 512 * 1024_u64;
    let received_parts = Arc::new(Mutex::new(Vec::<(usize, Vec<u8>)>::new()));
    let received_bg = Arc::clone(&received_parts);

    let (base, captured) = spawn_upload_mock_server(move |req| {
        if let Some(resp) = common_mock_response(req) {
            return resp;
        }
        if req.first_line.contains("/api/rapidupload") {
            return json_ok(r#"{"errno":404}"#);
        }
        if req.first_line.contains("/api/precreate") {
            return json_ok(
                r#"{"errno":0,"return_type":1,"uploadid":"UP_999","block_list":[0,1]}"#,
            );
        }
        if req.first_line.contains("/rest/2.0/pcs/superfile2") {
            let part_seq = if req.first_line.contains("partseq=1") {
                1
            } else {
                0
            };
            if let Some(start) = req.body_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let rest = &req.body_bytes[start + 4..];
                if let Some(end) = rest.windows(4).position(|w| w == b"\r\n--") {
                    received_bg
                        .lock()
                        .expect("lock parts")
                        .push((part_seq, rest[..end].to_vec()));
                }
            }
            return json_ok(&format!(r#"{{"md5":"partmd5_{part_seq}"}}"#));
        }
        if req.first_line.contains("/api/create") {
            return json_ok(r#"{"errno":0,"fs_id":202,"path":"/up/multi.bin","mtime":1700000002}"#);
        }
        ("404 Not Found".to_owned(), String::new(), Vec::new())
    })
    .await;

    let dir = tempdir().expect("tempdir");
    let local_file = dir.path().join("multi.bin");
    let mut payload = vec![0xAA_u8; chunk_size as usize];
    payload.extend(vec![0xBB_u8; 200 * 1024]);
    fs::write(&local_file, &payload).expect("write multi file");

    let (auth, acc_id) = setup_auth_service(&base).await;
    let manager = UploadManager::with_chunk_size(
        auth,
        dir.path().join("uploads.json"),
        UploadConfig::default(),
        chunk_size,
    );
    let task_id = manager
        .enqueue_file(
            acc_id,
            &local_file,
            &RemotePath::try_new("/up").expect("remote dir"),
        )
        .expect("enqueue multi");

    wait_for_completed(&manager, task_id).await;

    let mut parts = received_parts.lock().expect("lock parts").clone();
    parts.sort_by_key(|(seq, _)| *seq);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].1.len(), chunk_size as usize);
    assert_eq!(parts[1].1.len(), 200 * 1024);
    assert!(parts[0].1.iter().all(|&b| b == 0xAA));
    assert!(parts[1].1.iter().all(|&b| b == 0xBB));

    let reqs = captured.lock().expect("lock captured");
    let create_req = reqs
        .iter()
        .find(|r| r.first_line.contains("/api/create"))
        .expect("create req");
    assert!(create_req.body_str().contains("UP_999"));
}

#[tokio::test]
async fn pause_and_resume_skips_completed_parts_and_cancel_keeps_local_file() {
    let chunk_size = 512 * 1024_u64;
    let (base, captured) = spawn_upload_mock_server(|req| {
        if let Some(resp) = common_mock_response(req) {
            return resp;
        }
        if req.first_line.contains("/rest/2.0/pcs/superfile2") {
            let part_seq = if req.first_line.contains("partseq=1") {
                1
            } else {
                0
            };
            return json_ok(&format!(r#"{{"md5":"resumed_{part_seq}"}}"#));
        }
        if req.first_line.contains("/api/create") {
            return json_ok(
                r#"{"errno":0,"fs_id":303,"path":"/up/resume.bin","mtime":1700000003}"#,
            );
        }
        ("404 Not Found".to_owned(), String::new(), Vec::new())
    })
    .await;

    let dir = tempdir().expect("tempdir");
    let local_file = dir.path().join("resume.bin");
    let mut payload = vec![0x11_u8; chunk_size as usize];
    payload.extend(vec![0x22_u8; 100 * 1024]);
    fs::write(&local_file, &payload).expect("write resume file");

    let hashes = compute_upload_hashes(
        &local_file,
        chunk_size,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .expect("compute hashes");
    let (auth, acc_id) = setup_auth_service(&base).await;

    let store_path = dir.path().join("uploads.json");
    let task_id = TaskId::new();
    let store = UploadQueueStore::new(store_path.clone());
    store
        .save(&[PersistedUploadRecord {
            task: TransferTask {
                id: task_id,
                direction: TransferDirection::Upload,
                file_name: "resume.bin".to_owned(),
                remote_path: RemotePath::try_new("/up/resume.bin").expect("remote path"),
                local_path: local_file.to_string_lossy().into_owned(),
                total_bytes: hashes.total_bytes,
                transferred_bytes: chunk_size,
                speed_bps: 0,
                status: TransferStatus::Paused,
                encrypted: false,
                error_message: None,
            },
            account_id: acc_id.clone(),
            upload_id: Some("UP_RESUME".to_owned()),
            chunk_size,
            block_md5s: hashes.block_md5s,
            completed_parts: vec![0],
            created_at_unix: 1_700_000_000,
        }])
        .expect("seed paused upload");

    let manager = UploadManager::with_chunk_size(
        auth,
        store_path,
        UploadConfig {
            enable_rapid_upload: false,
            ..Default::default()
        },
        chunk_size,
    );
    manager.resume(task_id);
    wait_for_completed(&manager, task_id).await;

    let reqs = captured.lock().expect("lock captured");
    assert!(!reqs.iter().any(|r| r.first_line.contains("partseq=0")));
    assert!(reqs.iter().any(|r| r.first_line.contains("partseq=1")));

    // 确认 cancel 绝不删除用户本地源文件。
    manager.cancel(task_id);
    assert!(local_file.exists());
}

#[tokio::test]
async fn folder_upload_preserves_nested_directory_structure() {
    let created_dirs = Arc::new(Mutex::new(Vec::<String>::new()));
    let created_bg = Arc::clone(&created_dirs);

    let (base, captured) = spawn_upload_mock_server(move |req| {
        if let Some(resp) = common_mock_response(req) {
            return resp;
        }
        if req.first_line.contains("/api/create") && req.body_str().contains("isdir=1") {
            created_bg.lock().expect("lock dirs").push(req.body_str());
            return json_ok(r#"{"errno":0,"fs_id":500,"path":"/root/proj","mtime":1700000005}"#);
        }
        if req.first_line.contains("/api/rapidupload") {
            return json_ok(r#"{"errno":404}"#);
        }
        if req.first_line.contains("/api/precreate") {
            return json_ok(r#"{"errno":0,"return_type":1,"uploadid":"UP_DIR","block_list":[0]}"#);
        }
        if req.first_line.contains("/rest/2.0/pcs/superfile2") {
            return json_ok(r#"{"md5":"dir_part_md5"}"#);
        }
        if req.first_line.contains("/api/create") {
            return json_ok(
                r#"{"errno":0,"fs_id":501,"path":"/root/proj/a.txt","mtime":1700000005}"#,
            );
        }
        ("404 Not Found".to_owned(), String::new(), Vec::new())
    })
    .await;

    let dir = tempdir().expect("tempdir");
    let local_proj = dir.path().join("proj");
    fs::create_dir_all(local_proj.join("sub")).expect("create sub dir");
    fs::write(local_proj.join("a.txt"), b"root file").expect("write root file");
    fs::write(local_proj.join("sub").join("b.txt"), b"nested file").expect("write nested file");

    let (auth, acc_id) = setup_auth_service(&base).await;
    let manager = UploadManager::new(
        auth,
        dir.path().join("uploads.json"),
        UploadConfig::default(),
    );
    let enqueued = manager
        .enqueue_folder(
            acc_id,
            &local_proj,
            &RemotePath::try_new("/root").expect("remote root"),
        )
        .await
        .expect("enqueue folder");
    assert_eq!(enqueued, 2);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (tasks, _) = manager.snapshot();
        if tasks.len() == 2 && tasks.iter().all(|t| t.status == TransferStatus::Completed) {
            let paths: Vec<&str> = tasks.iter().map(|t| t.remote_path.as_str()).collect();
            assert!(paths.contains(&"/root/proj/a.txt"));
            assert!(paths.contains(&"/root/proj/sub/b.txt"));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "folder upload timeout"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(created_dirs.lock().expect("lock dirs").len(), 2);
    let reqs = captured.lock().expect("lock captured");
    assert!(
        reqs.iter()
            .filter(|r| r.first_line.contains("superfile2"))
            .count()
            == 2
    );
}
