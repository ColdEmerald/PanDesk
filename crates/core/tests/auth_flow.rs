//! 鉴权状态机、并发竞态与脱敏边界集成测试（本地 Mock HTTP，无真实账号依赖）。

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use pandesk_core::AccountHealth;
use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::CoreError;
use pandesk_core::DownloadConfig;
use pandesk_core::DownloadManager;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::FsId;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::QrPollState;
use pandesk_core::RemotePath;
use pandesk_core::SortField;
use pandesk_core::SortOrder;
use pandesk_core::build_http_client;
use pandesk_core::sanitize_reqwest_error;
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::sync::watch;

async fn spawn_mock_server<F>(handler: F) -> String
where
    F: Fn(String, usize) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let handler = Arc::new(handler);
    let seq = Arc::new(AtomicUsize::new(0));

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            let idx = seq.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("").to_owned();
                let (status, extra_headers, body) = handler(first_line, idx);
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    format!("http://{addr}")
}

#[tokio::test]
async fn cookie_login_upsert_switch_remove_and_redaction() {
    let base = spawn_mock_server(|line, _| {
        if line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":10001,"username":"alice","is_svip":1},"total":2048,"used":512}"#;
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else {
            (
                "404 Not Found".to_owned(),
                "Content-Type: text/plain\r\n".to_owned(),
                b"not found".to_vec(),
            )
        }
    })
    .await;

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );

    let snap = service
        .import_cookie(
            "BDUSS=SECRET_ALPHA_999; STOKEN=STK_PASSPORT; STOKEN=STK_PAN; PTOKEN=PTK_ALPHA",
        )
        .await
        .expect("import cookie");
    assert_eq!(snap.accounts.len(), 1);
    assert_eq!(snap.accounts[0].display_name, "alice");
    assert!(snap.accounts[0].is_active);
    assert_eq!(snap.accounts[0].health, AccountHealth::Healthy);
    assert_eq!(snap.accounts[0].quota.used_bytes, 512);

    // 脱敏断言：AccountSummary 序列化结果严禁包含任何凭据原文或敏感键。
    let json = serde_json::to_string(&snap.accounts).expect("serialize summary");
    assert!(!json.contains("SECRET_ALPHA_999"));
    assert!(!json.contains("STK_PASSPORT"));
    assert!(!json.contains("STK_PAN"));
    assert!(!json.contains("bduss"));
    assert!(!json.contains("stoken"));

    // 重复导入同一 UID 应 Upsert 而不产生重复记录。
    let snap2 = service
        .import_cookie("BDUSS=SECRET_ALPHA_NEW; STOKEN=STK_PAN")
        .await
        .expect("upsert same uid");
    assert_eq!(snap2.accounts.len(), 1);

    // 移除唯一账号后应清空列表。
    let id = AccountId::try_new("10001").expect("valid id");
    let snap3 = service.remove_account(&id).await.expect("remove account");
    assert!(snap3.accounts.is_empty());
}

