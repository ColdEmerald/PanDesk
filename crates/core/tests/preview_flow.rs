//! 文件在线预览接口集成测试（本地 Mock HTTP，涵盖重定向、Range 截断与图片魔数校验）。

use std::sync::Arc;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::CoreError;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::FilePreview;
use pandesk_core::FsId;
use pandesk_core::MAX_TEXT_PREVIEW_BYTES;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::PreviewAuth;
use pandesk_core::PreviewImageFormat;
use pandesk_core::PreviewMode;
use pandesk_core::RemotePath;
use pandesk_core::SecretString;
use pandesk_core::build_http_client;
use pandesk_core::fetch_file_preview;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

async fn spawn_preview_mock<F>(handler: F) -> String
where
    F: Fn(String, String) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local mock port");
    let addr = listener.local_addr().expect("mock local addr");
    let base = format!("http://{addr}");
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            let base_url = base.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let (status, extra_headers, body) = handler(req, base_url);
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
async fn text_preview_follows_redirect_and_truncates_at_64k() {
    let base = spawn_preview_mock(|req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.contains("/rest/2.0/membership/user/info") {
            let body =
                r#"{"errno":0,"user_info":{"uk":20001,"username":"bob","is_svip":0},"total":1024,"used":10}"#;
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.as_bytes().to_vec(),
            );
        }
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            assert!(first_line.contains("method=locatedownload"));
            assert!(first_line.contains("rand="));
            assert!(first_line.contains("devuid="));
            assert!(first_line.contains("cuid="));
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/dlink/42","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /dlink/42 ") {
            return (
                "302 Found".to_owned(),
                format!("Location: {base_url}/cdn/file.txt\r\n"),
                Vec::new(),
            );
        }
        if first_line.starts_with("GET /cdn/file.txt ") {
            let req_lower = req.to_ascii_lowercase();
            assert!(
                req_lower.contains("range: bytes=0-65535"),
                "text preview must send Range header"
            );
            let mut body = "line1\r\nline2\r\n".to_owned();
            body.push_str(&"a".repeat(MAX_TEXT_PREVIEW_BYTES + 256));
            return (
                "206 Partial Content".to_owned(),
                "Content-Type: text/plain; charset=utf-8\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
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
    service
        .import_cookie("BDUSS=MOCK_BDUSS; STOKEN=MOCK_STOKEN")
        .await
        .expect("import cookie");

    let entry = FileEntry {
        fs_id: FsId::new(42),
        name: "notes.txt".to_owned(),
        path: RemotePath::try_new("/notes.txt").expect("valid path"),
        is_dir: false,
        category: FileCategory::Document,
        size_bytes: (MAX_TEXT_PREVIEW_BYTES + 256) as u64,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let preview = service
        .preview_active_file(&entry, PreviewMode::Auto)
        .await
        .expect("text preview");

    match preview {
        FilePreview::Text {
            content,
            truncated,
            total_bytes,
        } => {
            assert!(truncated);
            assert_eq!(total_bytes, (MAX_TEXT_PREVIEW_BYTES + 256) as u64);
            assert!(content.starts_with("line1\nline2\n"));
            assert!(!content.contains("\r\n"));
            assert!(content.len() <= MAX_TEXT_PREVIEW_BYTES);
        }
        other => panic!("expected text preview, got {other:?}"),
    }
}

#[tokio::test]
async fn image_thumbnail_preview_validates_png_magic() {
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', 1, 2, 3, 4,
    ];
    let png_clone = png_bytes.clone();
    let base = spawn_preview_mock(move |req, _| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("GET /thumb/1.png ") {
            return (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                png_clone.clone(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let entry = FileEntry {
        fs_id: FsId::new(100),
        name: "photo.jpg".to_owned(),
        path: RemotePath::try_new("/photo.jpg").expect("valid path"),
        is_dir: false,
        category: FileCategory::Image,
        size_bytes: 512_000,
        modified_at: 0,
        md5: None,
        thumb_url: Some(format!("{base}/thumb/1.png")),
        is_encrypted: false,
    };

    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let preview = fetch_file_preview(&client, &endpoints, &auth, &entry, PreviewMode::Auto, false)
        .await
        .expect("image thumbnail preview");

    match preview {
        FilePreview::Image {
            bytes,
            format,
            is_thumbnail,
            ..
        } => {
            assert!(is_thumbnail);
            assert_eq!(format, PreviewImageFormat::Png);
            assert_eq!(bytes, png_bytes);
        }
        other => panic!("expected image preview, got {other:?}"),
    }
}

fn build_mock_zip_with_prefix(prefix_len: usize, entries: &[(&str, u32)]) -> (Vec<u8>, u64) {
    let mut cd = Vec::new();
    for &(name, size) in entries {
        let name_bytes = name.as_bytes();
        let mut rec = Vec::new();
        rec.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        rec.extend_from_slice(&20_u16.to_le_bytes());
        rec.extend_from_slice(&20_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u32.to_le_bytes());
        rec.extend_from_slice(&size.to_le_bytes());
        rec.extend_from_slice(&size.to_le_bytes());
        rec.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u16.to_le_bytes());
        rec.extend_from_slice(&0_u32.to_le_bytes());
        rec.extend_from_slice(&0_u32.to_le_bytes());
        rec.extend_from_slice(name_bytes);
        cd.extend_from_slice(&rec);
    }
    let cd_size = cd.len() as u32;
    let cd_offset = prefix_len as u32;
    let count = entries.len() as u16;
    let mut out = vec![0_u8; prefix_len];
    out.extend_from_slice(&cd);
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    let total_len = out.len() as u64;
    (out, total_len)
}

async fn fetch_mock_zip_preview<F>(zip_len: u64, serve_zip: F) -> Result<FilePreview, CoreError>
where
    F: Fn(String) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            assert!(first_line.contains("method=locatedownload"));
            assert!(first_line.contains("rand="));
            assert!(first_line.contains("devuid="));
            assert!(first_line.contains("cuid="));
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/dlink/77.zip","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /dlink/77.zip ") {
            return serve_zip(req.to_ascii_lowercase());
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let entry = FileEntry {
        fs_id: FsId::new(77),
        name: "project.zip".to_owned(),
        path: RemotePath::try_new("/project.zip").expect("valid path"),
        is_dir: false,
        category: FileCategory::Archive,
        size_bytes: zip_len,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    fetch_file_preview(&client, &endpoints, &auth, &entry, PreviewMode::Auto, false).await
}

#[tokio::test]
async fn zip_preview_reads_tail_via_range_and_lists_entries() {
    let (zip_data, zip_len) = build_mock_zip_with_prefix(
        1024,
        &[("src/", 0), ("src/main.rs", 2048), ("Cargo.toml", 512)],
    );
    let preview = fetch_mock_zip_preview(zip_len, move |req| {
        let end = zip_len - 1;
        let expected = format!("range: bytes=0-{end}");
        assert!(req.lines().any(|line| line == expected));
        (
            "206 Partial Content".to_owned(),
            format!("Content-Type: application/zip\r\nContent-Range: bytes 0-{end}/{zip_len}\r\n"),
            zip_data.clone(),
        )
    })
    .await
    .expect("zip preview");

    match preview {
        FilePreview::Archive {
            entries,
            total_entries,
        } => {
            assert_eq!(total_entries, 3);
            assert_eq!(entries.len(), 3);
            assert!(entries[0].is_dir);
            assert_eq!(entries[0].name, "src/");
            assert_eq!(entries[1].name, "Cargo.toml");
            assert_eq!(entries[2].name, "src/main.rs");
            assert_eq!(entries[2].size_bytes, 2048);
        }
        other => panic!("expected archive preview, got {other:?}"),
    }
}

#[tokio::test]
async fn zip_preview_rejects_full_or_misaligned_range_responses() {
    let (zip_data, zip_len) = build_mock_zip_with_prefix(1024, &[("file.txt", 32)]);
    let end = zip_len - 1;
    let valid = format!("Content-Range: bytes 0-{end}/{zip_len}\r\n");
    let cases = [
        ("200 OK", String::new(), zip_len, "status 200"),
        (
            "206 Partial Content",
            String::new(),
            zip_len,
            "missing Content-Range",
        ),
        (
            "206 Partial Content",
            format!("Content-Range: bytes 1-{end}/{zip_len}\r\n"),
            zip_len,
            "wrong range",
        ),
        (
            "206 Partial Content",
            format!("Content-Range: bytes 0-{end}/{}\r\n", zip_len + 1),
            zip_len,
            "wrong total",
        ),
        (
            "206 Partial Content",
            valid.clone(),
            zip_len - 1,
            "short body",
        ),
        ("206 Partial Content", valid, zip_len + 1, "long body"),
    ];
    for (status, headers, body_len, label) in cases {
        let mut body = zip_data.clone();
        body.resize(body_len as usize, 0);
        let result = fetch_mock_zip_preview(zip_len, move |_| {
            (status.to_owned(), headers.clone(), body.clone())
        })
        .await;
        assert!(
            matches!(result, Err(CoreError::Network(_))),
            "{label}: {result:?}"
        );
    }
}

#[tokio::test]
async fn zip_preview_validates_separate_central_directory_range() {
    // ZIP_TAIL_READ_BYTES 已提升至 72 KiB（覆盖 64 KiB 注释 + EOCD + ZIP64 记录），
    // 这里使用两条约 40 KiB 文件名使 Central Directory 总长 > 72 KiB，确保触发独立 CD Range 请求。
    let large_name = "a".repeat(40 * 1024);
    let prefix_len = 1024;
    let (zip_data, zip_len) = build_mock_zip_with_prefix(
        prefix_len,
        &[(&large_name, 32), (&large_name.replace('a', "b"), 64)],
    );
    let cd_end = zip_data.len() - 22;
    let tail_start = zip_data.len() - 72 * 1024;
    let cd = zip_data[prefix_len..cd_end].to_vec();
    let tail = zip_data[tail_start..].to_vec();

    for cd_status in ["206 Partial Content", "200 OK"] {
        let cd = cd.clone();
        let tail = tail.clone();
        let result = fetch_mock_zip_preview(zip_len, move |req| {
            let last_byte = zip_len - 1;
            let tail_range = format!("range: bytes={tail_start}-{last_byte}");
            if req.lines().any(|line| line == tail_range) {
                return (
                    "206 Partial Content".to_owned(),
                    format!("Content-Range: bytes {tail_start}-{last_byte}/{zip_len}\r\n"),
                    tail.clone(),
                );
            }
            let cd_last = cd_end - 1;
            let cd_range = format!("range: bytes={prefix_len}-{cd_last}");
            assert!(req.lines().any(|line| line == cd_range));
            (
                cd_status.to_owned(),
                format!("Content-Range: bytes {prefix_len}-{cd_last}/{zip_len}\r\n"),
                cd.clone(),
            )
        })
        .await;

        if cd_status == "206 Partial Content" {
            let FilePreview::Archive {
                entries,
                total_entries,
            } = result.expect("ZIP preview")
            else {
                panic!("expected archive preview");
            };
            assert_eq!(total_entries, 2);
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[1].size_bytes, 64);
        } else {
            assert!(matches!(result, Err(CoreError::Network(_))), "{result:?}");
        }
    }
}

#[tokio::test]
async fn original_image_preview_uses_locatedownload() {
    let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&640_u32.to_be_bytes());
    png.extend_from_slice(&480_u32.to_be_bytes());
    let png_clone = png.clone();

    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            assert!(first_line.contains("method=locatedownload"));
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/orig/photo.png","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /orig/photo.png ") {
            return (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                png_clone.clone(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(108),
        name: "photo.png".to_owned(),
        path: RemotePath::try_new("/photo.png").expect("valid path"),
        is_dir: false,
        category: FileCategory::Image,
        size_bytes: png.len() as u64,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let preview = fetch_file_preview(
        &client,
        &endpoints,
        &auth,
        &entry,
        PreviewMode::OriginalImage,
        false,
    )
    .await
    .expect("original image preview");

    match preview {
        FilePreview::Image {
            bytes,
            format,
            is_thumbnail,
            natural_size,
        } => {
            assert!(!is_thumbnail);
            assert_eq!(format, PreviewImageFormat::Png);
            assert_eq!(natural_size, Some((640, 480)));
            assert_eq!(bytes, png);
        }
        other => panic!("expected original image preview, got {other:?}"),
    }
}

#[tokio::test]
async fn large_original_image_uses_parallel_range_and_merges_bytes() {
    let total_size = 2 * 1024 * 1024 + 512_000;
    let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&2560_u32.to_be_bytes());
    png.extend_from_slice(&1440_u32.to_be_bytes());
    png.resize(total_size, 0x5A);
    let png_arc = Arc::new(png.clone());

    let range_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let range_hits_srv = Arc::clone(&range_hits);

    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/orig/big.png","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /orig/big.png ") {
            let req_lower = req.to_ascii_lowercase();
            if let Some(range_line) = req_lower.lines().find(|l| l.starts_with("range: bytes="))
                && let Some(spec) = range_line.strip_prefix("range: bytes=")
                && let Some((s, e)) = spec.trim().split_once('-')
                && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                && start <= end
                && end < png_arc.len()
            {
                range_hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let slice = png_arc[start..=end].to_vec();
                return (
                    "206 Partial Content".to_owned(),
                    "Content-Type: image/png\r\n".to_owned(),
                    slice,
                );
            }
            return (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                png_arc.as_ref().clone(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(209),
        name: "big_wallpaper.png".to_owned(),
        path: RemotePath::try_new("/big_wallpaper.png").expect("valid path"),
        is_dir: false,
        category: FileCategory::Image,
        size_bytes: total_size as u64,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let preview = fetch_file_preview(
        &client,
        &endpoints,
        &auth,
        &entry,
        PreviewMode::OriginalImage,
        false,
    )
    .await
    .expect("large original image preview");

    // 2.5 MiB 位于 [512 KiB, 4 MiB) 档位，切分为 4 路 HTTP/1.1 并发 Range。
    assert_eq!(range_hits.load(std::sync::atomic::Ordering::SeqCst), 4);
    match preview {
        FilePreview::Image {
            bytes,
            format,
            is_thumbnail,
            natural_size,
        } => {
            assert!(!is_thumbnail);
            assert_eq!(format, PreviewImageFormat::Png);
            assert_eq!(natural_size, Some((2560, 1440)));
            assert_eq!(bytes.len(), total_size);
            assert_eq!(bytes, png);
        }
        other => panic!("expected image preview, got {other:?}"),
    }
}

#[tokio::test]
async fn parallel_range_hedges_to_fast_backup_node_when_primary_stalls() {
    let total_size = 1024 * 1024;
    let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&1920_u32.to_be_bytes());
    png.extend_from_slice(&1080_u32.to_be_bytes());
    png.resize(total_size, 0x3C);
    let png_arc = Arc::new(png.clone());

    let fast_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fast_hits_srv = Arc::clone(&fast_hits);

    // 主节点监听端口（每个分片故意延迟 1300ms 触发 1000ms 对冲）。
    let slow_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind slow");
    let slow_addr = slow_listener.local_addr().expect("slow addr");
    let slow_png = Arc::clone(&png_arc);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = slow_listener.accept().await {
            let data = Arc::clone(&slow_png);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let req_lower = req.to_ascii_lowercase();
                tokio::time::sleep(Duration::from_millis(2000)).await;
                let slice = if let Some(range_line) =
                    req_lower.lines().find(|l| l.starts_with("range: bytes="))
                    && let Some(spec) = range_line.strip_prefix("range: bytes=")
                    && let Some((s, e)) = spec.trim().split_once('-')
                    && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                    && start <= end
                    && end < data.len()
                {
                    data[start..=end].to_vec()
                } else {
                    data.as_ref().clone()
                };
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&slice).await;
            });
        }
    });

    // 备节点监听不同 IPv4 回环地址（127.0.0.2 vs 127.0.0.1），规避 Windows localhost IPv6 偏移。
    let fast_listener = TcpListener::bind("127.0.0.2:0").await.expect("bind fast");
    let fast_addr = fast_listener.local_addr().expect("fast addr");
    let fast_png = Arc::clone(&png_arc);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = fast_listener.accept().await {
            let data = Arc::clone(&fast_png);
            let hits = Arc::clone(&fast_hits_srv);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let req_lower = req.to_ascii_lowercase();
                if let Some(range_line) = req_lower.lines().find(|l| l.starts_with("range: bytes="))
                    && let Some(spec) = range_line.strip_prefix("range: bytes=")
                    && let Some((s, e)) = spec.trim().split_once('-')
                    && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                    && start <= end
                    && end < data.len()
                {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let slice = data[start..=end].to_vec();
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&slice).await;
                }
            });
        }
    });

    let slow_url = format!("http://127.0.0.1:{}/orig/slow.png", slow_addr.port());
    let fast_url = format!("http://127.0.0.2:{}/orig/fast.png", fast_addr.port());
    let base = spawn_preview_mock(move |req, _| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{slow_url}","encrypt":0}},{{"url":"{fast_url}","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let tracker = Arc::new(pandesk_core::CdnHostTracker::new());
    let client = pandesk_core::build_http1_client(None, false, None).expect("build http1 client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(210),
        name: "hedge_test.png".to_owned(),
        path: RemotePath::try_new("/hedge_test.png").expect("valid path"),
        is_dir: false,
        category: FileCategory::Image,
        size_bytes: total_size as u64,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let preview = pandesk_core::fetch_file_preview_with_tracker(
        &client,
        &endpoints,
        &auth,
        &entry,
        PreviewMode::OriginalImage,
        false,
        Some(&tracker),
    )
    .await
    .expect("hedged preview must succeed");

    assert!(
        fast_hits.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "backup node should be hit by hedge"
    );
    match preview {
        FilePreview::Image { bytes, .. } => {
            assert_eq!(bytes, png);
        }
        other => panic!("expected image preview, got {other:?}"),
    }
}

#[tokio::test]
async fn fake_gbk_doc_uses_local_text_preview_instead_of_garbled_thumb() {
    let gbk_doc: &[u8] = b"\xCA\xB5\xCF\xB0\xB1\xA8\xB8\xE6\r\n(1)OK";
    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/cdn/fake.doc","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /cdn/fake.doc ") {
            return (
                "206 Partial Content".to_owned(),
                "Content-Type: application/octet-stream\r\n".to_owned(),
                gbk_doc.to_vec(),
            );
        }
        if first_line.starts_with("GET /thumb/garbled.png ") {
            panic!("fake plain-text .doc should not fetch garbled cloud thumbnail");
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(301),
        name: "实习报告.doc".to_owned(),
        path: RemotePath::try_new("/实习报告.doc").expect("valid path"),
        is_dir: false,
        category: FileCategory::Document,
        size_bytes: gbk_doc.len() as u64,
        modified_at: 0,
        md5: None,
        thumb_url: Some(format!("{base}/thumb/garbled.png")),
        is_encrypted: false,
    };

    let preview = fetch_file_preview(&client, &endpoints, &auth, &entry, PreviewMode::Auto, false)
        .await
        .expect("fake doc preview should succeed");

    match preview {
        FilePreview::Text {
            content,
            truncated,
            total_bytes,
        } => {
            assert_eq!(content, "实习报告\n(1)OK");
            assert!(!truncated);
            assert_eq!(total_bytes, gbk_doc.len() as u64);
        }
        other => panic!("expected text preview for fake gbk doc, got {other:?}"),
    }
}

