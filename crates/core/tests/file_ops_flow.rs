//! 文件管理写操作（新建/重命名/移动/复制/删除）与自动会话预热集成测试。

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::CoreError;
use pandesk_core::DELETE_CHUNK_SIZE;
use pandesk_core::DeletePhase;
use pandesk_core::FolderIndexStore;
use pandesk_core::FolderSizeSummary;
use pandesk_core::FsId;
use pandesk_core::IndexedFolderEntry;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use serde_json::Value;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct CapturedRequest {
    first_line: String,
    cookie: String,
    body: String,
}

async fn spawn_capture_server<F>(handler: F) -> (String, Arc<Mutex<Vec<CapturedRequest>>>)
where
    F: Fn(&CapturedRequest) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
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
                let mut buf = [0_u8; 4096];
                loop {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw);
                    if let Some(head_end) = text.find("\r\n\r\n") {
                        let header_part = &text[..head_end];
                        let content_len = header_part
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if raw.len() >= head_end + 4 + content_len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let (head, body) = text
                    .split_once("\r\n\r\n")
                    .map_or((text.as_str(), ""), |(h, b)| (h, b));
                let first_line = head.lines().next().unwrap_or("").to_owned();
                let cookie = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("cookie")
                            .then(|| v.trim().to_owned())
                    })
                    .unwrap_or_default();
                let req = CapturedRequest {
                    first_line,
                    cookie,
                    body: body.to_owned(),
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

fn form_field(body: &str, key: &str) -> Option<String> {
    for pair in body.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn query_field(first_line: &str, key: &str) -> Option<String> {
    let target = first_line.split_whitespace().nth(1)?;
    let (_, query) = target.split_once('?')?;
    form_field(query, key)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn setup_logged_in_service(base: &str) -> AuthService {
    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=TEST_BDUSS_VAL; STOKEN=TEST_PAN_STOKEN")
        .await
        .expect("login mock account");
    service
}

#[tokio::test]
async fn create_folder_warms_session_and_posts_valid_form() {
    let (base, captured) = spawn_capture_server(|req| {
        if req.first_line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20001,"username":"tester","is_svip":0},"total":1024,"used":10}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/disk/home") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/; HttpOnly\r\nContent-Type: text/html\r\n".to_owned(),
                b"<html></html>".to_vec(),
            )
        } else if req.first_line.contains("/api/loginStatus") {
            let body = r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDSTOKEN"}}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/api/create") {
            let body = r#"{"errno":0,"fs_id":8888,"path":"/docs/新建资料","mtime":1700000200}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else {
            ("404 Not Found".to_owned(), String::new(), Vec::new())
        }
    })
    .await;

    let service = setup_logged_in_service(&base).await;
    let parent = RemotePath::try_new("/docs").expect("parent path");
    let created = service
        .create_active_folder(&parent, "新建资料")
        .await
        .expect("create folder");
    assert_eq!(created.fs_id.get(), 8888);
    assert!(created.is_dir);
    assert_eq!(created.path.as_str(), "/docs/新建资料");

    let reqs = captured.lock().expect("lock captured");
    let create_req = reqs
        .iter()
        .find(|r| r.first_line.starts_with("POST /api/create"))
        .expect("POST /api/create captured");
    assert!(create_req.first_line.contains("bdstoken=MOCK_BDSTOKEN"));
    assert!(create_req.cookie.contains("BDUSS=TEST_BDUSS_VAL"));
    assert!(create_req.cookie.contains("PANPSC=MOCK_PANPSC"));
    assert_eq!(form_field(&create_req.body, "isdir").as_deref(), Some("1"));
    assert_eq!(
        form_field(&create_req.body, "path").as_deref(),
        Some("/docs/新建资料")
    );
}