#[tokio::test]
async fn qr_flow_transitions_waiting_scanned_confirmed() {
    let poll_step = Arc::new(AtomicUsize::new(0));
    let poll_step_cl = Arc::clone(&poll_step);

    let base = spawn_mock_server(move |line, _| {
        if line.contains("/v2/api/getqrcode") {
            let body = r#"tangram_guid_1({"imgurl":"http://127.0.0.1/v2/api/qrcode?sign=SIGN_XYZ&lp=pc","errno":0})"#;
            (
                "200 OK".to_owned(),
                "Set-Cookie: BAIDUID=BID_TEST; Path=/\r\nContent-Type: text/plain\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else if line.contains("/v2/api/qrcode") {
            let fake_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
            (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                fake_png,
            )
        } else if line.contains("/channel/unicast") {
            let step = poll_step_cl.fetch_add(1, Ordering::SeqCst);
            let body = match step {
                0 => r#"{"errno":0,"channel_v":"{\"status\":0}"}"#,
                1 => r#"{"errno":0,"channel_v":"{\"status\":1}"}"#,
                _ => r#"{"errno":0,"channel_v":"{\"status\":0,\"v\":\"VCODE_OK\"}"}"#,
            };
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else if line.contains("/v3/login/main/qrbdusslogin") {
            (
                "200 OK".to_owned(),
                "Set-Cookie: BDUSS=QR_BDUSS_1; Domain=.baidu.com; Path=/\r\nSet-Cookie: STOKEN=QR_STOKEN_PASSPORT; Domain=.passport.baidu.com; Path=/\r\nSet-Cookie: STOKEN=QR_STOKEN_PAN; Domain=.pan.baidu.com; Path=/\r\nContent-Type: application/json\r\n".to_owned(),
                b"{}".to_vec(),
            )
        } else if line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":20002,"username":"bob","is_vip":1},"total":1024,"used":128}"#;
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else {
            (
                "404 Not Found".to_owned(),
                "Content-Type: text/plain\r\n".to_owned(),
                b"not found".to_vec(),
            )
        }
    })
    .await;

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(10),
    );

    let (qr_client, challenge) = service.start_qr_session().await.expect("start qr");
    assert_eq!(challenge.png_bytes.len(), 10);
    assert_eq!(
        format!("{:?}", challenge.png_bytes),
        "QrImageBytes(10 bytes)"
    );

    let (_gen_tx, gen_rx) = watch::channel(1_u64);
    let mut states = Vec::new();
    let result = service
        .poll_qr_until_done(1, qr_client, challenge, gen_rx, |state| {
            states.push(state);
        })
        .await;

    let snapshot = result.expect("qr login should confirm");
    assert_eq!(snapshot.accounts.len(), 1);
    assert_eq!(snapshot.accounts[0].display_name, "bob");
    assert!(states.contains(&QrPollState::Waiting));
    assert!(states.contains(&QrPollState::Scanned));
    assert!(matches!(
        states.last(),
        Some(QrPollState::Confirmed { display_name }) if display_name == "bob"
    ));
}

#[tokio::test]
async fn rejects_invalid_qr_png_magic() {
    let base = spawn_mock_server(|line, _| {
        if line.contains("/v2/api/getqrcode") {
            let body = r#"cb({"imgurl":"http://127.0.0.1/v2/api/qrcode?sign=SIGN_BAD&lp=pc"})"#;
            (
                "200 OK".to_owned(),
                "Content-Type: text/plain\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else {
            (
                "200 OK".to_owned(),
                "Content-Type: text/html\r\n".to_owned(),
                b"<html>not a png</html>".to_vec(),
            )
        }
    })
    .await;

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    assert!(service.start_qr_session().await.is_err());
}

#[tokio::test]
async fn qr_poll_cancels_by_generation_and_deleted_account_does_not_resurrect() {
    let refresh_entered = Arc::new(Notify::new());
    let refresh_release = Arc::new(Notify::new());
    let refresh_entered_cl = Arc::clone(&refresh_entered);
    let refresh_release_cl = Arc::clone(&refresh_release);
    let profile_calls = Arc::new(AtomicUsize::new(0));
    let profile_calls_cl = Arc::clone(&profile_calls);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let entered = Arc::clone(&refresh_entered_cl);
            let release = Arc::clone(&refresh_release_cl);
            let calls = Arc::clone(&profile_calls_cl);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let line = req.lines().next().unwrap_or("");
                let (status, content_type, body): (&str, &str, Vec<u8>) = if line
                    .contains("/v2/api/getqrcode")
                {
                    (
                            "200 OK",
                            "text/plain",
                            br#"cb({"imgurl":"http://127.0.0.1/v2/api/qrcode?sign=SIGN_CANCEL&lp=pc"})"#.to_vec(),
                        )
                } else if line.contains("/v2/api/qrcode") {
                    (
                        "200 OK",
                        "image/png",
                        vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
                    )
                } else if line.contains("/rest/2.0/membership/user/info") {
                    let call_idx = calls.fetch_add(1, Ordering::SeqCst);
                    if call_idx >= 1 {
                        entered.notify_one();
                        release.notified().await;
                    }
                    (
                            "200 OK",
                            "application/json",
                            br#"{"errno":0,"user_info":{"uk":30003,"username":"carol"},"total":500,"used":50}"#.to_vec(),
                        )
                } else {
                    (
                        "200 OK",
                        "application/json",
                        br#"{"errno":0,"channel_v":"{\"status\":0}"}"#.to_vec(),
                    )
                };
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });
    let base = format!("http://{addr}");

    let store = Arc::new(MemoryCredentialStore::new());
    let service = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(50),
    ));

    // 1. 验证 generation 递增在 1s 内取消挂起扫码轮询。
    let (qr_client, challenge) = service.start_qr_session().await.expect("start qr");
    let (gen_tx, gen_rx) = watch::channel(1_u64);
    let cancel_handle = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = gen_tx.send(2);
    });
    let outcome = tokio::time::timeout(
        Duration::from_secs(1),
        service.poll_qr_until_done(1, qr_client, challenge, gen_rx, |_| {}),
    )
    .await
    .expect("poll must cancel within 1s");
    cancel_handle.await.expect("cancel task");
    assert!(outcome.is_none());

    // 2. 验证删除账号后，在途刷新返回不会“复活”已删除账号。
    let _ = service
        .import_cookie("BDUSS=CAROL_BDUSS; STOKEN=CAROL_STOKEN")
        .await
        .expect("import carol");
    let service_cl = Arc::clone(&service);
    let refresh_task = tokio::spawn(async move { service_cl.refresh_active_quota().await });
    refresh_entered.notified().await;
    let carol_id = AccountId::try_new("30003").expect("valid id");
    let after_remove = service
        .remove_account(&carol_id)
        .await
        .expect("remove carol");
    assert!(after_remove.accounts.is_empty());
    refresh_release.notify_one();
    let after_refresh = refresh_task
        .await
        .expect("join refresh")
        .expect("refresh result");
    assert!(after_refresh.accounts.is_empty());

    // 3. 验证 reqwest::Error 脱敏不包含敏感 query 参数。
    let client = build_http_client(None, false, Some(1)).expect("client");
    let err = client
        .get("http://127.0.0.1:1/fail?bduss=SENSITIVE_QUERY_TOKEN")
        .send()
        .await
        .expect_err("connection must fail");
    let sanitized = sanitize_reqwest_error("测试请求", &err);
    assert!(!sanitized.to_string().contains("SENSITIVE_QUERY_TOKEN"));
}

