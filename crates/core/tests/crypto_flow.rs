//! 端侧认证加密（AES-256-GCM / ChaCha20-Poly1305）、主密码库与加密上传/解密下载全链路集成测试。

use std::fs;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::BaiduEndpoints;
use pandesk_core::DownloadConfig;
use pandesk_core::DownloadManager;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::EncryptionConfig;
use pandesk_core::EncryptionVault;
use pandesk_core::FileCategory;
use pandesk_core::FileEntry;
use pandesk_core::FsId;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use pandesk_core::SecretString;
use pandesk_core::TransferStatus;
use pandesk_core::UploadConfig;
use pandesk_core::UploadManager;
use pandesk_core::VaultState;
use pandesk_core::decrypt_directory;
use pandesk_core::decrypt_file;
use pandesk_core::encrypt_directory;
use pandesk_core::encrypt_file;
use pandesk_core::encrypt_file_with_chunk_size;
use pandesk_core::inspect_encrypted_header;
use pandesk_core::is_encrypted_filename;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

#[test]
fn container_roundtrip_both_algorithms_and_rejects_tampering_truncation_wrong_pass() {
    let dir = tempdir().expect("tempdir");
    let src = dir.path().join("机密合同.pdf");
    // 超过 3 个 4 KiB 分块以充分验证多块流式加密、序号 AAD 与末块标记。
    let plain_data: Vec<u8> = (0..(4096 * 3 + 777)).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &plain_data).expect("write plain");
    let pass = SecretString::new("PanDesk-Strong-Pass-2026!");
    let wrong = SecretString::new("Wrong-Pass-2026!");

    for algo in [
        EncryptionAlgorithm::Aes256Gcm,
        EncryptionAlgorithm::ChaCha20Poly1305,
    ] {
        let enc = dir.path().join(format!("out-{algo:?}.pdesk"));
        let dec = dir.path().join(format!("dec-{algo:?}.pdf"));

        let enc_meta = encrypt_file_with_chunk_size(&src, &enc, &pass, algo, "机密合同.pdf", 4096)
            .expect("encrypt file");
        assert_eq!(enc_meta.original_size, plain_data.len() as u64);
        assert!(enc_meta.encrypted_size > enc_meta.original_size);

        let info = inspect_encrypted_header(&enc).expect("inspect header");
        assert_eq!(info.algorithm, algo);
        assert_eq!(info.original_size, plain_data.len() as u64);
        assert_eq!(info.chunk_size, 4096);

        // 正常解密还原完整内容与原始中文文件名。
        let dec_meta = decrypt_file(&enc, &dec, &pass).expect("decrypt file");
        assert_eq!(dec_meta.original_file_name, "机密合同.pdf");
        assert_eq!(dec_meta.original_size, plain_data.len() as u64);
        assert_eq!(fs::read(&dec).expect("read dec"), plain_data);

        // 错误密码必须拒绝解密。
        let bad_out = dir.path().join(format!("bad-{algo:?}.pdf"));
        assert!(decrypt_file(&enc, &bad_out, &wrong).is_err());
        assert!(!bad_out.exists());

        // 篡改密文最后 1 个字节必须校验失败。
        let tampered = dir.path().join(format!("tampered-{algo:?}.pdesk"));
        let mut raw = fs::read(&enc).expect("read enc");
        let last_idx = raw.len() - 1;
        raw[last_idx] ^= 0x01;
        fs::write(&tampered, &raw).expect("write tampered");
        assert!(decrypt_file(&tampered, &bad_out, &pass).is_err());
        assert!(!bad_out.exists());

        // 截断密文尾部必须校验失败。
        let truncated = dir.path().join(format!("trunc-{algo:?}.pdesk"));
        fs::write(&truncated, &raw[..raw.len() - 20]).expect("write trunc");
        assert!(decrypt_file(&truncated, &bad_out, &pass).is_err());
    }

    // 0 字节空文件加解密往返。
    let empty_src = dir.path().join("empty.txt");
    let empty_enc = dir.path().join("empty.txt.pdesk");
    let empty_dec = dir.path().join("empty_dec.txt");
    fs::write(&empty_src, b"").expect("write empty");
    encrypt_file(
        &empty_src,
        &empty_enc,
        &pass,
        EncryptionAlgorithm::Aes256Gcm,
        "empty.txt",
    )
    .expect("encrypt empty");
    let empty_meta = decrypt_file(&empty_enc, &empty_dec, &pass).expect("decrypt empty");
    assert_eq!(empty_meta.original_size, 0);
    assert_eq!(empty_meta.original_file_name, "empty.txt");
    assert!(fs::read(&empty_dec).expect("read empty dec").is_empty());
    assert!(is_encrypted_filename("report.pdf.pdesk"));
    assert!(!is_encrypted_filename("report.pdf"));
}

