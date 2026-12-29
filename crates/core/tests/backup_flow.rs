//! 自动备份规则持久化、排除过滤、增量扫描与复用上传队列集成测试。

use std::fs;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AuthService;
use pandesk_core::BackupConfig;
use pandesk_core::BackupManager;
use pandesk_core::BackupMode;
use pandesk_core::BackupRule;
use pandesk_core::BackupRuleId;
use pandesk_core::BackupStatus;
use pandesk_core::BaiduEndpoints;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use pandesk_core::TransferStatus;
use pandesk_core::UploadConfig;
use pandesk_core::UploadManager;
use pandesk_core::default_exclude_patterns;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct CapturedReq {
    first_line: String,
}

async fn spawn_backup_mock_server() -> (String, Arc<Mutex<Vec<CapturedReq>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind backup mock");
    let addr = listener.local_addr().expect("mock addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_bg = Arc::clone(&captured);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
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
                let (head, _) = text
                    .split_once("\r\n\r\n")
                    .map_or((text.as_str(), ""), |(h, b)| (h, b));
                let first_line = head.lines().next().unwrap_or("").to_owned();
                captured_bg
                    .lock()
                    .expect("lock captured")
                    .push(CapturedReq {
                        first_line: first_line.clone(),
                    });

                let (status, headers, resp_body) = if first_line
                    .contains("/rest/2.0/membership/user/info")
                {
                    (
                            "200 OK",
                            "Content-Type: application/json\r\n",
                            br#"{"errno":0,"user_info":{"uk":30001,"username":"backup_user","is_svip":1},"total":1099511627776,"used":1024}"#.to_vec(),
                        )
                } else if first_line.contains("/disk/home") {
                    (
                        "200 OK",
                        "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n",
                        b"<html></html>".to_vec(),
                    )
                } else if first_line.contains("/api/loginStatus") {
                    (
                        "200 OK",
                        "Content-Type: application/json\r\n",
                        br#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#.to_vec(),
                    )
                } else if first_line.contains("/api/create") {
                    (
                        "200 OK",
                        "Content-Type: application/json\r\n",
                        br#"{"errno":0,"fs_id":5001,"path":"/PanDeskBackup","mtime":1700000500}"#
                            .to_vec(),
                    )
                } else if first_line.contains("/api/rapidupload") {
                    (
                            "200 OK",
                            "Content-Type: application/json\r\n",
                            br#"{"errno":0,"fs_id":9001,"path":"/PanDeskBackup/a.txt","mtime":1700000501}"#
                                .to_vec(),
                        )
                } else if first_line.contains("/api/precreate") {
                    (
                        "200 OK",
                        "Content-Type: application/json\r\n",
                        br#"{"errno":0,"return_type":1,"uploadid":"UP_BAK","block_list":[0]}"#
                            .to_vec(),
                    )
                } else if first_line.contains("/rest/2.0/pcs/superfile2") {
                    (
                        "200 OK",
                        "Content-Type: application/json\r\n",
                        br#"{"md5":"bak_part_md5"}"#.to_vec(),
                    )
                } else {
                    ("404 Not Found", "", Vec::new())
                };

                let head_str = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(head_str.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn backup_rule_incremental_scan_excludes_patterns_and_persists_baseline() {
    let (base, captured) = spawn_backup_mock_server().await;
    let store = Arc::new(MemoryCredentialStore::new());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let _ = auth
        .import_cookie("BDUSS=BACKUP_BDUSS; STOKEN=BACKUP_STOKEN")
        .await
        .expect("login mock");

    let temp = tempdir().expect("tempdir");
    let local_src = temp.path().join("docs");
    fs::create_dir_all(local_src.join("notes")).expect("create notes");
    fs::create_dir_all(local_src.join(".git")).expect("create .git");
    fs::write(local_src.join("readme.md"), b"hello pandesk").expect("write readme");
    fs::write(local_src.join("notes").join("chapter1.txt"), b"chapter 1").expect("write chapter1");
    fs::write(local_src.join("draft.tmp"), b"ignored tmp").expect("write tmp");
    fs::write(local_src.join(".git").join("HEAD"), b"ref: main").expect("write git");

    let uploads_path = temp.path().join("uploads.json");
    let backups_path = temp.path().join("backups.json");
    let upload_mgr = UploadManager::new(Arc::clone(&auth), uploads_path, UploadConfig::default());
    let backup_mgr = BackupManager::new(
        Arc::clone(&auth),
        Arc::clone(&upload_mgr),
        backups_path.clone(),
        BackupConfig {
            enabled: true,
            poll_interval_secs: 60,
        },
    );

    // 禁止备份到网盘根目录。
    let bad_rule = BackupRule {
        id: BackupRuleId::new(),
        name: "bad".to_owned(),
        account_id: None,
        local_dir: local_src.to_string_lossy().into_owned(),
        remote_dir: RemotePath::root(),
        mode: BackupMode::UploadOnly,
        encrypt: false,
        enabled: true,
        poll_interval_secs: 0,
        exclude_patterns: default_exclude_patterns(),
        status: BackupStatus::Idle,
        last_sync_at: None,
        last_synced_files: 0,
        total_tracked_files: 0,
        last_error: None,
    };
    assert!(backup_mgr.upsert_rule(bad_rule).is_err());

    // 创建合法备份规则。
    let rule = BackupRule {
        id: BackupRuleId::new(),
        name: "学习笔记".to_owned(),
        account_id: None,
        local_dir: local_src.to_string_lossy().into_owned(),
        remote_dir: RemotePath::try_new("/PanDeskBackup/Notes").expect("remote dir"),
        mode: BackupMode::UploadOnly,
        encrypt: false,
        enabled: true,
        poll_interval_secs: 120,
        exclude_patterns: default_exclude_patterns(),
        status: BackupStatus::Idle,
        last_sync_at: None,
        last_synced_files: 0,
        total_tracked_files: 0,
        last_error: None,
    };
    let saved = backup_mgr.upsert_rule(rule).expect("upsert rule");
    assert_eq!(saved.status, BackupStatus::Watching);

    // 第 1 次触发：应忽略 .tmp 和 .git，仅入队 readme.md 和 notes/chapter1.txt。
    let first = backup_mgr
        .trigger_rule_now(saved.id)
        .await
        .expect("first backup run");
    assert_eq!(first.scanned_files, 2);
    assert_eq!(first.enqueued_files, 2);
    assert_eq!(first.skipped_files, 0);

    // 等待上传任务通过秒传完成。
    for _ in 0..40 {
        let (tasks, _) = upload_mgr.snapshot();
        if tasks.len() == 2 && tasks.iter().all(|t| t.status == TransferStatus::Completed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let (tasks, _) = upload_mgr.snapshot();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t.status == TransferStatus::Completed));

    // 第 2 次触发：无变更，0 文件重复入队。
    let second = backup_mgr
        .trigger_rule_now(saved.id)
        .await
        .expect("second backup run");
    assert_eq!(second.scanned_files, 2);
    assert_eq!(second.enqueued_files, 0);
    assert_eq!(second.skipped_files, 2);

    // 修改 readme.md 内容大小，第 3 次触发应仅增量上传 1 个变更文件。
    fs::write(
        local_src.join("readme.md"),
        b"hello pandesk updated content!",
    )
    .expect("modify");
    let third = backup_mgr
        .trigger_rule_now(saved.id)
        .await
        .expect("third backup run");
    assert_eq!(third.scanned_files, 2);
    assert_eq!(third.enqueued_files, 1);
    assert_eq!(third.skipped_files, 1);

    // 确认云端创建目录请求涵盖 /PanDeskBackup、/PanDeskBackup/Notes、/PanDeskBackup/Notes/notes。
    let create_count = {
        let reqs = captured.lock().expect("lock reqs");
        reqs.iter()
            .filter(|r| r.first_line.contains("/api/create"))
            .count()
    };
    assert!(create_count >= 3);

    // 模拟应用重启：重新加载 backups.json，基线仍保持 2 个追踪文件且再次扫描为 0 入队。
    let reloaded = BackupManager::new(
        Arc::clone(&auth),
        Arc::clone(&upload_mgr),
        backups_path,
        BackupConfig {
            enabled: false,
            poll_interval_secs: 300,
        },
    );
    let rules = reloaded.rules();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].total_tracked_files, 2);
    assert_eq!(rules[0].status, BackupStatus::Idle);

    let after_restart = reloaded
        .trigger_rule_now(saved.id)
        .await
        .expect("run after restart");
    assert_eq!(after_restart.enqueued_files, 0);
    assert_eq!(after_restart.skipped_files, 2);

    // 暂停与删除规则。
    reloaded.toggle_rule(saved.id, false).expect("pause rule");
    assert_eq!(reloaded.rules()[0].status, BackupStatus::Paused);
    reloaded.remove_rule(saved.id).expect("remove rule");
    assert!(reloaded.rules().is_empty());
}
