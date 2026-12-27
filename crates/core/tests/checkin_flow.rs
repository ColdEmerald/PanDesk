//! 百度网盘每日签到、成长值查询与每日答题任务 Mock HTTP 集成测试。

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::MemoryCredentialStore;
use serde_json::Value;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

async fn spawn_server<F>(handler: F) -> String
where
    F: Fn(&str) -> (String, String, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("mock addr");
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]);
                let first_line = text.lines().next().unwrap_or("");
                let (status, extra_headers, resp_body) = handler(first_line);
                let resp_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(resp_head.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    format!("http://{addr}")
}

fn json_ok(value: Value) -> (String, String, Vec<u8>) {
    (
        "200 OK".to_owned(),
        "Content-Type: application/json\r\n".to_owned(),
        value.to_string().into_bytes(),
    )
}

fn common_auth_response(first_line: &str) -> Option<(String, String, Vec<u8>)> {
    if first_line.contains("/rest/2.0/membership/user/info") {
        return Some(json_ok(json!({
            "errno": 0,
            "user_info": {
                "uk": 20002,
                "username": "MockCheckinUser",
                "is_svip": 1,
                "is_vip": 1
            }
        })));
    }
    if first_line.contains("/disk/home") {
        return Some((
            "200 OK".to_owned(),
            "Content-Type: text/html\r\nSet-Cookie: PANPSC=mock_panpsc; Path=/\r\n".to_owned(),
            b"<html></html>".to_vec(),
        ));
    }
    if first_line.contains("/api/loginStatus") {
        return Some(json_ok(json!({
            "errno": 0,
            "login_info": {
                "bdstoken": "mock_bdstoken_xyz"
            }
        })));
    }
    if first_line.contains("/api/quota") {
        return Some(json_ok(json!({
            "errno": 0,
            "total": 20_000_000_000_u64,
            "used": 2_000_000_000_u64
        })));
    }
    None
}

async fn login_mock_service(base_url: &str) -> AuthService {
    let store = Arc::new(MemoryCredentialStore::default());
    let endpoints = BaiduEndpoints::with_base_url(base_url);
    let service =
        AuthService::with_options(store, endpoints, None, false, Duration::from_millis(20));
    service
        .import_cookie("BDUSS=mock_bduss_checkin_001; STOKEN=mock_stoken_checkin_001")
        .await
        .expect("import mock cookie");
    service
}

#[tokio::test]
async fn daily_checkin_repeat_and_growth_info_flow() {
    let signin_calls = Arc::new(AtomicUsize::new(0));
    let signin_calls_bg = Arc::clone(&signin_calls);
    let base_url = spawn_server(move |first_line| {
        if let Some(resp) = common_auth_response(first_line) {
            return resp;
        }
        if first_line.contains("/rest/2.0/membership/level") && first_line.contains("method=signin")
        {
            let count = signin_calls_bg.fetch_add(1, Ordering::SeqCst);
            if count == 0 {
                return json_ok(json!({
                    "error_code": 0,
                    "points": 15
                }));
            }
            return json_ok(json!({
                "error_code": 421001,
                "error_msg": "repeat signin today"
            }));
        }
        if first_line.contains("/rest/2.0/membership/user") && first_line.contains("method=query") {
            return json_ok(json!({
                "error_code": 0,
                "level_info": {
                    "current_level": 6,
                    "current_value": 12345,
                    "level_msg": "距离 V7 还需 2000 成长值"
                }
            }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;

    let first = service
        .checkin_active_account()
        .await
        .expect("first checkin");
    assert!(first.signed_in);
    assert!(!first.already_signed_today);
    assert_eq!(first.gained_points, Some(15));
    assert!(first.message.contains("15"));
    let growth = first.growth.expect("growth info");
    assert_eq!(growth.current_level, Some(6));
    assert_eq!(growth.current_value, Some(12345));

    let second = service
        .checkin_active_account()
        .await
        .expect("repeat checkin");
    assert!(second.signed_in);
    assert!(second.already_signed_today);
    assert_eq!(second.message, "今日已签到");
}

#[tokio::test]
async fn daily_question_task_and_combined_daily_tasks_flow() {
    let base_url = spawn_server(|first_line| {
        if let Some(resp) = common_auth_response(first_line) {
            return resp;
        }
        if first_line.contains("/rest/2.0/membership/level") {
            return json_ok(json!({ "error_code": 0, "points": 10 }));
        }
        if first_line.contains("/rest/2.0/membership/user") && first_line.contains("method=query") {
            return json_ok(json!({
                "current_level": 5,
                "current_value": 8888
            }));
        }
        if first_line.contains("/act/v2/membergrowv2/getdailyquestion") {
            return json_ok(json!({
                "ask_id": 7766,
                "answer": 2
            }));
        }
        if first_line.contains("/act/v2/membergrowv2/answerquestion") {
            assert!(first_line.contains("ask_id=7766"));
            assert!(first_line.contains("answer=2"));
            return json_ok(json!({
                "errno": 0,
                "score": 5,
                "show_msg": "回答正确"
            }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;
    let summary = service
        .run_active_daily_tasks(true)
        .await
        .expect("daily tasks");
    assert!(summary.checkin.signed_in);
    assert_eq!(summary.checkin.gained_points, Some(10));
    let q = summary.question.expect("question outcome");
    assert!(q.succeeded);
    assert_eq!(q.gained_score, Some(5));
    assert!(q.message.contains("5"));
    assert_eq!(
        summary.growth.as_ref().and_then(|g| g.current_value),
        Some(8888)
    );
}

#[tokio::test]
async fn daily_question_limit_9502_maps_to_completed() {
    let base_url = spawn_server(|first_line| {
        if let Some(resp) = common_auth_response(first_line) {
            return resp;
        }
        if first_line.contains("/act/v2/membergrowv2/getdailyquestion") {
            return json_ok(json!({
                "ask_id": 8801,
                "answer": 1
            }));
        }
        if first_line.contains("/act/v2/membergrowv2/answerquestion") {
            return json_ok(json!({
                "errno": 9502,
                "show_msg": "ask answer num exceeded limit"
            }));
        }
        json_ok(json!({ "errno": -1 }))
    })
    .await;

    let service = login_mock_service(&base_url).await;
    let outcome = service
        .run_active_daily_question()
        .await
        .expect("9502 should map cleanly");
    assert!(outcome.succeeded);
    assert_eq!(outcome.message, "今日答题已完成");
}