#[tokio::test]
async fn rename_move_copy_delete_and_error_mapping() {
    let (base, captured) = spawn_capture_server(|req| {
        if req.first_line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20002,"username":"ops","is_svip":0},"total":1024,"used":10}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/disk/home") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n".to_owned(),
                b"<html></html>".to_vec(),
            )
        } else if req.first_line.contains("/api/loginStatus") {
            let body = r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("opera=rename") {
            if req.body.contains("conflict.txt") {
                let body = r#"{"errno":12,"info":[{"path":"/docs/a.txt","errno":-8}]}"#;
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
            } else {
                let body = r#"{"errno":0,"info":[{"path":"/docs/a.txt","errno":0}]}"#;
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
            }
        } else if req.first_line.contains("opera=move")
            || req.first_line.contains("opera=copy")
            || req.first_line.contains("opera=delete")
        {
            let body = r#"{"errno":0,"info":[]}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else {
            ("404 Not Found".to_owned(), String::new(), Vec::new())
        }
    })
    .await;

    let service = setup_logged_in_service(&base).await;
    let src = RemotePath::try_new("/docs/a.txt").expect("src path");
    let renamed = service
        .rename_active_entry(&src, "b.txt")
        .await
        .expect("rename ok");
    assert_eq!(renamed.as_str(), "/docs/b.txt");

    let conflict_err = service
        .rename_active_entry(&src, "conflict.txt")
        .await
        .expect_err("conflict should fail");
    assert!(conflict_err.to_string().contains("已存在同名"));

    // 禁止将目录移动到自身或子目录。
    let folder = RemotePath::try_new("/work").expect("work folder");
    let child = RemotePath::try_new("/work/sub").expect("work sub");
    let self_move_err = service
        .move_active_entries(std::slice::from_ref(&folder), &child)
        .await
        .expect_err("move into child must fail");
    assert!(self_move_err.to_string().contains("自身或其子目录"));

    // 合法移动与复制。
    let archive = RemotePath::try_new("/archive").expect("archive dir");
    service
        .move_active_entries(std::slice::from_ref(&renamed), &archive)
        .await
        .expect("move ok");
    service
        .copy_active_entries(std::slice::from_ref(&src), &archive)
        .await
        .expect("copy ok");

    // 禁止删除根目录。
    let root_del = service.delete_active_entries(&[RemotePath::root()]).await;
    assert!(root_del.is_err());

    // 合法删除并联动校验本地索引失效。
    let old_file = RemotePath::try_new("/docs/old.txt").expect("old file");
    service
        .delete_active_entries(std::slice::from_ref(&old_file))
        .await
        .expect("delete ok");

    let reqs = captured.lock().expect("lock captured");
    let move_req = reqs
        .iter()
        .find(|r| r.first_line.contains("opera=move"))
        .expect("move captured");
    let move_list: Value =
        serde_json::from_str(&form_field(&move_req.body, "filelist").expect("move filelist"))
            .expect("parse move json");
    assert_eq!(move_list[0]["dest"], "/archive");
    assert_eq!(move_list[0]["ondup"], "fail");

    let del_req = reqs
        .iter()
        .find(|r| r.first_line.contains("opera=delete"))
        .expect("delete captured");
    let del_list: Value =
        serde_json::from_str(&form_field(&del_req.body, "filelist").expect("delete filelist"))
            .expect("parse delete json");
    assert_eq!(del_list[0], "/docs/old.txt");

    let dir = tempdir().expect("tempdir");
    let idx_store = FolderIndexStore::new(dir.path().to_path_buf());
    let acc = AccountId::try_new("20002").expect("acc");
    let _ = idx_store
        .upsert_entries(
            &acc,
            &[
                IndexedFolderEntry {
                    fs_id: FsId::new(1),
                    path: RemotePath::try_new("/docs").expect("docs"),
                    modified_at: 1,
                    summary: FolderSizeSummary {
                        total_bytes: 500,
                        file_count: 2,
                        dir_count: 0,
                        truncated: false,
                    },
                    indexed_at: 1,
                },
                IndexedFolderEntry {
                    fs_id: FsId::new(2),
                    path: RemotePath::try_new("/keep").expect("keep"),
                    modified_at: 1,
                    summary: FolderSizeSummary {
                        total_bytes: 800,
                        file_count: 1,
                        dir_count: 0,
                        truncated: false,
                    },
                    indexed_at: 1,
                },
            ],
        )
        .expect("upsert idx");
    let stats = idx_store
        .invalidate_affected_paths(&acc, std::slice::from_ref(&old_file))
        .expect("invalidate idx");
    assert_eq!(stats.entry_count, 1);
    assert_eq!(idx_store.load_account(&acc)[0].path.as_str(), "/keep");
}

