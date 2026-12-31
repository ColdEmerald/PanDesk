//! 本地回环视频流代理（Range 拖放、HEAD 探测、非法 Token 拦截）端到端集成测试。

use std::sync::Arc;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::LocalStreamProxy;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

async fn spawn_stream_mock_cdn(video_bytes: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stream mock");
    let addr = listener.local_addr().expect("mock addr");
    let base = format!("http://{addr}");
    let base_for_srv = base.clone();
    let data_arc = Arc::new(video_bytes);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let base_c = base_for_srv.clone();
            let data = Arc::clone(&data_arc);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                while let Ok(n) = socket.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let first_line = text.lines().next().unwrap_or("");

                if first_line.contains("/rest/2.0/membership/user/info") {
                    let body = r#"{"errno":0,"user_info":{"uk":60001,"username":"video_user","is_svip":1},"total":1073741824,"used":0}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else if first_line.contains("/rest/2.0/pcs/file") {
                    let url = format!("{base_c}/cdn/demo.mp4");
                    let body = serde_json::json!({ "urls": [{ "url": url }] }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else if first_line.contains("/cdn/demo.mp4") {
                    let is_head = first_line.starts_with("HEAD ");
                    let total = data.len();
                    let range = text.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("range") {
                            Some(v.trim().to_owned())
                        } else {
                            None
                        }
                    });
                    if let Some(r) = range
                        && let Some(spec) = r.strip_prefix("bytes=")
                        && let Some((s, e)) = spec.split_once('-')
                    {
                        let start: usize = s.parse().unwrap_or(0);
                        let end: usize = if e.is_empty() {
                            total.saturating_sub(1)
                        } else {
                            e.parse::<usize>().unwrap_or(total - 1).min(total - 1)
                        };
                        let slice = &data[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        if !is_head {
                            let _ = socket.write_all(slice).await;
                        }
                    } else {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        if !is_head {
                            let _ = socket.write_all(&data).await;
                        }
                    }
                }
            });
        }
    });

    base
}

#[tokio::test]
async fn stream_proxy_supports_range_seeking_head_and_rejects_bad_token() {
    let payload: Vec<u8> = (0..1024_u32).map(|i| (i % 251) as u8).collect();
    let base = spawn_stream_mock_cdn(payload.clone()).await;

    let store = Arc::new(MemoryCredentialStore::default());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(50),
    ));
    let _ = auth
        .import_cookie("BDUSS=STREAM_BDUSS; STOKEN=STREAM_STOKEN")
        .await
        .expect("login");

    let proxy = LocalStreamProxy::new(Arc::clone(&auth));
    let stream_url = proxy
        .register_stream(
            RemotePath::try_new("/视频/演示电影.mp4").expect("path"),
            "演示电影.mp4".to_owned(),
        )
        .await
        .expect("register stream");

    let client = reqwest::Client::new();

    // 1. HEAD 探测返回完整长度与视频 MIME。
    let head_resp = client.head(&stream_url).send().await.expect("head");
    assert_eq!(head_resp.status().as_u16(), 200);
    assert_eq!(
        head_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("1024")
    );

    // 2. Range 拖动请求返回精确的 206 字节切片。
    let range_resp = client
        .get(&stream_url)
        .header("Range", "bytes=100-199")
        .send()
        .await
        .expect("range get");
    assert_eq!(range_resp.status().as_u16(), 206);
    let body = range_resp.bytes().await.expect("read body");
    assert_eq!(body.as_ref(), &payload[100..=199]);

    // 3. 伪造 Token 返回 404。
    let base_prefix = stream_url.split("/stream/").next().expect("prefix");
    let bad_resp = client
        .get(format!("{base_prefix}/stream/invalidtoken/demo.mp4"))
        .send()
        .await
        .expect("bad token");
    assert_eq!(bad_resp.status().as_u16(), 404);
}

