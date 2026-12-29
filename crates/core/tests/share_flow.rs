//! 分享管理与分享链接解析转存集成测试（本地 Mock HTTP Server）。

use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::CoreError;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use pandesk_core::ShareExpiry;
use serde_json::Value;
use serde_json::json;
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
                        let content_len = text[..head_end]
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

fn json_ok(value: Value) -> (String, String, Vec<u8>) {
    (
        "200 OK".to_owned(),
        "Content-Type: application/json\r\n".to_owned(),
        value.to_string().into_bytes(),
    )
}

async fn login_mock_service(base_url: &str) -> AuthService {
    let store = Arc::new(MemoryCredentialStore::default());
    let endpoints = BaiduEndpoints::with_base_url(base_url);
    let service =
        AuthService::with_options(store, endpoints, None, false, Duration::from_millis(20));
    service
        .import_cookie("BDUSS=mock_bduss_1234567890; STOKEN=mock_stoken_1234567890")
        .await
        .expect("import mock cookie");
    service
}

fn common_auth_response(req: &CapturedRequest) -> Option<(String, String, Vec<u8>)> {
    if req.first_line.contains("/rest/2.0/membership/user/info") {
        return Some(json_ok(json!({
            "errno": 0,
            "user_info": {
                "uk": 10001,
                "username": "MockShareUser",
                "is_svip": 0,
                "is_vip": 1
            }
        })));
    }
    if req.first_line.contains("/disk/home") {
        return Some((
            "200 OK".to_owned(),
            "Content-Type: text/html\r\nSet-Cookie: PANPSC=mock_panpsc; Path=/\r\n".to_owned(),
            b"<html></html>".to_vec(),
        ));
    }
    if req.first_line.contains("/api/loginStatus") {
        return Some(json_ok(json!({
            "errno": 0,
            "login_info": {
                "bdstoken": "mock_bdstoken_abc"
            }
        })));
    }
    if req.first_line.contains("/api/quota") {
        return Some(json_ok(json!({
            "errno": 0,
            "total": 10_000_000_000_u64,
            "used": 1_000_000_000_u64
        })));
    }
    None
}