#[tokio::test]
async fn lists_directory_and_searches_files_with_active_account() {
    let base = spawn_mock_server(|line, _| {
        if line.contains("/rest/2.0/membership/user/info") {
            let body = r#"{"errno":0,"user_info":{"uk":40004,"username":"dave"},"total":4096,"used":1024}"#;
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else if line.contains("/rest/2.0/xpan/file") {
            let body = r#"{"errno":0,"list":[
                {"fs_id":1,"path":"/工作资料","server_filename":"工作资料","size":0,"isdir":1,"category":6,"server_mtime":1700000001},
                {"fs_id":2,"path":"/报告.pdf","server_filename":"报告.pdf","size":2048,"isdir":0,"category":4,"md5":"abc123","server_mtime":1700000002},
                {"fs_id":3,"path":"/演示.mp4","server_filename":"演示.mp4","size":8192,"isdir":0,"category":1,"server_mtime":1700000003}
            ]}"#;
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else if line.contains("/api/search") {
            let body = r#"{"errno":0,"list":[
                {"fs_id":2,"path":"/报告.pdf","server_filename":"报告.pdf","size":2048,"isdir":0,"category":4,"server_mtime":1700000002}
            ],"contentlist":[
                {"fs_id":4,"path":"/工作资料/年度报告.docx","server_filename":"年度报告.docx","size":4096,"isdir":0,"category":4,"server_mtime":1700000004}
            ]}"#;
            (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            )
        } else {
            (
                "404 Not Found".to_owned(),
                "Content-Type: text/plain\r\n".to_owned(),
                b"not found".to_vec(),
            )
        }
    })
    .await;

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=DAVE_BDUSS; STOKEN=DAVE_STOKEN")
        .await
        .expect("import dave");

    let listing = service
        .list_active_directory(&RemotePath::root(), SortField::Name, SortOrder::Asc)
        .await
        .expect("list root directory");
    assert_eq!(listing.entries.len(), 3);
    assert!(listing.entries[0].is_dir);
    assert_eq!(listing.entries[0].category, FileCategory::Folder);
    assert_eq!(listing.entries[1].category, FileCategory::Document);
    assert_eq!(listing.entries[1].md5.as_deref(), Some("abc123"));
    assert_eq!(listing.entries[2].category, FileCategory::Video);

    let search_res = service
        .search_active_files("报告")
        .await
        .expect("search files");
    assert_eq!(search_res.entries.len(), 2);
    assert_eq!(search_res.entries[1].name, "年度报告.docx");
}