#[tokio::test]
async fn stream_proxy_slices_open_ended_range_when_cdn_rejects_unbounded_with_403() {
    let payload: Vec<u8> = (0..1024_u32).map(|i| (i % 197) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind strict mock");
    let addr = listener.local_addr().expect("strict addr");
    let base = format!("http://{addr}");
    let base_for_srv = base.clone();
    let data_arc = Arc::new(payload.clone());

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let base_c = base_for_srv.clone();
            let data = Arc::clone(&data_arc);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 4096];
                while let Ok(n) = socket.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let first_line = text.lines().next().unwrap_or("");

                if first_line.contains("/rest/2.0/membership/user/info") {
                    let body = r#"{"errno":0,"user_info":{"uk":60002,"username":"strict_user","is_svip":1},"total":1073741824,"used":0}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else if first_line.contains("/rest/2.0/pcs/file") {
                    let url = format!("{base_c}/cdn/strict.mp4");
                    let body = serde_json::json!({ "urls": [{ "url": url }] }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                } else if first_line.contains("/cdn/strict.mp4") {
                    let range = text.lines().find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("range") {
                            Some(v.trim().to_owned())
                        } else {
                            None
                        }
                    });
                    // 模拟真实百度 P2SP CDN：拒绝无 Range 或开放式 Range（bytes=0-），仅放行有界 Range。
                    let Some(r) = range else {
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    };
                    let Some(spec) = r.strip_prefix("bytes=") else {
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    };
                    let Some((s, e)) = spec.split_once('-') else {
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    };
                    if e.is_empty() {
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        return;
                    }
                    let start: usize = s.parse().unwrap_or(0);
                    let total = data.len();
                    let end: usize = e.parse::<usize>().unwrap_or(total - 1).min(total - 1);
                    let slice = &data[start..=end];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(slice).await;
                }
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::default());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(50),
    ));
    let _ = auth
        .import_cookie("BDUSS=STRICT_BDUSS; STOKEN=STRICT_STOKEN")
        .await
        .expect("login");

    let proxy = LocalStreamProxy::new(Arc::clone(&auth));
    let stream_url = proxy
        .register_stream(
            RemotePath::try_new("/视频/严格节点.mp4").expect("path"),
            "严格节点.mp4".to_owned(),
        )
        .await
        .expect("register stream");

    let client = reqwest::Client::new();
    let resp = client
        .get(&stream_url)
        .header("Range", "bytes=0-")
        .send()
        .await
        .expect("open ended range");
    assert_eq!(resp.status().as_u16(), 206);
    assert_eq!(
        resp.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-1023/1024")
    );
    let body = resp.bytes().await.expect("body");
    assert_eq!(body.as_ref(), payload.as_slice());
}

#[tokio::test]
async fn stream_proxy_serves_playlist_api_and_episode_switching() {
    let payload: Vec<u8> = (0..1024_u32).map(|i| (i % 173) as u8).collect();
    let base = spawn_stream_mock_cdn(payload.clone()).await;

    let store = Arc::new(MemoryCredentialStore::default());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(50),
    ));
    let _ = auth
        .import_cookie("BDUSS=PLAYLIST_BDUSS; STOKEN=PLAYLIST_STOKEN")
        .await
        .expect("login");

    let proxy = LocalStreamProxy::new(Arc::clone(&auth));
    let ep1 = pandesk_core::StreamPlaylistItem {
        remote_path: RemotePath::try_new("/课程/第1讲.mp4").expect("p1"),
        file_name: "第1讲.mp4".to_owned(),
        size_bytes: 1024,
    };
    let ep2 = pandesk_core::StreamPlaylistItem {
        remote_path: RemotePath::try_new("/课程/第2讲.mp4").expect("p2"),
        file_name: "第2讲.mp4".to_owned(),
        size_bytes: 1024,
    };
    let (player_url, _stream_url) = proxy
        .register_player_playlist(
            ep1.remote_path.clone(),
            ep1.file_name.clone(),
            vec![ep1, ep2],
        )
        .await
        .expect("register playlist");

    let (origin, token) = player_url.split_once("/player/").expect("player url");
    let client = reqwest::Client::new();

    // 1. 拉取选集列表 JSON，确认不含敏感凭据且包含两集。
    let api_resp = client
        .get(format!("{origin}/api/playlist/{token}"))
        .send()
        .await
        .expect("playlist api");
    assert_eq!(api_resp.status().as_u16(), 200);
    let json: serde_json::Value = api_resp.json().await.expect("playlist json");
    assert_eq!(json["currentIndex"].as_u64(), Some(0));
    let items = json["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2);
    let ep2_stream = items[1]["streamUrl"].as_str().expect("ep2 url");
    assert!(!ep2_stream.contains("BDUSS"));

    // 2. 通过选集路由懒加载并读取第 2 集的 Range 切片。
    let ep2_resp = client
        .get(format!("{origin}{ep2_stream}"))
        .header("Range", "bytes=64-127")
        .send()
        .await
        .expect("ep2 range");
    assert_eq!(ep2_resp.status().as_u16(), 206);
    let slice = ep2_resp.bytes().await.expect("ep2 bytes");
    assert_eq!(slice.as_ref(), &payload[64..=127]);
}

