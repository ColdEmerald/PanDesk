//! 回收站协议（列表查询、批量还原、彻底删除与清空）端到端 Mock 集成测试。

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::FsId;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::validate_proxy_url;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

async fn spawn_recycle_mock_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock recycle server");
    let addr = listener.local_addr().expect("mock addr");
    let base = format!("http://{addr}");
    let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_for_srv = Arc::clone(&calls);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let calls_clone = Arc::clone(&calls_for_srv);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                while let Ok(n) = socket.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..head_end]);
                        let content_len = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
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
                let first_line = text.lines().next().unwrap_or("").to_owned();
                calls_clone.lock().expect("lock calls").push(text.clone());

                let (headers, body) = if first_line.contains("/rest/2.0/membership/user/info") {
                    (
                        "Content-Type: application/json\r\n",
                        r#"{"errno":0,"user_info":{"uk":50001,"username":"recycle_user","is_svip":1},"total":1073741824,"used":0}"#,
                    )
                } else if first_line.contains("/disk/home") {
                    (
                        "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n",
                        "<html></html>",
                    )
                } else if first_line.contains("/api/loginStatus") {
                    (
                        "Content-Type: application/json\r\n",
                        r#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS_TOKEN"}}"#,
                    )
                } else if first_line.contains("/api/recycle/list") {
                    (
                        "Content-Type: application/json\r\n",
                        r#"{"errno":0,"list":[{"fs_id":101,"server_filename":"旧方案.docx","path":"/文档/旧方案.docx","isdir":0,"size":4096,"category":4,"server_mtime":1700000200,"leftTime":691200},{"fs_id":102,"server_filename":"废弃目录","path":"/废弃目录","isdir":1,"size":0,"category":6,"server_mtime":1700000100,"leftTime":86400}]}"#,
                    )
                } else if first_line.contains("/api/recycle/restore")
                    || first_line.contains("/api/recycle/delete")
                    || first_line.contains("/api/recycle/clear")
                {
                    ("Content-Type: application/json\r\n", r#"{"errno":0}"#)
                } else {
                    ("Content-Type: application/json\r\n", r#"{"errno":-1}"#)
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    (base, calls)
}

#[tokio::test]
async fn recycle_list_restore_delete_and_clear_end_to_end() {
    let (base, calls) = spawn_recycle_mock_server().await;
    let store = Arc::new(MemoryCredentialStore::default());
    let auth = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(50),
    );
    let _ = auth
        .import_cookie("BDUSS=RECYCLE_BDUSS; STOKEN=RECYCLE_STOKEN")
        .await
        .expect("login");

    let page = auth.list_active_recycle_bin(1).await.expect("list recycle");
    assert_eq!(page.page, 1);
    assert!(!page.has_more);
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.entries[0].name, "旧方案.docx");
    assert_eq!(page.entries[0].left_time_label(), "剩余 8 天");
    assert!(page.entries[1].is_dir);
    assert_eq!(page.entries[1].left_time_label(), "剩余 1 天");

    auth.restore_active_recycle_entries(&[FsId::new(101)])
        .await
        .expect("restore");
    auth.delete_active_recycle_entries(&[FsId::new(102)])
        .await
        .expect("delete");
    auth.clear_active_recycle_bin().await.expect("clear");

    let recorded = calls.lock().expect("lock calls");
    assert!(
        recorded
            .iter()
            .any(|req| req.contains("/api/recycle/restore")
                && req.contains("bdstoken=MOCK_BDS_TOKEN")
                && req.contains("101"))
    );
    assert!(
        recorded
            .iter()
            .any(|req| req.contains("/api/recycle/delete") && req.contains("102"))
    );
    assert!(
        recorded
            .iter()
            .any(|req| req.contains("/api/recycle/clear"))
    );
}

#[test]
fn validate_proxy_url_accepts_http_https_and_rejects_invalid() {
    assert_eq!(
        validate_proxy_url("  http://127.0.0.1:7890  ").expect("valid http"),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        validate_proxy_url("https://proxy.example.com:8443").expect("valid https"),
        "https://proxy.example.com:8443"
    );
    assert!(validate_proxy_url("").is_err());
    assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_err());
    assert!(validate_proxy_url("127.0.0.1:7890").is_err());
}