#[tokio::test]
async fn web_quota_warms_up_panpsc_from_disk_home_and_fetches_quota() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");
    let base_srv = base.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let base_url = base_srv.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                let (status, extra_headers, body) = if first_line
                    .contains("/rest/2.0/membership/user/info")
                {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        br#"{"errno":0,"user_info":{"uk":30001,"username":"eve","is_svip":1}}"#
                            .to_vec(),
                    )
                } else if first_line.contains("/disk/home") {
                    (
                        "302 Found".to_owned(),
                        format!(
                            "Location: {base_url}/disk/main\r\nSet-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nSet-Cookie: STOKEN=MOCK_PAN_STOKEN; Path=/\r\n"
                        ),
                        Vec::new(),
                    )
                } else if first_line.contains("/disk/main") {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: text/html\r\n".to_owned(),
                        b"<html></html>".to_vec(),
                    )
                } else if first_line.contains("/api/quota") {
                    if req.contains("PANPSC=MOCK_PANPSC") {
                        (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":0,"total":5497558138880,"used":1073741824}"#.to_vec(),
                        )
                    } else {
                        (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":-6}"#.to_vec(),
                        )
                    }
                } else {
                    (
                        "404 Not Found".to_owned(),
                        "Content-Type: text/plain\r\n".to_owned(),
                        b"not found".to_vec(),
                    )
                };
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=EVE_BDUSS")
        .await
        .expect("import eve");

    let refreshed = service.refresh_active_quota().await.expect("refresh quota");
    assert_eq!(refreshed.accounts[0].quota.total_bytes, 5_497_558_138_880);
    assert_eq!(refreshed.accounts[0].quota.used_bytes, 1_073_741_824);
}

