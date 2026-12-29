//! 百度网盘离线下载协议 Mock HTTP 集成测试。

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::CloudDownloadStatus;
use pandesk_core::CoreError;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use serde_json::Value;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct CapturedRequest {
    first_line: String,
    body: String,
}

async fn spawn_mock_server<F>(handler: F) -> (String, Arc<Mutex<Vec<CapturedRequest>>>)
where
    F: Fn(&CapturedRequest) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_ref = Arc::clone(&captured);
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let captured_ref = Arc::clone(&captured_ref);
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let n = match stream.read(&mut chunk).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let head_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len = head_str
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = match stream.read(&mut chunk).await {
                        Ok(n) if n > 0 => n,
                        _ => break,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                }
                let first_line = head_str.lines().next().unwrap_or_default().to_owned();
                let body = String::from_utf8_lossy(&buf[header_end..]).into_owned();
                let req = CapturedRequest { first_line, body };
                captured_ref.lock().expect("lock").push(req.clone());
                let (status, headers, resp_body) = handler(&req);
                let raw = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(raw.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    (format!("http://{addr}"), captured)
}

fn json_ok(val: Value) -> (String, String, Vec<u8>) {
    (
        "200 OK".to_owned(),
        "Content-Type: application/json\r\n".to_owned(),
        val.to_string().into_bytes(),
    )
}

fn common_auth_response(req: &CapturedRequest) -> Option<(String, String, Vec<u8>)> {
    if req
        .first_line
        .starts_with("GET /rest/2.0/membership/user/info")
    {
        return Some(json_ok(json!({
            "error_code": 0,
            "user_info": {
                "uk": 888001,
                "username": "cloud_dl_tester",
                "is_svip": 1
            }
        })));
    }
    if req.first_line.starts_with("GET /disk/home") {
        return Some((
            "200 OK".to_owned(),
            "Set-Cookie: PANPSC=mock_panpsc; Path=/; Domain=.pan.baidu.com\r\nContent-Type: text/html\r\n".to_owned(),
            b"<html></html>".to_vec(),
        ));
    }
    if req.first_line.starts_with("GET /api/loginStatus") {
        return Some(json_ok(json!({
            "errno": 0,
            "login_info": { "bdstoken": "mock_bds_token" }
        })));
    }
    if req.first_line.starts_with("GET /api/quota") {
        return Some(json_ok(json!({
            "errno": 0,
            "total": 1000000000u64,
            "used": 100000u64
        })));
    }
    None
}

async fn login_mock_service(base: &str) -> AuthService {
    let store = Arc::new(MemoryCredentialStore::default());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(base),
        None,
        false,
        Duration::from_millis(20),
    );
    service
        .import_cookie("BDUSS=MOCK_BDUSS_VALUE; STOKEN=MOCK_STOKEN_VALUE")
        .await
        .expect("mock login");
    service
}

#[tokio::test]
async fn cloud_dl_add_magnet_list_cancel_delete_and_clear_flow() {
    let (base, captured) = spawn_mock_server(|req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.starts_with("POST /rest/2.0/services/cloud_dl")
            && req.body.contains("method=query_magnetinfo")
        {
            return json_ok(json!({
                "error_code": 0,
                "magnet_info": [
                    { "file_name": "a.mkv", "size": 1024 },
                    { "file_name": "b.srt", "size": 128 }
                ]
            }));
        }
        if req.first_line.contains("method=add_task") {
            return json_ok(json!({
                "errno": 0,
                "task_id": 90001,
                "rapid_download": 1
            }));
        }
        if req.first_line.contains("method=list_task") {
            return json_ok(json!({
                "errno": 0,
                "task_info": [
                    {
                        "task_id": "90001",
                        "status": "1",
                        "file_size": "1048576",
                        "finished_size": "524288",
                        "create_time": "1735400000",
                        "save_path": "/离线下载",
                        "source_url": "magnet:?xt=urn:btih:0000000000000000000000000000000000000000",
                        "task_name": "demo_bundle"
                    },
                    {
                        "task_id": "90000",
                        "status": "0",
                        "file_size": "2048",
                        "finished_size": "2048",
                        "create_time": "1735300000",
                        "save_path": "/",
                        "source_url": "https://example.com/done.zip",
                        "task_name": "done.zip"
                    }
                ]
            }));
        }
        if req.first_line.contains("method=cancel_task")
            || req.first_line.contains("method=delete_task")
        {
            return json_ok(json!({ "errno": 0 }));
        }
        if req.first_line.contains("method=clear_task") {
            return json_ok(json!({ "errno": 0, "total": 2 }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base).await;
    let save_dir = RemotePath::try_new("/离线下载").expect("valid save path");
    let added = service
        .add_active_cloud_dl_task(
            "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            &save_dir,
        )
        .await
        .expect("add magnet task");
    assert_eq!(added.task_id, "90001");
    assert!(added.rapid_download);

    let tasks = service
        .list_active_cloud_dl_tasks()
        .await
        .expect("list cloud dl tasks");
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].task_id, "90001");
    assert_eq!(tasks[0].status, CloudDownloadStatus::Downloading);
    assert!((tasks[0].progress_ratio() - 0.5).abs() < 1e-4);
    assert_eq!(tasks[1].status, CloudDownloadStatus::Completed);

    service
        .cancel_active_cloud_dl_task("90001")
        .await
        .expect("cancel task");
    service
        .delete_active_cloud_dl_task("90000")
        .await
        .expect("delete task");
    let cleared = service
        .clear_active_cloud_dl_tasks()
        .await
        .expect("clear tasks");
    assert_eq!(cleared, 2);

    let reqs = captured.lock().expect("reqs");
    let add_req = reqs
        .iter()
        .find(|r| r.first_line.contains("method=add_task"))
        .expect("add_task captured");
    assert!(add_req.first_line.contains("selected_idx=1%2C2"));
    assert!(
        add_req
            .first_line
            .contains("0000000000000000000000000000000000000000")
    );
}

#[tokio::test]
async fn cloud_dl_maps_quota_and_invalid_link_errors() {
    let (base, _) = spawn_mock_server(|req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.contains("method=add_task") {
            return json_ok(json!({
                "error_code": 36017,
                "error_msg": "insufficient space"
            }));
        }
        json_ok(json!({ "errno": 0 }))
    })
    .await;

    let service = login_mock_service(&base).await;
    let err = service
        .add_active_cloud_dl_task("https://example.com/huge.iso", &RemotePath::root())
        .await
        .expect_err("must surface space error");
    assert!(matches!(err, CoreError::InvalidInput(_)));
    assert!(err.to_string().contains("空间不足"));

    let bad_scheme = service
        .add_active_cloud_dl_task("javascript:alert(1)", &RemotePath::root())
        .await
        .expect_err("must reject unsupported scheme");
    assert!(matches!(bad_scheme, CoreError::InvalidInput(_)));
}