#[tokio::test]
async fn stream_proxy_prefetches_head_and_tail_and_hedges_slow_primary() {
    fn parse_mock_range(req: &str, total: usize) -> (usize, usize) {
        for line in req.lines() {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("range")
                && let Some(spec) = v.trim().strip_prefix("bytes=")
                && let Some((s, e)) = spec.split_once('-')
            {
                let start = s.trim().parse::<usize>().unwrap_or(0);
                let end = e
                    .trim()
                    .parse::<usize>()
                    .unwrap_or(total.saturating_sub(1))
                    .min(total.saturating_sub(1));
                return (start, end);
            }
        }
        (0, total.saturating_sub(1))
    }

    // 超过 2 MiB 以便覆盖首块 (chunk 0) 与尾块 (moov tail chunk) 预取及对冲竞速。
    let total_len: usize = 2 * 1024 * 1024 + 4096;
    let payload: Vec<u8> = (0..total_len).map(|i| (i % 251) as u8).collect();

    // 慢主节点（127.0.0.1）：延迟 1500ms 后才返回。
    let slow_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow primary");
    let slow_port = slow_listener.local_addr().expect("slow addr").port();
    let slow_data = payload.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = slow_listener.accept().await else {
                break;
            };
            let data = slow_data.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let (start, end) = parse_mock_range(&req, data.len());
                tokio::time::sleep(Duration::from_millis(1500)).await;
                let total = data.len();
                let len = end - start + 1;
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&data[start..=end]).await;
            });
        }
    });

    // 快备用节点（localhost，异主 host）：瞬间返回。
    let fast_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fast backup");
    let fast_port = fast_listener.local_addr().expect("fast addr").port();
    let fast_data = payload.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = fast_listener.accept().await else {
                break;
            };
            let data = fast_data.clone();
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let (start, end) = parse_mock_range(&req, data.len());
                let total = data.len();
                let len = end - start + 1;
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&data[start..=end]).await;
            });
        }
    });

    // API Mock：返回主（127.0.0.1 慢）与备（localhost 快）双候选节点。
    let api_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind api");
    let api_addr = api_listener.local_addr().expect("api addr");
    let api_base = format!("http://{api_addr}");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = api_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let body = if first_line.contains("method=locatedownload") {
                    format!(
                        r#"{{"errno":0,"urls":[{{"url":"http://127.0.0.1:{slow_port}/file/video.mp4","encrypt":0}},{{"url":"http://localhost:{fast_port}/file/video.mp4","encrypt":0}}]}}"#
                    )
                } else {
                    r#"{"errno":0,"user_info":{"uk":60001,"username":"video_user","is_svip":1},"total":1073741824,"used":0}"#.to_owned()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::default());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&api_base),
        None,
        false,
        Duration::from_millis(50),
    ));
    let _ = auth
        .import_cookie("BDUSS=HEDGE_BDUSS; STOKEN=HEDGE_STOKEN")
        .await
        .expect("login");

    let proxy = LocalStreamProxy::new(Arc::clone(&auth));
    let (stream_url, _token) = proxy
        .register_stream_with_size(
            RemotePath::try_new("/视频/对冲测试.mp4").expect("path"),
            "对冲测试.mp4".to_owned(),
            Some(total_len as u64),
        )
        .await
        .expect("register stream with size");

    let client = reqwest::Client::new();
    let started = std::time::Instant::now();
    // 1. 首部 512 字节应在 700ms 对冲竞速内由快节点返回（< 1.3s）。
    let head_resp = client
        .get(&stream_url)
        .header("Range", "bytes=0-511")
        .send()
        .await
        .expect("head range");
    assert_eq!(head_resp.status().as_u16(), 206);
    let head_bytes = head_resp.bytes().await.expect("head bytes");
    assert_eq!(head_bytes.as_ref(), &payload[0..512]);
    assert!(
        started.elapsed() < Duration::from_millis(1300),
        "expected hedged response < 1300ms, got {:?}",
        started.elapsed()
    );

    // 2. 尾部 moov 区域切片精确无误。
    let tail_start = total_len - 256;
    let tail_resp = client
        .get(&stream_url)
        .header("Range", format!("bytes={tail_start}-{}", total_len - 1))
        .send()
        .await
        .expect("tail range");
    assert_eq!(tail_resp.status().as_u16(), 206);
    let tail_bytes = tail_resp.bytes().await.expect("tail bytes");
    assert_eq!(tail_bytes.as_ref(), &payload[tail_start..total_len]);
}