#[tokio::test]
async fn large_folder_delete_errno_132_falls_back_to_chunked_bottom_up_delete() {
    let leaf_count = DELETE_CHUNK_SIZE + 25;
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let delete_calls_srv = Arc::clone(&delete_calls);
    let (base, captured) = spawn_capture_server(move |req| {
        if req.first_line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20003,"username":"chunk","is_svip":0},"total":1024,"used":10}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/disk/home") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n".to_owned(),
                b"<html></html>".to_vec(),
            )
        } else if req.first_line.contains("/api/loginStatus") {
            let body = r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/rest/2.0/xpan/file") {
            let dir = query_field(&req.first_line, "dir").unwrap_or_default();
            let list = match dir.as_str() {
                "/big_dir" => serde_json::json!([
                    { "fs_id": 10, "server_filename": "sub", "path": "/big_dir/sub", "isdir": 1, "size": 0, "server_mtime": 1 },
                    { "fs_id": 11, "server_filename": "root.txt", "path": "/big_dir/root.txt", "isdir": 0, "size": 10, "server_mtime": 1 }
                ]),
                "/big_dir/sub" => serde_json::json!([
                    { "fs_id": 12, "server_filename": "deep", "path": "/big_dir/sub/deep", "isdir": 1, "size": 0, "server_mtime": 1 }
                ]),
                "/big_dir/sub/deep" => {
                    let entries: Vec<Value> = (0..leaf_count)
                        .map(|i| {
                            serde_json::json!({
                                "fs_id": 1000 + i as u64,
                                "server_filename": format!("f{i:03}.bin"),
                                "path": format!("/big_dir/sub/deep/f{i:03}.bin"),
                                "isdir": 0,
                                "size": 128,
                                "server_mtime": 1
                            })
                        })
                        .collect();
                    Value::Array(entries)
                }
                _ => Value::Null,
            };
            if list.is_null() {
                let body = r#"{"errno":-9}"#;
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
            } else {
                let body = serde_json::json!({ "errno": 0, "list": list }).to_string();
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.into_bytes())
            }
        } else if req.first_line.contains("opera=delete") {
            let call_idx = delete_calls_srv.fetch_add(1, Ordering::SeqCst);
            let filelist_raw = form_field(&req.body, "filelist").unwrap_or_default();
            let parsed: Vec<String> = serde_json::from_str(&filelist_raw).unwrap_or_default();
            if call_idx == 0 {
                // 首次整删大文件夹触发 errno=132。
                assert_eq!(parsed, vec!["/big_dir"]);
                (
                    "200 OK".to_owned(),
                    "Content-Type: application/json\r\n".to_owned(),
                    br#"{"errno":132,"verify_scene":2}"#.to_vec(),
                )
            } else {
                assert!(parsed.len() <= DELETE_CHUNK_SIZE);
                (
                    "200 OK".to_owned(),
                    "Content-Type: application/json\r\n".to_owned(),
                    br#"{"errno":0,"info":[]}"#.to_vec(),
                )
            }
        } else {
            ("404 Not Found".to_owned(), String::new(), Vec::new())
        }
    })
    .await;

    let service = setup_logged_in_service(&base).await;
    let big_dir = RemotePath::try_new("/big_dir").expect("big dir");
    let mut phases = Vec::new();
    let mut last_deleted = 0_usize;
    service
        .delete_active_entries_with_progress(std::slice::from_ref(&big_dir), |progress| {
            phases.push(progress.phase);
            last_deleted = progress.deleted_items;
        })
        .await
        .expect("chunked delete should succeed");

    // 叶子文件 126 个（2 批）+ 顶层空壳目录 1 个（子目录仅 2 个 ≤ 100，随顶层一并删除）= 127 项，3 批分块 + 1 次初始尝试 = 4 次调用。
    assert_eq!(delete_calls.load(Ordering::SeqCst), 4);
    assert_eq!(last_deleted, leaf_count + 1 + 1);
    assert_eq!(phases.first(), Some(&DeletePhase::Scanning));
    assert_eq!(phases.last(), Some(&DeletePhase::Deleting));

    let reqs = captured.lock().expect("lock captured");
    let delete_batches: Vec<Vec<String>> = reqs
        .iter()
        .filter(|r| r.first_line.contains("opera=delete"))
        .map(|r| {
            let raw = form_field(&r.body, "filelist").expect("filelist");
            serde_json::from_str(&raw).expect("parse filelist")
        })
        .collect();
    assert_eq!(delete_batches.len(), 4);
    // 第 1、2 批全为叶子文件（共 126 个：100 + 26）。
    assert_eq!(delete_batches[1].len(), DELETE_CHUNK_SIZE);
    assert_eq!(delete_batches[2].len(), 26);
    // 最后 1 批才删已清空的顶层目录 /big_dir。
    assert_eq!(delete_batches[3], vec!["/big_dir"]);
}