#[test]
fn vault_setup_unlock_lock_and_reload_lifecycle() {
    let dir = tempdir().expect("tempdir");
    let vault_path = dir.path().join("vault.json");
    let vault = EncryptionVault::new(vault_path.clone());
    assert_eq!(vault.state(), VaultState::Unconfigured);
    assert!(vault.active_passphrase().is_none());

    // 少于 8 位拒绝。
    assert!(vault.setup_passphrase("1234567").is_err());
    vault
        .setup_passphrase("MyVaultSecret#2026")
        .expect("setup vault");
    assert_eq!(vault.state(), VaultState::Unlocked);
    assert!(vault.active_passphrase().is_some());

    // 磁盘文件绝不包含明文密码。
    let disk = fs::read_to_string(&vault_path).expect("read vault.json");
    assert!(!disk.contains("MyVaultSecret#2026"));

    // 锁定后内存口令清空。
    vault.lock();
    assert_eq!(vault.state(), VaultState::Locked);
    assert!(vault.active_passphrase().is_none());

    // 重启后重新加载仍处于 Locked，错密拒绝、正密解锁。
    let reloaded = EncryptionVault::new(vault_path);
    assert_eq!(reloaded.state(), VaultState::Locked);
    assert!(reloaded.unlock("WrongSecret#2026").is_err());
    reloaded
        .unlock("MyVaultSecret#2026")
        .expect("unlock reloaded");
    assert_eq!(reloaded.state(), VaultState::Unlocked);
}