#[tokio::test]
async fn real_ole_doc_falls_back_to_thumbnail_preview() {
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    let png_resp = png_bytes.clone();
    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/cdn/real.doc","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /cdn/real.doc ") {
            let ole_header = [0xD0_u8, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0];
            return (
                "206 Partial Content".to_owned(),
                "Content-Type: application/msword\r\n".to_owned(),
                ole_header.to_vec(),
            );
        }
        if first_line.starts_with("GET /thumb/doc.png ") {
            return (
                "200 OK".to_owned(),
                "Content-Type: image/png\r\n".to_owned(),
                png_resp.clone(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(302),
        name: "正式文档.doc".to_owned(),
        path: RemotePath::try_new("/正式文档.doc").expect("valid path"),
        is_dir: false,
        category: FileCategory::Document,
        size_bytes: 16_384,
        modified_at: 0,
        md5: None,
        thumb_url: Some(format!("{base}/thumb/doc.png")),
        is_encrypted: false,
    };

    let preview = fetch_file_preview(&client, &endpoints, &auth, &entry, PreviewMode::Auto, false)
        .await
        .expect("real doc preview should fall back to thumbnail");

    match preview {
        FilePreview::Image {
            bytes,
            format,
            is_thumbnail,
            ..
        } => {
            assert_eq!(bytes, png_bytes);
            assert_eq!(format, PreviewImageFormat::Png);
            assert!(is_thumbnail);
        }
        other => panic!("expected thumbnail image preview for real ole doc, got {other:?}"),
    }
}

#[tokio::test]
async fn zip64_preview_fails_over_across_cdn_nodes() {
    let name = "开发板/readme.txt";
    let name_bytes = name.as_bytes();
    let mut cd = Vec::new();
    cd.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
    cd.extend_from_slice(&45_u16.to_le_bytes());
    cd.extend_from_slice(&45_u16.to_le_bytes());
    cd.extend_from_slice(&0x0800_u16.to_le_bytes()); // UTF-8
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u32.to_le_bytes());
    cd.extend_from_slice(&128_u32.to_le_bytes());
    cd.extend_from_slice(&256_u32.to_le_bytes());
    cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u16.to_le_bytes());
    cd.extend_from_slice(&0_u32.to_le_bytes());
    cd.extend_from_slice(&0_u32.to_le_bytes());
    cd.extend_from_slice(name_bytes);

    let cd_size = cd.len() as u64;
    let cd_offset = 0_u64;
    let z64_eocd_offset = cd_size;

    let mut archive = cd;
    // ZIP64 EOCD Record (56 bytes)
    archive.extend_from_slice(&[0x50, 0x4B, 0x06, 0x06]);
    archive.extend_from_slice(&44_u64.to_le_bytes());
    archive.extend_from_slice(&45_u16.to_le_bytes());
    archive.extend_from_slice(&45_u16.to_le_bytes());
    archive.extend_from_slice(&0_u32.to_le_bytes());
    archive.extend_from_slice(&0_u32.to_le_bytes());
    archive.extend_from_slice(&1_u64.to_le_bytes());
    archive.extend_from_slice(&1_u64.to_le_bytes());
    archive.extend_from_slice(&cd_size.to_le_bytes());
    archive.extend_from_slice(&cd_offset.to_le_bytes());
    // ZIP64 EOCD Locator (20 bytes)
    archive.extend_from_slice(&[0x50, 0x4B, 0x06, 0x07]);
    archive.extend_from_slice(&0_u32.to_le_bytes());
    archive.extend_from_slice(&z64_eocd_offset.to_le_bytes());
    archive.extend_from_slice(&1_u32.to_le_bytes());
    // Standard EOCD with ZIP64 sentinels (22 bytes)
    archive.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    archive.extend_from_slice(&0_u16.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes());
    archive.extend_from_slice(&u16::MAX.to_le_bytes());
    archive.extend_from_slice(&u16::MAX.to_le_bytes());
    archive.extend_from_slice(&u32::MAX.to_le_bytes());
    archive.extend_from_slice(&u32::MAX.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes());

    let total_len = archive.len() as u64;
    let archive_clone = archive.clone();

    let base = spawn_preview_mock(move |req, base_url| {
        let first_line = req.lines().next().unwrap_or("");
        if first_line.starts_with("POST /rest/2.0/pcs/file?") {
            let body = format!(
                r#"{{"errno":0,"urls":[{{"url":"{base_url}/bad/big.zip","encrypt":0}},{{"url":"{base_url}/good/big.zip","encrypt":0}}]}}"#
            );
            return (
                "200 OK".to_owned(),
                "Content-Type: application/json\r\n".to_owned(),
                body.into_bytes(),
            );
        }
        if first_line.starts_with("GET /bad/big.zip ") {
            return (
                "502 Bad Gateway".to_owned(),
                "Content-Type: text/plain\r\n".to_owned(),
                b"node down".to_vec(),
            );
        }
        if first_line.starts_with("GET /good/big.zip ") {
            let last = total_len - 1;
            return (
                "206 Partial Content".to_owned(),
                format!("Content-Range: bytes 0-{last}/{total_len}\r\n"),
                archive_clone.clone(),
            );
        }
        (
            "404 Not Found".to_owned(),
            "Content-Type: text/plain\r\n".to_owned(),
            b"not found".to_vec(),
        )
    })
    .await;

    let client = build_http_client(None, false, None).expect("build client");
    let endpoints = BaiduEndpoints::with_base_url(&base);
    let bduss = SecretString::new("MOCK_BDUSS");
    let auth = PreviewAuth {
        uid: 20001,
        bduss: &bduss,
        stoken: None,
    };
    let entry = FileEntry {
        fs_id: FsId::new(909),
        name: "开发板资料.zip".to_owned(),
        path: RemotePath::try_new("/开发板资料.zip").expect("valid path"),
        is_dir: false,
        category: FileCategory::Archive,
        size_bytes: total_len,
        modified_at: 0,
        md5: None,
        thumb_url: None,
        is_encrypted: false,
    };

    let preview = fetch_file_preview(&client, &endpoints, &auth, &entry, PreviewMode::Auto, false)
        .await
        .expect("zip64 failover should succeed");
    let FilePreview::Archive {
        entries,
        total_entries,
    } = preview
    else {
        panic!("expected archive preview, got {preview:?}");
    };
    assert_eq!(total_entries, 1);
    assert_eq!(entries[0].name, "开发板/readme.txt");
    assert_eq!(entries[0].size_bytes, 256);
}