#[tokio::test]
async fn web_quota_warmup_forwards_ptoken_separates_stoken_and_calls_login_status() {
    let saw_login_status = Arc::new(AtomicUsize::new(0));
    let saw_login_status_srv = Arc::clone(&saw_login_status);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");
    let base_srv = base.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let base_url = base_srv.clone();
            let login_status_hits = Arc::clone(&saw_login_status_srv);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let req_lower = req.to_ascii_lowercase();
                let first_line = req.lines().next().unwrap_or("");
                let (status, extra_headers, body) = if first_line
                    .contains("/rest/2.0/membership/user/info")
                {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        br#"{"errno":0,"user_info":{"uk":30009,"username":"frank","is_svip":1}}"#
                            .to_vec(),
                    )
                } else if first_line.contains("/disk/home") {
                    assert!(
                        req.contains("PTOKEN=INIT_PTOKEN"),
                        "warmup /disk/home must forward PTOKEN"
                    );
                    assert!(
                        req.contains("BAIDUID=INIT_BAIDUID"),
                        "warmup /disk/home must forward BAIDUID"
                    );
                    (
                        "302 Found".to_owned(),
                        format!(
                            "Location: {base_url}/disk/main\r\nSet-Cookie: PANPSC=WARM_PANPSC; Path=/\r\nSet-Cookie: STOKEN=PAN_DOMAIN_STK; Path=/\r\nSet-Cookie: STOKEN=ROOT_DOMAIN_STK; Domain=.baidu.com; Path=/\r\n"
                        ),
                        Vec::new(),
                    )
                } else if first_line.contains("/disk/main") {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: text/html\r\n".to_owned(),
                        b"<html></html>".to_vec(),
                    )
                } else if first_line.contains("/api/loginStatus") {
                    login_status_hits.fetch_add(1, Ordering::SeqCst);
                    assert!(req_lower.contains("x-requested-with: xmlhttprequest"));
                    (
                            "200 OK".to_owned(),
                            "Set-Cookie: pcsett=WARM_PCSETT; Path=/\r\nContent-Type: application/json\r\n".to_owned(),
                            br#"{"errno":0,"login_info":{"bdstoken":"WARM_BDSTOKEN"}}"#.to_vec(),
                        )
                } else if first_line.contains("/api/quota") {
                    assert!(req_lower.contains("x-requested-with: xmlhttprequest"));
                    if req.contains("STOKEN=PAN_DOMAIN_STK")
                        && req.contains("PANPSC=WARM_PANPSC")
                        && req.contains("pcsett=WARM_PCSETT")
                    {
                        (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":0,"total":2199023255552,"used":2048}"#.to_vec(),
                        )
                    } else {
                        (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":-6}"#.to_vec(),
                        )
                    }
                } else {
                    (
                        "404 Not Found".to_owned(),
                        "Content-Type: text/plain\r\n".to_owned(),
                        b"not found".to_vec(),
                    )
                };
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let snap = service
        .import_cookie(
            "BDUSS=FRANK_BDUSS; PTOKEN=INIT_PTOKEN; BAIDUID=INIT_BAIDUID; STOKEN=OLD_STK",
        )
        .await
        .expect("import frank");
    assert_eq!(snap.accounts[0].quota.total_bytes, 2_199_023_255_552);
    assert_eq!(snap.accounts[0].quota.used_bytes, 2048);
    assert!(saw_login_status.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn folder_scan_paginates_bfs_and_includes_nested_files_from_later_pages() {
    let service = folder_mock(|line| {
        if line.contains("method=listall") {
            json!({"errno":31034})
        } else if line.contains("dir=%2Fdocs%2Fsub&") {
            json!({"errno":0,"list":[{"fs_id":1002,"path":"/docs/sub/leaf","size":7}]})
        } else if line.contains("page=1&") {
            let rows: Vec<_> = (1..=1000)
                .map(|id| json!({"fs_id":id,"path":format!("/docs/{id}"),"size":1}))
                .collect();
            json!({"errno":0,"list":rows})
        } else if line.contains("page=2&") {
            json!({"errno":0,"has_more":"1","list":[
                {"fs_id":1000,"path":"/docs/1000","size":1},
                {"fs_id":1001,"path":"/docs/sub","isdir":1}
            ]})
        } else if line.contains("page=3&") {
            json!({"errno":0,"has_more":false,"list":[{"fs_id":1003,"path":"/docs/last","size":3}]})
        } else {
            json!({"errno":-6})
        }
    })
    .await;
    let dir = RemotePath::try_new("/docs").expect("valid path");
    let (stats, _) = service
        .calculate_active_folder_subtree(&dir)
        .await
        .expect("stats");
    assert_eq!(
        (
            stats.root.total_bytes,
            stats.root.file_count,
            stats.root.dir_count
        ),
        (1010, 1002, 1)
    );
    assert!(!stats.root.truncated);
    assert_eq!(stats.children[0].summary.total_bytes, 7);
    let files = service
        .collect_active_folder_files(&dir)
        .await
        .expect("files");
    assert_eq!(files.len(), 1002);
    assert!(files.iter().any(|f| f.path.as_str() == "/docs/sub/leaf"));
    assert!(files.iter().any(|f| f.path.as_str() == "/docs/last"));
}

async fn folder_mock(handler: impl Fn(&str) -> Value + Send + Sync + 'static) -> AuthService {
    let profile_calls = AtomicUsize::new(0);
    let base = spawn_mock_server(move |line, _| {
        let body = if line.contains("/membership/user/info") {
            let uk = if profile_calls.fetch_add(1, Ordering::SeqCst) == 1 {
                40005
            } else {
                40004
            };
            json!({"errno":0,"user_info":{"uk":uk,"username":"demo"},"total":2048,"used":100})
        } else if line.contains("method=list") {
            handler(&line)
        } else {
            json!({"errno":404})
        };
        (
            "200 OK".to_owned(),
            "Content-Type: application/json\r\n".to_owned(),
            body.to_string().into_bytes(),
        )
    })
    .await;
    let service = AuthService::with_options(
        Arc::new(MemoryCredentialStore::new()),
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    service
        .import_cookie("BDUSS=MOCK_FOLDER")
        .await
        .expect("mock account");
    service
}

#[tokio::test]
async fn folder_scan_restriction_is_shared_only_within_one_account_login() {
    for errno in [json!(31034), json!(20020), json!("31034")] {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let service = folder_mock(move |line| {
            if line.contains("method=listall") {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    return json!({"errno":errno,"list":[]});
                }
                return json!({"errno":0,"list":[{"fs_id":42,"path":"/docs/recursive","size":42}]});
            }
            json!({"errno":0,"list":[{"fs_id":1,"path":"/docs/by-dir","size":1}]})
        })
        .await;
        let dir = RemotePath::try_new("/docs").expect("valid path");
        let first = service.active_account_id().await.expect("first account");
        let (stats, _) = service
            .calculate_active_folder_size(&dir)
            .await
            .expect("fallback");
        assert_eq!(stats.total_bytes, 1);
        let files = service
            .collect_active_folder_files(&dir)
            .await
            .expect("cached fallback");
        assert_eq!(files[0].name, "by-dir");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        service
            .import_cookie("BDUSS=MOCK_SECOND")
            .await
            .expect("second login");
        assert_ne!(service.active_account_id().await.as_ref(), Some(&first));
        let files = service
            .collect_active_folder_files(&dir)
            .await
            .expect("second account");
        assert_eq!(files[0].name, "recursive");
        service.switch_account(&first).await.expect("switch back");
        let (stats, _) = service
            .calculate_active_folder_size(&dir)
            .await
            .expect("still restricted");
        assert_eq!(stats.total_bytes, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        service
            .import_cookie("BDUSS=MOCK_UPDATED")
            .await
            .expect("new login for first account");
        assert_eq!(service.active_account_id().await.as_ref(), Some(&first));
        let (stats, _) = service
            .calculate_active_folder_size(&dir)
            .await
            .expect("retry after login");
        assert_eq!(stats.total_bytes, 42);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}

#[tokio::test]
async fn folder_scan_discards_download_list_if_account_changes_in_flight() {
    let entered = Arc::new(Notify::new());
    let signal = Arc::clone(&entered);
    let service = folder_mock(move |_| {
        signal.notify_one();
        json!({"errno":0,"list":[{"fs_id":42,"path":"/docs/file","size":42}]})
    })
    .await;
    let first = service.active_account_id().await.expect("first account");
    service
        .import_cookie("BDUSS=MOCK_SECOND")
        .await
        .expect("second account");
    let dir = RemotePath::try_new("/docs").expect("valid path");
    let scan = service.collect_active_folder_files(&dir);
    tokio::pin!(scan);
    tokio::select! {
        biased;
        _ = entered.notified() => {}
        result = &mut scan => panic!("scan finished before mock response: {result:?}"),
        _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("scan did not start"),
    }
    service
        .switch_account(&first)
        .await
        .expect("switch account");
    let err = scan.await.expect_err("stale download list");
    assert!(matches!(err, CoreError::Transfer(_)) && err.to_string().contains("账号已切换"));
}

#[tokio::test]
async fn folder_scan_propagates_expiry_rate_limit_and_verification_without_bfs() {
    for (errno, category) in [
        (-6, "session_expired"),
        (31066, "rate_limited"),
        (132, "risk_control"),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let service = folder_mock(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            json!({"errno":errno})
        })
        .await;
        let err = service
            .collect_active_folder_files(&RemotePath::root())
            .await
            .expect_err("must stop");
        assert_eq!(err.category(), category);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn folder_scan_never_queues_partial_results_when_paging_stalls() {
    for recursive in [false, true] {
        let service = folder_mock(move |line| {
            if !recursive && line.contains("method=listall") {
                return json!({"errno":20020});
            }
            json!({"errno":0,"has_more":true,"cursor":0,"list":[
                {"fs_id":1,"path":"/docs/first","size":1}
            ]})
        })
        .await;
        let dir = RemotePath::try_new("/docs").expect("valid path");
        let (summary, _) = service
            .calculate_active_folder_size(&dir)
            .await
            .expect("stats");
        assert!(summary.truncated, "unexpected exact size: {summary:?}");
        assert_eq!(summary.file_count, 1);
        let tmp = tempdir().expect("scratch directory");
        let target = tmp.path().join("downloads");
        let manager = DownloadManager::new(
            Arc::new(service),
            tmp.path().join("queue.json"),
            DownloadConfig::default(),
        );
        let folder = FileEntry {
            fs_id: FsId::new(42),
            name: "docs".into(),
            path: dir,
            is_dir: true,
            category: FileCategory::Folder,
            size_bytes: 0,
            modified_at: 0,
            md5: None,
            thumb_url: None,
            is_encrypted: false,
        };
        let err = manager
            .enqueue_folder(&folder, &target)
            .await
            .expect_err("partial folder must not queue");
        assert!(matches!(err, CoreError::Transfer(_)), "{err}");
        assert!(manager.snapshot().0.is_empty());
        assert!(!target.exists());
    }
}

#[tokio::test]
async fn folder_scan_reports_directory_cap_instead_of_returning_partial_files() {
    let service = folder_mock(|line| {
        if line.contains("method=listall") {
            json!({"errno":31034})
        } else if line.contains("dir=%2Fdocs&") {
            let mut rows: Vec<_> = (1..=40)
                .map(|id| json!({"fs_id":id,"path":format!("/docs/{id}"),"isdir":1}))
                .collect();
            rows.push(json!({"fs_id":41,"path":"/docs/file","size":123}));
            json!({"errno":0,"list":rows})
        } else {
            json!({"errno":0,"list":[]})
        }
    })
    .await;
    let dir = RemotePath::try_new("/docs").expect("valid path");
    let (stats, _) = service
        .calculate_active_folder_subtree(&dir)
        .await
        .expect("stats");
    assert!(stats.root.truncated);
    assert_eq!(stats.root.total_bytes, 123);
    assert!(stats.children.iter().all(|child| child.summary.truncated));
    let err = service
        .collect_active_folder_files(&dir)
        .await
        .expect_err("directory limit");
    assert!(
        matches!(err, CoreError::Transfer(_)) && err.to_string().contains("上限"),
        "{err}"
    );
}

#[tokio::test]
async fn folder_scan_distinguishes_last_allowed_page_from_overflow() {
    for (recursive, limit) in [(true, 20_usize), (false, 40_usize)] {
        for more_after_limit in [true, false] {
            let calls = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&calls);
            let service = folder_mock(move |line| {
                if !recursive && line.contains("method=listall") {
                    return json!({"errno":31034});
                }
                let page = counter.fetch_add(1, Ordering::SeqCst) + 1;
                json!({
                    "errno":0, "cursor":page.to_string(), "has_more":page < limit || more_after_limit,
                    "list":[{"fs_id":page,"path":format!("/docs/{page}"),"size":1}]
                })
            }).await;
            let dir = RemotePath::try_new("/docs").expect("valid path");
            let files = service.collect_active_folder_files(&dir).await;
            assert_eq!(calls.load(Ordering::SeqCst), limit);
            if more_after_limit {
                assert!(matches!(files, Err(CoreError::Transfer(_))), "{files:?}");
            } else {
                assert_eq!(files.expect("exact boundary").len(), limit);
            }
        }
    }
}

#[tokio::test]
async fn folder_scan_rejects_invalid_or_missing_file_lists_and_paths() {
    for payload in [
        json!({"errno":0}),
        json!([]),
        json!({"errno":0,"list":[
            {"fs_id":1,"path":"/docs/file"}, {"fs_id":2,"path":"/docs/../invalid"}
        ]}),
    ] {
        let service = folder_mock(move |_| payload.clone()).await;
        let dir = RemotePath::try_new("/docs").expect("valid path");
        let result = service.collect_active_folder_files(&dir).await;
        assert!(
            result.is_err(),
            "bad response must not produce a file list: {result:?}"
        );
    }
}

#[tokio::test]
async fn folder_size_uses_listall_pagination_and_deduplicates_fs_id() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/rest/2.0/membership/user/info") {
                    br#"{"errno":0,"user_info":{"uk":40001,"username":"grace","is_svip":1}}"#
                        .to_vec()
                } else if first_line.contains("/api/quota") {
                    br#"{"errno":0,"total":10000,"used":100}"#.to_vec()
                } else if first_line.contains("/rest/2.0/xpan/multimedia")
                    && first_line.contains("method=listall")
                {
                    if first_line.contains("start=2") {
                        // 包含与第一页重复的 fs_id=101，应去重忽略
                        br#"{"errno":0,"has_more":0,"cursor":3,"list":[{"fs_id":101,"size":1000,"isdir":0},{"fs_id":103,"size":2500,"isdir":0}]}"#.to_vec()
                    } else {
                        br#"{"errno":0,"has_more":1,"cursor":2,"list":[{"fs_id":101,"size":1000,"isdir":0},{"fs_id":102,"size":0,"isdir":1}]}"#.to_vec()
                    }
                } else {
                    br#"{"errno":404}"#.to_vec()
                };
                let resp_head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=GRACE_BDUSS")
        .await
        .expect("import grace");

    let target = RemotePath::try_new("/资料").expect("valid path");
    let (summary, _epoch) = service
        .calculate_active_folder_size(&target)
        .await
        .expect("calculate folder size via listall");
    assert_eq!(summary.total_bytes, 3500);
    assert_eq!(summary.file_count, 2);
    assert_eq!(summary.dir_count, 1);
    assert!(!summary.truncated);
}

#[tokio::test]
async fn folder_size_falls_back_to_bfs_when_listall_is_restricted() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/rest/2.0/membership/user/info") {
                    br#"{"errno":0,"user_info":{"uk":40002,"username":"heidi","is_svip":0}}"#
                        .to_vec()
                } else if first_line.contains("/api/quota") {
                    br#"{"errno":0,"total":10000,"used":100}"#.to_vec()
                } else if first_line.contains("/rest/2.0/xpan/multimedia") {
                    // 模拟 listall 受限（errno=20020），触发有界 BFS 回退
                    br#"{"errno":20020,"errmsg":"restricted"}"#.to_vec()
                } else if first_line.contains("/rest/2.0/xpan/file") {
                    if first_line.contains("dir=%2Fdocs%2Fsub") {
                        br#"{"errno":0,"list":[{"fs_id":203,"path":"/docs/sub/b.bin","server_filename":"b.bin","size":4096,"isdir":0,"category":6,"server_mtime":1700000002}]}"#.to_vec()
                    } else {
                        br#"{"errno":0,"list":[{"fs_id":201,"path":"/docs/a.txt","server_filename":"a.txt","size":1024,"isdir":0,"category":4,"server_mtime":1700000001},{"fs_id":202,"path":"/docs/sub","server_filename":"sub","size":0,"isdir":1,"category":6,"server_mtime":1700000001}]}"#.to_vec()
                    }
                } else {
                    br#"{"errno":404}"#.to_vec()
                };
                let resp_head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=HEIDI_BDUSS")
        .await
        .expect("import heidi");

    let target = RemotePath::try_new("/docs").expect("valid path");
    let (summary, _epoch) = service
        .calculate_active_folder_size(&target)
        .await
        .expect("calculate folder size via bfs fallback");
    assert_eq!(summary.total_bytes, 5120);
    assert_eq!(summary.file_count, 2);
    assert_eq!(summary.dir_count, 1);
    assert!(!summary.truncated);
}