#[tokio::test]
async fn encrypted_upload_and_auto_decrypted_download_end_to_end() {
    let uploaded_cipher = Arc::new(Mutex::new(Vec::<u8>::new()));
    let uploaded_for_srv = Arc::clone(&uploaded_cipher);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind crypto e2e server");
    let addr = listener.local_addr().expect("mock addr");
    let base = format!("http://{addr}");
    let base_for_srv = base.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let uploaded_for_srv = Arc::clone(&uploaded_for_srv);
            let base_for_srv = base_for_srv.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0_u8; 8192];
                loop {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head_str = String::from_utf8_lossy(&raw[..head_end]);
                        let content_len = head_str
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
                let head_end = raw
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .unwrap_or(raw.len());
                let head_text = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let body_bytes = if head_end + 4 <= raw.len() {
                    &raw[head_end + 4..]
                } else {
                    &[]
                };
                let first_line = head_text.lines().next().unwrap_or("").to_owned();

                let (status, headers, resp_body) = if first_line
                    .contains("/rest/2.0/membership/user/info")
                {
                    (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":0,"user_info":{"uk":40001,"username":"crypto","is_svip":1},"total":1073741824,"used":0}"#.to_vec(),
                        )
                } else if first_line.contains("/disk/home") {
                    (
                        "200 OK".to_owned(),
                        "Set-Cookie: PANPSC=MOCK_PANPSC; Path=/\r\nContent-Type: text/html\r\n"
                            .to_owned(),
                        b"<html></html>".to_vec(),
                    )
                } else if first_line.contains("/api/loginStatus") {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        br#"{"errno":0,"login_info":{"bdstoken":"MOCK_BDS"}}"#.to_vec(),
                    )
                } else if first_line.contains("/api/precreate") {
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        br#"{"errno":0,"return_type":1,"uploadid":"UP_ENC","block_list":[0]}"#
                            .to_vec(),
                    )
                } else if first_line.contains("/rest/2.0/pcs/superfile2") {
                    // 从 multipart/form-data 提取上传的密文载荷。
                    if let Some(part_start) = body_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let rest = &body_bytes[part_start + 4..];
                        if let Some(part_end) = rest.windows(4).position(|w| w == b"\r\n--") {
                            *uploaded_for_srv.lock().expect("lock cipher") =
                                rest[..part_end].to_vec();
                        }
                    }
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        br#"{"md5":"enc_part_md5"}"#.to_vec(),
                    )
                } else if first_line.contains("/api/create") {
                    (
                            "200 OK".to_owned(),
                            "Content-Type: application/json\r\n".to_owned(),
                            br#"{"errno":0,"fs_id":7777,"path":"/vault/secret.txt.pdesk","mtime":1700000900}"#
                                .to_vec(),
                        )
                } else if first_line.contains("/rest/2.0/pcs/file") {
                    let dlink = format!("{base_for_srv}/cdn/secret.pdesk");
                    let payload = serde_json::json!({
                        "urls": [{ "url": dlink }]
                    })
                    .to_string();
                    (
                        "200 OK".to_owned(),
                        "Content-Type: application/json\r\n".to_owned(),
                        payload.into_bytes(),
                    )
                } else if first_line.contains("/cdn/secret.pdesk") {
                    let data = uploaded_for_srv.lock().expect("lock cipher").clone();
                    let len = data.len();
                    (
                        "206 Partial Content".to_owned(),
                        format!(
                            "Content-Type: application/octet-stream\r\nContent-Range: bytes 0-{}/{len}\r\n",
                            len.saturating_sub(1)
                        ),
                        data,
                    )
                } else {
                    ("404 Not Found".to_owned(), String::new(), Vec::new())
                };

                let head_resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    resp_body.len()
                );
                let _ = stream.write_all(head_resp.as_bytes()).await;
                let _ = stream.write_all(&resp_body).await;
            });
        }
    });

    let store = Arc::new(MemoryCredentialStore::new());
    let auth = Arc::new(AuthService::with_options(
        store,
        BaiduEndpoints::with_base_url(&base),
        None,
        false,
        Duration::from_millis(20),
    ));
    let _ = auth
        .import_cookie("BDUSS=CRYPTO_BDUSS; STOKEN=CRYPTO_STOKEN")
        .await
        .expect("login mock");

    let temp = tempdir().expect("tempdir");
    let vault = EncryptionVault::new(temp.path().join("vault.json"));
    let upload_mgr = UploadManager::new(
        Arc::clone(&auth),
        temp.path().join("uploads.json"),
        UploadConfig::default(),
    );
    upload_mgr.attach_encryption(
        Arc::clone(&vault),
        EncryptionConfig {
            enabled: true,
            algorithm: EncryptionAlgorithm::ChaCha20Poly1305,
            encrypt_filename: true,
        },
    );

    let plain_path = temp.path().join("secret.txt");
    let plain_bytes = b"Top secret financial notes 2026 - PanDesk E2EE!".to_vec();
    fs::write(&plain_path, &plain_bytes).expect("write plain");
    let acc_id = AccountId::try_new("40001").expect("acc");
    let remote_dir = RemotePath::try_new("/vault").expect("remote dir");

    // 主密码未解锁时必须拒绝加密上传，严禁静默明文上传。
    assert!(
        upload_mgr
            .enqueue_file(acc_id.clone(), &plain_path, &remote_dir)
            .is_err()
    );

    // 设置并解锁主密码后执行加密上传（开启文件名混淆）。
    vault
        .setup_passphrase("UltraSecretPassphrase#2026")
        .expect("setup vault");
    let task_id = upload_mgr
        .enqueue_file(acc_id.clone(), &plain_path, &remote_dir)
        .expect("enqueue encrypted upload");

    for _ in 0..80 {
        let (tasks, _) = upload_mgr.snapshot();
        if tasks
            .iter()
            .any(|t| t.id == task_id && t.status == TransferStatus::Completed)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let (tasks, _) = upload_mgr.snapshot();
    let up_task = tasks
        .iter()
        .find(|t| t.id == task_id)
        .expect("upload task exists");
    assert_eq!(up_task.status, TransferStatus::Completed);
    assert!(up_task.encrypted);
    assert!(is_encrypted_filename(&up_task.file_name));
    // 开启混淆文件名后，云端文件名不应包含明文 "secret.txt"。
    assert!(!up_task.file_name.contains("secret"));

    // 确认服务端收到的载荷是 PDESKENC 密文而非明文。
    let cipher_len = {
        let cipher_bytes = uploaded_cipher.lock().expect("lock cipher");
        assert!(cipher_bytes.starts_with(b"PDESKENC"));
        assert!(!cipher_bytes.windows(10).any(|w| w == b"Top secret"));
        cipher_bytes.len() as u64
    };

    // 通过 DownloadManager 下载该混淆名 .pdesk 密文，验证自动流式解密并还原原始文件名 secret.txt！
    let dl_dir = temp.path().join("downloads");
    fs::create_dir_all(&dl_dir).expect("create dl dir");
    let dl_mgr = DownloadManager::new(
        Arc::clone(&auth),
        temp.path().join("transfers.json"),
        DownloadConfig {
            download_dir: dl_dir.display().to_string(),
            threads_per_task: 1,
            max_concurrent_tasks: 2,
            speed_limit_kbps: 0,
            auto_resume_on_restart: false,
        },
    );
    dl_mgr.attach_encryption_vault(Arc::clone(&vault));

    let remote_entry = FileEntry {
        fs_id: FsId::new(7777),
        name: up_task.file_name.clone(),
        path: up_task.remote_path.clone(),
        is_dir: false,
        category: FileCategory::Other,
        size_bytes: cipher_len,
        modified_at: 1_700_000_900,
        md5: None,
        thumb_url: None,
        is_encrypted: true,
    };
    let dl_id = dl_mgr
        .enqueue(&remote_entry, &dl_dir)
        .expect("enqueue encrypted download");

    for _ in 0..80 {
        let (dl_tasks, _) = dl_mgr.snapshot();
        if dl_tasks
            .iter()
            .any(|t| t.id == dl_id && t.status == TransferStatus::Completed)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let (dl_tasks, _) = dl_mgr.snapshot();
    let dl_task = dl_tasks
        .iter()
        .find(|t| t.id == dl_id)
        .expect("download task");
    assert_eq!(dl_task.status, TransferStatus::Completed);
    assert_eq!(dl_task.file_name, "secret.txt");
    let restored_path = dl_dir.join("secret.txt");
    assert!(restored_path.is_file());
    assert_eq!(
        fs::read(&restored_path).expect("read restored"),
        plain_bytes
    );
    // 临时密文文件已被清理。
    assert!(!dl_dir.join(&up_task.file_name).exists());
}

#[test]
fn encrypt_and_decrypt_directory_preserves_tree_and_original_names() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("docs");
    let sub_dir = src_dir.join("子目录");
    fs::create_dir_all(&sub_dir).expect("mkdir sub");
    fs::write(src_dir.join("notes.txt"), b"hello root notes").expect("write notes");
    fs::write(sub_dir.join("机密文档.md"), "多层中文内容".as_bytes()).expect("write md");
    fs::write(src_dir.join("already.pdesk"), b"skip me").expect("write pdesk");

    let pass = SecretString::new("DirPass#2026!".to_owned());
    // 禁止输出到源目录内部，防无限递归。
    assert!(
        encrypt_directory(
            &src_dir,
            &src_dir.join("nested_out"),
            &pass,
            EncryptionAlgorithm::Aes256Gcm,
        )
        .is_err()
    );

    let enc_dir = tmp.path().join("docs_encrypted");
    let enc_report = encrypt_directory(&src_dir, &enc_dir, &pass, EncryptionAlgorithm::Aes256Gcm)
        .expect("encrypt dir");
    assert_eq!(enc_report.processed_files, 2);
    assert_eq!(enc_report.skipped_files, 1);
    assert!(enc_dir.join("notes.txt.pdesk").is_file());
    assert!(enc_dir.join("子目录").join("机密文档.md.pdesk").is_file());
    assert!(!enc_dir.join("already.pdesk").exists());

    // 在密文目录中放入一个无关普通文件，验证解密时自动跳过。
    fs::write(enc_dir.join("README.txt"), b"ignore").expect("write readme");
    let dec_dir = tmp.path().join("docs_decrypted");
    let dec_report = decrypt_directory(&enc_dir, &dec_dir, &pass).expect("decrypt dir");
    assert_eq!(dec_report.processed_files, 2);
    assert_eq!(dec_report.skipped_files, 1);
    assert_eq!(
        fs::read(dec_dir.join("notes.txt")).expect("read notes"),
        b"hello root notes"
    );
    assert_eq!(
        fs::read(dec_dir.join("子目录").join("机密文档.md")).expect("read md"),
        "多层中文内容".as_bytes()
    );
}