#[tokio::test]
async fn single_file_errno_132_returns_risk_control_without_chunk_retry() {
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let delete_calls_srv = Arc::clone(&delete_calls);
    let (base, _captured) = spawn_capture_server(move |req| {
        if req.first_line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20004,"username":"single","is_svip":0},"total":1024,"used":10}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/disk/home") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n".to_owned(),
                b"<html></html>".to_vec(),
            )
        } else if req.first_line.contains("/api/loginStatus") {
            let body = r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/rest/2.0/xpan/file") {
            // 普通文件不是目录，list 返回 -9。
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), br#"{"errno":-9}"#.to_vec())
        } else if req.first_line.contains("opera=delete") {
            delete_calls_srv.fetch_add(1, Ordering::SeqCst);
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                br#"{"errno":132}"#.to_vec(),
            )
        } else {
            ("404 Not Found".to_owned(), String::new(), Vec::new())
        }
    })
    .await;

    let service = setup_logged_in_service(&base).await;
    let single = RemotePath::try_new("/test.iso").expect("single file");
    let err = service
        .delete_active_entries(std::slice::from_ref(&single))
        .await
        .expect_err("single file 132 must report risk control");
    assert!(matches!(err, CoreError::RiskControl(_)));
    assert!(err.to_string().contains("errno=132"));
    assert_eq!(delete_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn chunked_delete_stops_immediately_when_account_still_returns_132() {
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let delete_calls_srv = Arc::clone(&delete_calls);
    let (base, _captured) = spawn_capture_server(move |req| {
        if req.first_line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20005,"username":"stop","is_svip":0},"total":1024,"used":10}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/disk/home") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n".to_owned(),
                b"<html></html>".to_vec(),
            )
        } else if req.first_line.contains("/api/loginStatus") {
            let body = r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#;
            ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.as_bytes().to_vec())
        } else if req.first_line.contains("/rest/2.0/xpan/file") {
            let dir = query_field(&req.first_line, "dir").unwrap_or_default();
            if dir == "/huge" {
                let entries: Vec<Value> = (0..(DELETE_CHUNK_SIZE + 5))
                    .map(|i| {
                        serde_json::json!({
                            "fs_id": 2000 + i as u64,
                            "server_filename": format!("a{i:03}.txt"),
                            "path": format!("/huge/a{i:03}.txt"),
                            "isdir": 0,
                            "size": 10,
                            "server_mtime": 1
                        })
                    })
                    .collect();
                let body = serde_json::json!({ "errno": 0, "list": entries }).to_string();
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), body.into_bytes())
            } else {
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), br#"{"errno":-9}"#.to_vec())
            }
        } else if req.first_line.contains("opera=delete") {
            let idx = delete_calls_srv.fetch_add(1, Ordering::SeqCst);
            if idx == 1 {
                // 第 1 个分块批次成功（100 个文件），第 2 批再次命中 132 立刻停止。
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), br#"{"errno":0,"info":[]}"#.to_vec())
            } else {
                ("200 OK".to_owned(), "Content-Type: application/json\r\n".to_owned(), br#"{"errno":132}"#.to_vec())
            }
        } else {
            ("404 Not Found".to_owned(), String::new(), Vec::new())
        }
    })
    .await;

    let service = setup_logged_in_service(&base).await;
    let huge = RemotePath::try_new("/huge").expect("huge dir");
    let err = service
        .delete_active_entries(std::slice::from_ref(&huge))
        .await
        .expect_err("mid-chunk 132 must stop immediately");
    assert!(matches!(err, CoreError::RiskControl(_)));
    assert!(err.to_string().contains("100 项"));
    assert!(err.to_string().contains("errno=132"));
    assert_eq!(delete_calls.load(Ordering::SeqCst), 3);
}