#[tokio::test]
async fn folder_subtree_stats_aggregates_nested_child_folders() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("/rest/2.0/membership/user/info") {
                    br#"{"errno":0,"user_info":{"uk":40003,"username":"ivan","is_svip":1}}"#
                        .to_vec()
                } else if first_line.contains("/api/quota") {
                    br#"{"errno":0,"total":10000,"used":100}"#.to_vec()
                } else if first_line.contains("/rest/2.0/xpan/multimedia")
                    && first_line.contains("method=listall")
                {
                    br#"{"errno":0,"has_more":0,"cursor":5,"list":[
                        {"fs_id":10,"path":"/course/math","size":0,"isdir":1,"server_mtime":1700000010},
                        {"fs_id":11,"path":"/course/math/notes","size":0,"isdir":1,"server_mtime":1700000011},
                        {"fs_id":12,"path":"/course/math/notes/a.pdf","size":1500,"isdir":0,"server_mtime":1700000012},
                        {"fs_id":13,"path":"/course/math/b.pdf","size":500,"isdir":0,"server_mtime":1700000013},
                        {"fs_id":14,"path":"/course/overview.txt","size":200,"isdir":0,"server_mtime":1700000014}
                    ]}"#
                    .to_vec()
                } else {
                    br#"{"errno":404}"#.to_vec()
                };
                let resp_head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let service = AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    );
    let _ = service
        .import_cookie("BDUSS=IVAN_BDUSS")
        .await
        .expect("import ivan");

    let target = RemotePath::try_new("/course").expect("valid path");
    let (subtree, _epoch) = service
        .calculate_active_folder_subtree(&target)
        .await
        .expect("calculate subtree stats");
    assert_eq!(subtree.root.total_bytes, 2200);
    assert_eq!(subtree.root.file_count, 3);
    assert_eq!(subtree.root.dir_count, 2);
    assert!(!subtree.root.truncated);
    assert_eq!(subtree.children.len(), 2);

    let math = subtree
        .children
        .iter()
        .find(|e| e.fs_id == pandesk_core::FsId::new(10))
        .expect("math child present");
    assert_eq!(math.summary.total_bytes, 2000);
    assert_eq!(math.summary.file_count, 2);
    assert_eq!(math.summary.dir_count, 1);

    let notes = subtree
        .children
        .iter()
        .find(|e| e.fs_id == pandesk_core::FsId::new(11))
        .expect("notes child present");
    assert_eq!(notes.summary.total_bytes, 1500);
    assert_eq!(notes.summary.file_count, 1);
    assert_eq!(notes.summary.dir_count, 0);
}