#[tokio::test]
async fn list_create_and_cancel_shares_flow() {
    let (base_url, captured) = spawn_capture_server(|req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.contains("/share/record") {
            return json_ok(json!({
                "errno": 0,
                "nextpage": 2,
                "list": [
                    {
                        "shareId": 90001,
                        "shortlink": "https://pan.baidu.com/s/1FAKEactive",
                        "status": 0,
                        "expiredType": 0,
                        "expiredTime": 172800,
                        "typicalCategory": 1,
                        "typicalPath": "/资料/视频.mp4",
                        "vCnt": 12,
                        "dCnt": 3,
                        "tCnt": 1,
                        "ctime": 1761000000,
                        "passwd": "ab12"
                    },
                    {
                        "shareId": 90002,
                        "shortlink": "https://pan.baidu.com/s/1FAKEexpired",
                        "status": 10,
                        "expiredType": -1,
                        "expiredTime": 0,
                        "typicalCategory": -1,
                        "typicalPath": "分享已过期",
                        "vCnt": 5,
                        "dCnt": 0,
                        "tCnt": 0,
                        "ctime": 1750000000,
                        "passwd": ""
                    }
                ]
            }));
        }
        if req.first_line.contains("/share/pset") {
            return json_ok(json!({
                "errno": 0,
                "shareid": 90099,
                "link": "https://pan.baidu.com/s/1CREATED001",
                "pwd": "xy98"
            }));
        }
        if req.first_line.contains("/share/cancel") {
            return json_ok(json!({ "errno": 0 }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;

    let page = service.list_active_shares(1).await.expect("list shares");
    assert_eq!(page.page, 1);
    assert!(page.has_more);
    assert_eq!(page.records.len(), 2);
    assert_eq!(page.records[0].title, "视频.mp4");
    assert!(!page.records[0].expired);
    assert_eq!(page.records[0].extract_code.as_deref(), Some("ab12"));
    assert_eq!(page.records[0].view_count, 12);
    assert!(page.records[1].expired);

    let created = service
        .create_active_share(
            &[RemotePath::try_new("/资料/报告.pdf").expect("remote path")],
            ShareExpiry::Days7,
            Some("xy98"),
        )
        .await
        .expect("create share");
    assert_eq!(created.share_id, 90099);
    assert_eq!(created.link, "https://pan.baidu.com/s/1CREATED001");
    assert_eq!(created.extract_code, "xy98");

    service
        .cancel_active_shares(&[90001])
        .await
        .expect("cancel share");

    let reqs = captured.lock().expect("lock captured");
    assert!(
        reqs.iter()
            .any(|r| r.first_line.contains("/share/pset") && r.body.contains("period=7"))
    );
    assert!(
        reqs.iter()
            .any(|r| r.first_line.contains("/share/cancel") && r.body.contains("90001"))
    );
}

#[tokio::test]
async fn resolve_verify_list_subdir_and_save_share_flow() {
    let (base_url, captured) = spawn_capture_server(|req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.starts_with("GET /s/1TESTshare") {
            return (
                "302 Found".to_owned(),
                "Location: /share/init?surl=TESTshare\r\n".to_owned(),
                Vec::new(),
            );
        }
        if req.first_line.starts_with("GET /share/init?surl=TESTshare") {
            let html = r#"<html><script>var data={"shareid":778899,"uk":0,"share_uk":"556677","bdstoken":""};</script><div>请输入提取码</div></html>"#;
            return (
                "200 OK".to_owned(),
                "Content-Type: text/html\r\n".to_owned(),
                html.as_bytes().to_vec(),
            );
        }
        if req.first_line.contains("/share/verify") {
            return json_ok(json!({
                "errno": 0,
                "randsk": "mock%2Bshare%3D"
            }));
        }
        if req.first_line.starts_with("GET /share/list?")
            || req.first_line.starts_with("POST /share/transfer?")
        {
            for field in ["randsk=mock%2Bshare%3D", "BDCLND=mock%2Bshare%3D"] {
                if req.cookie.split(';').filter(|kv| kv.trim() == field).count() != 1 {
                    return json_ok(json!({"errno": -9}));
                }
            }
        }
        if req.first_line.contains("/share/list") && req.first_line.contains("root=1") {
            return json_ok(json!({
                "errno": 0,
                "uk": 556677,
                "share_id": 778899,
                "title": "/分享根目录",
                "list": [
                    {
                        "fs_id": 111,
                        "isdir": 1,
                        "path": "/分享根目录/子目录",
                        "size": 0,
                        "server_filename": "子目录"
                    },
                    {
                        "fs_id": 222,
                        "isdir": 0,
                        "path": "/分享根目录/说明.txt",
                        "size": 512,
                        "server_filename": "说明.txt"
                    }
                ]
            }));
        }
        if req.first_line.contains("/share/list") && req.first_line.contains("dir=") {
            return json_ok(json!({
                "errno": 0,
                "list": [
                    {
                        "fs_id": 333,
                        "isdir": 0,
                        "path": "/分享根目录/子目录/笔记.md",
                        "size": 1024,
                        "server_filename": "笔记.md"
                    }
                ]
            }));
        }
        if req.first_line.contains("/share/transfer") {
            return json_ok(json!({
                "errno": 0,
                "extra": {
                    "list": [
                        {
                            "from": "/分享根目录/子目录/笔记.md",
                            "to": "/转存目录/笔记.md",
                            "to_fs_id": 999
                        }
                    ]
                }
            }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;
    let resolved = service
        .resolve_active_share(
            "链接: https://pan.baidu.com/s/1TESTshare 提取码: ab99",
            None,
        )
        .await
        .expect("resolve share");
    assert_eq!(resolved.share_id, "778899");
    assert_eq!(resolved.share_uk, "556677");
    assert_eq!(resolved.files.len(), 2);
    assert!(resolved.files[0].is_dir);

    let subdir = service
        .list_active_share_subdir(&resolved, "/分享根目录/子目录")
        .await
        .expect("list subdir");
    assert_eq!(subdir.len(), 1);
    assert_eq!(subdir[0].name, "笔记.md");

    let target = RemotePath::try_new("/转存目录").expect("target path");
    let outcome = service
        .save_active_share(&resolved, &[subdir[0].fs_id], &target)
        .await
        .expect("save share");
    assert_eq!(outcome.saved_count, 1);
    assert_eq!(outcome.saved_paths, vec!["/转存目录/笔记.md"]);

    let reqs = captured.lock().expect("lock captured");
    assert!(
        reqs.iter()
            .any(|r| r.first_line.contains("/share/list") && r.cookie.contains("randsk="))
    );
    assert!(
        reqs.iter()
            .any(|r| r.first_line.contains("/share/transfer") && r.body.contains("333"))
    );
}

#[tokio::test]
async fn resolves_multiline_share_with_query_code_and_alternate_page_id() {
    let (base, captured) = spawn_capture_server(|req| {
        if let Some(response) = common_auth_response(req) {
            return response;
        }
        if req.first_line.starts_with("GET /s/1MockExample ") {
            return (
                "200 OK".into(),
                "Content-Type: text/html; charset=utf-8\r\n".into(),
                r#"<script>var data={"share_id": "12345","share_uk":5678}</script><div>请输入提取码</div>"#.as_bytes().to_vec(),
            );
        }
        if req.first_line.starts_with("POST /share/verify?") && req.body.contains("pwd=aa11") {
            return json_ok(json!({"errno":0,"randsk":"mock"}));
        }
        if req.first_line.starts_with("GET /share/list?") {
            return json_ok(json!({"errno":0,"list":[{"fs_id":15,"path":"/docs","server_filename":"docs","isdir":1}]}));
        }
        json_ok(json!({"errno":-1}))
    }).await;
    let service = login_mock_service(&base).await;
    let input = "通过百度网盘分享的文件：示例文档\r\n链接:https://pan.baidu.com/s/1MockExample?pwd=aa11\u{a0}\r\n复制这段内容打开「百度网盘APP 即可获取」";
    let result = service
        .resolve_active_share(input, None)
        .await
        .expect("resolve multiline share");
    assert_eq!(result.share_id, "12345");
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].name, "docs");
    let requests = captured.lock().expect("mock requests");
    assert!(
        !requests
            .iter()
            .any(|req| req.first_line.contains("/share/transfer"))
    );
}

#[tokio::test]
async fn share_list_rejection_is_not_a_wrong_code_response() {
    let (base, captured) = spawn_capture_server(|req| {
        if let Some(response) = common_auth_response(req) {
            return response;
        }
        if req.first_line.starts_with("GET /s/") {
            return (
                "200 OK".into(),
                "Content-Type: text/html\r\n".into(),
                br#"{"shareid":123,"share_uk":456}"#.to_vec(),
            );
        }
        if req.first_line.starts_with("POST /share/verify?") {
            return json_ok(json!({"errno":0, "randsk":"mock_only"}));
        }
        json_ok(json!({"errno": -9, "errmsg":"untrusted_server_text"}))
    })
    .await;
    let service = login_mock_service(&base).await;
    for code in [Some("aa11"), None] {
        let err = service
            .resolve_active_share("https://pan.baidu.com/s/1MockDenied", code)
            .await
            .map(|_| ())
            .expect_err("list was rejected");
        assert_eq!(err.category(), "auth");
        let message = err.to_string();
        assert!(message.contains("errno=-9") && !message.contains("提取码错误"));
        assert_eq!(message.contains("提取码已通过验证"), code.is_some());
        assert!(!message.contains("mock_only") && !message.contains("untrusted_server_text"));
    }
    let requests = captured.lock().expect("mock requests");
    let lists: Vec<_> = requests
        .iter()
        .filter(|r| r.first_line.starts_with("GET /share/list?"))
        .collect();
    assert_eq!(lists.len(), 2, "do not retry rejected lists");
    assert!(!lists[1].cookie.contains("BDCLND=") && !lists[1].cookie.contains("randsk="));
    assert!(
        !requests
            .iter()
            .any(|req| req.first_line.contains("/share/transfer"))
    );
}

#[tokio::test]
async fn incomplete_share_verification_stops_before_listing() {
    for response in [
        json!({"errno":0}),
        json!({"errno":0, "randsk":"  "}),
        json!({"errno":0, "randsk":"bad; other=value"}),
    ] {
        let (base, captured) = spawn_capture_server(move |req| {
            if let Some(auth) = common_auth_response(req) {
                return auth;
            }
            if req.first_line.starts_with("GET /s/") {
                return (
                    "200 OK".into(),
                    "Content-Type: text/html\r\n".into(),
                    br#"{"shareid":123,"share_uk":456}"#.to_vec(),
                );
            }
            if req.first_line.starts_with("POST /share/verify?") {
                return json_ok(response.clone());
            }
            json_ok(json!({"errno":-9}))
        })
        .await;
        let service = login_mock_service(&base).await;
        let err = service
            .resolve_active_share("https://pan.baidu.com/s/1MockIncomplete?pwd=aa11", None)
            .await
            .map(|_| ())
            .expect_err("missing valid verification data");
        assert!(err.to_string().contains("验证响应不完整"));
        let requests = captured.lock().expect("mock requests");
        assert!(
            !requests.iter().any(|r| r.first_line.contains("/share/list")
                || r.first_line.contains("/share/transfer"))
        );
    }
}

#[tokio::test]
async fn share_list_without_entries_field_is_not_a_successful_empty_folder() {
    let (base, _) = spawn_capture_server(|req| {
        if let Some(response) = common_auth_response(req) {
            return response;
        }
        if req.first_line.starts_with("GET /s/") {
            return (
                "200 OK".into(),
                "Content-Type: text/html\r\n".into(),
                br#"{"shareid":123,"uk":456}"#.to_vec(),
            );
        }
        json_ok(json!({"errno":0}))
    })
    .await;
    let service = login_mock_service(&base).await;
    let result = service
        .resolve_active_share("https://pan.baidu.com/s/1MockEmpty", None)
        .await;
    assert!(matches!(result, Err(CoreError::Network(_))));
}

#[tokio::test]
async fn share_error_mapping_handles_wrong_password_and_expired_page() {
    let (base_url, _) = spawn_capture_server(|req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.starts_with("GET /s/1EXPIRED00") {
            let html = r#"<html><div class="error-404"></div></html>"#;
            return (
                "200 OK".to_owned(),
                "Content-Type: text/html\r\n".to_owned(),
                html.as_bytes().to_vec(),
            );
        }
        if req.first_line.starts_with("GET /s/1BADPWD00") {
            let html = r#"<html><script>var data={"shareid":101,"share_uk":202,"bdstoken":"tok"};</script><div>请输入提取码</div></html>"#;
            return (
                "200 OK".to_owned(),
                "Content-Type: text/html\r\n".to_owned(),
                html.as_bytes().to_vec(),
            );
        }
        if req.first_line.contains("/share/verify") {
            return json_ok(json!({ "errno": -9 }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;

    let expired_err = service
        .resolve_active_share("https://pan.baidu.com/s/1EXPIRED00", None)
        .await
        .expect_err("expired link should fail");
    assert!(matches!(expired_err, CoreError::NotFound(_)));

    let missing_pwd_err = service
        .resolve_active_share("https://pan.baidu.com/s/1BADPWD00", None)
        .await
        .expect_err("missing password should fail");
    assert!(matches!(missing_pwd_err, CoreError::InvalidInput(_)));

    let wrong_pwd_err = service
        .resolve_active_share("https://pan.baidu.com/s/1BADPWD00", Some("0000"))
        .await
        .expect_err("wrong password should fail");
    assert!(matches!(wrong_pwd_err, CoreError::InvalidInput(_)));
    assert!(wrong_pwd_err.to_string().contains("提取码错误"));
}

#[tokio::test]
async fn resolve_share_and_preview_shared_file_without_credentials() {
    use pandesk_core::FilePreview;
    use pandesk_core::PreviewImageFormat;

    let png_bytes: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x02, 0x80, 0x00, 0x00, 0x01, 0x68, 0x08, 0x02, 0x00, 0x00, 0x00,
    ];
    let png_for_server = png_bytes.clone();
    let thumb_url_slot = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let thumb_url_for_server = std::sync::Arc::clone(&thumb_url_slot);

    let (base_url, captured) = spawn_capture_server(move |req| {
        if let Some(resp) = common_auth_response(req) {
            return resp;
        }
        if req.first_line.starts_with("GET /s/1PREVIEW01") {
            let html = r#"<html><script>var data={"shareid":321,"share_uk":654,"bdstoken":"tok"};</script></html>"#;
            return (
                "200 OK".to_owned(),
                "Content-Type: text/html\r\n".to_owned(),
                html.as_bytes().to_vec(),
            );
        }
        if req.first_line.starts_with("GET /share/list?") {
            let thumb = thumb_url_for_server.lock().expect("thumb url").clone();
            return json_ok(json!({
                "errno": 0,
                "share_id": 321,
                "uk": 654,
                "title": "壁纸合集",
                "list": [
                    {
                        "fs_id": 5001,
                        "server_filename": "hero.png",
                        "path": "/壁纸合集/hero.png",
                        "size": 524288,
                        "isdir": 0,
                        "category": 3,
                        "thumbs": { "url3": thumb }
                    },
                    {
                        "fs_id": 5002,
                        "server_filename": "readme.txt",
                        "path": "/壁纸合集/readme.txt",
                        "size": 1024,
                        "isdir": 0,
                        "category": 4
                    }
                ]
            }));
        }
        if req.first_line.starts_with("GET /thumbnail/hero") {
            return (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                png_for_server.clone(),
            );
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    *thumb_url_slot.lock().expect("set thumb url") = format!("{base_url}/thumbnail/hero");

    let service = login_mock_service(&base_url).await;
    let resolved = service
        .resolve_active_share("https://pan.baidu.com/s/1PREVIEW01", None)
        .await
        .expect("resolve share");
    assert_eq!(resolved.files.len(), 2);
    assert!(resolved.files[0].has_thumbnail());
    assert!(!resolved.files[1].has_thumbnail());

    let preview = service
        .preview_shared_file(&resolved.files[0])
        .await
        .expect("preview shared image");
    match preview {
        FilePreview::Image {
            bytes,
            format,
            is_thumbnail,
            natural_size,
        } => {
            assert_eq!(bytes, png_bytes);
            assert_eq!(format, PreviewImageFormat::Png);
            assert!(is_thumbnail);
            assert_eq!(natural_size, Some((640, 360)));
        }
        other => panic!("expected Image preview, got {other:?}"),
    }

    let unsupported = service
        .preview_shared_file(&resolved.files[1])
        .await
        .expect("preview text without thumb");
    assert!(matches!(unsupported, FilePreview::Unsupported { .. }));

    let reqs = captured.lock().expect("captured requests");
    let thumb_req = reqs
        .iter()
        .find(|r| r.first_line.starts_with("GET /thumbnail/hero"))
        .expect("thumbnail request captured");
    assert!(thumb_req.cookie.is_empty());
}
