#![allow(clippy::print_stdout)]

use std::fs;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use pandesk_core::AccountId;
use pandesk_core::AuthService;
use pandesk_core::EncryptionAlgorithm;
use pandesk_core::MemoryCredentialStore;
use pandesk_core::RemotePath;
use pandesk_core::SecretString;
use pandesk_core::UPLOAD_CHUNK_SIZE_BYTES;
use pandesk_core::UploadConfig;
use pandesk_core::UploadManager;
use pandesk_core::compute_upload_hashes;
use pandesk_core::decrypt_file;
use pandesk_core::decrypt_file_to_dir;
use pandesk_core::encrypt_file;
use pandesk_core::parse_file_list_json;

fn make_pseudo_random_file(path: &std::path::Path, size_bytes: usize) {
    let mut file = fs::File::create(path).expect("create bench file");
    let mut chunk = vec![0_u8; 64 * 1024];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut written = 0_usize;
    while written < size_bytes {
        for b in &mut chunk {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = (state & 0xFF) as u8;
        }
        let take = (size_bytes - written).min(chunk.len());
        file.write_all(&chunk[..take]).expect("write bench chunk");
        written += take;
    }
    file.flush().expect("flush bench file");
}

fn build_1000_entry_json() -> Vec<u8> {
    let mut s = String::with_capacity(280_000);
    s.push_str(r#"{"errno":0,"request_id":123456789,"list":["#);
    for i in 0..1000_u64 {
        if i > 0 {
            s.push(',');
        }
        let is_dir = i32::from(i % 10 == 0);
        let cat = if is_dir == 1 { 6 } else { (i % 5) + 1 };
        let size = if is_dir == 1 {
            0
        } else {
            1024 * 1024 + i * 4096
        };
        let name = format!("project_document_{i:04}.pdf");
        s.push_str(&format!(
            r#"{{"fs_id":{},"path":"/bench/{name}","server_filename":"{name}","size":{size},"isdir":{is_dir},"category":{cat},"md5":"d41d8cd98f00b204e9800998ecf8427e","server_mtime":{},"thumbs":{{"url3":"https://thumbnail0.baidupcs.com/thumbnail/test_{i}.jpg?time=1&size=c850_u580"}}}}"#,
            1_000_000_000_u64 + i,
            1_700_000_000_u64 + i * 60
        ));
    }
    s.push_str("]}");
    s.into_bytes()
}

#[test]
fn bench_crypto_32mb_aes_gcm() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("plain_32m.bin");
    let enc = dir.path().join("cipher_32m.pdesk");
    let dec = dir.path().join("out_32m.bin");
    let size = 32 * 1024 * 1024;
    make_pseudo_random_file(&src, size);
    let pass = SecretString::new("StrongPassphrase!2026");

    let t_enc = Instant::now();
    let enc_meta = encrypt_file(
        &src,
        &enc,
        &pass,
        EncryptionAlgorithm::Aes256Gcm,
        "plain_32m.bin",
    )
    .expect("encrypt 32mb");
    let enc_ms = t_enc.elapsed().as_secs_f64() * 1000.0;

    let t_dec = Instant::now();
    let _dec_meta = decrypt_file(&enc, &dec, &pass).expect("decrypt 32mb");
    let dec_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    let t_auto = Instant::now();
    let (auto_out, meta_auto) =
        decrypt_file_to_dir(&enc, dir.path(), &pass, |name| format!("auto_{name}"))
            .expect("auto decrypt 32mb");
    assert_eq!(meta_auto.original_file_name, "plain_32m.bin");
    assert!(auto_out.exists());
    let auto_ms = t_auto.elapsed().as_secs_f64() * 1000.0;

    println!(
        "BENCH crypto_32mb_aes_gcm: enc={enc_ms:.2}ms ({:.1}MB/s) dec={dec_ms:.2}ms ({:.1}MB/s) auto_decrypt={auto_ms:.2}ms enc_size={}",
        32.0 / (enc_ms / 1000.0),
        32.0 / (dec_ms / 1000.0),
        enc_meta.encrypted_size
    );
}

#[test]
fn bench_crypto_32mb_chacha20() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("plain_32m.bin");
    let enc = dir.path().join("cipher_32m.pdesk");
    let dec = dir.path().join("out_32m.bin");
    make_pseudo_random_file(&src, 32 * 1024 * 1024);
    let pass = SecretString::new("StrongPassphrase!2026");

    let t_enc = Instant::now();
    let _ = encrypt_file(
        &src,
        &enc,
        &pass,
        EncryptionAlgorithm::ChaCha20Poly1305,
        "plain_32m.bin",
    )
    .expect("encrypt chacha 32mb");
    let enc_ms = t_enc.elapsed().as_secs_f64() * 1000.0;

    let t_dec = Instant::now();
    let _ = decrypt_file(&enc, &dec, &pass).expect("decrypt chacha 32mb");
    let dec_ms = t_dec.elapsed().as_secs_f64() * 1000.0;

    println!(
        "BENCH crypto_32mb_chacha20: enc={enc_ms:.2}ms ({:.1}MB/s) dec={dec_ms:.2}ms ({:.1}MB/s)",
        32.0 / (enc_ms / 1000.0),
        32.0 / (dec_ms / 1000.0),
    );
}

#[test]
fn bench_md5_32mb_upload_hashes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("hash_32m.bin");
    make_pseudo_random_file(&src, 32 * 1024 * 1024);
    let cancel = AtomicBool::new(false);

    // 预热页缓存
    let _ = compute_upload_hashes(&src, UPLOAD_CHUNK_SIZE_BYTES, &cancel).expect("warmup");

    let mut best_ms = f64::MAX;
    for _ in 0..3 {
        let t0 = Instant::now();
        let h = compute_upload_hashes(&src, UPLOAD_CHUNK_SIZE_BYTES, &cancel).expect("hash");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(h.block_md5s.len(), 8);
        if ms < best_ms {
            best_ms = ms;
        }
    }
    println!(
        "BENCH md5_32mb_upload_hashes: best={best_ms:.2}ms ({:.1}MB/s)",
        32.0 / (best_ms / 1000.0)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bench_upload_enqueue_200_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut paths = Vec::with_capacity(200);
    for i in 0..200_u32 {
        let p = dir.path().join(format!("item_{i:03}.txt"));
        fs::write(&p, b"pandesk benchmark payload").expect("write small file");
        paths.push(p);
    }

    let store = Arc::new(MemoryCredentialStore::default());
    let auth = Arc::new(AuthService::new(store, None));
    let uploads_path = dir.path().join("uploads.json");
    let mgr = UploadManager::new(auth, uploads_path, UploadConfig::default());
    let account = AccountId::try_new("bench_acc").expect("account id");
    let remote = RemotePath::try_new("/bench").expect("remote path");

    let t0 = Instant::now();
    let count = mgr
        .enqueue_files(account, &paths, &remote)
        .expect("enqueue 200");
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(count, 200);
    println!(
        "BENCH upload_enqueue_200_files: total={ms:.2}ms ({:.3}ms/file)",
        ms / 200.0
    );
}

#[test]
fn bench_json_parse_1000_entries_direct_struct() {
    let payload = build_1000_entry_json();
    let rounds = 200_u32;
    let t0 = Instant::now();
    let mut total_items = 0_usize;
    for _ in 0..rounds {
        let items = parse_file_list_json(&payload).expect("direct parse json");
        total_items += items.len();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(total_items, 200_000);
    println!(
        "BENCH json_parse_1000_entries_direct_struct: {rounds}x={ms:.2}ms avg={:.3}ms/page payload={}B",
        ms / f64::from(rounds),
        payload.len()
    );
}

#[test]
fn bench_json_parse_1000_entries_baseline_value() {
    let payload = build_1000_entry_json();
    let rounds = 200_u32;
    let t0 = Instant::now();
    let mut total_items = 0_usize;
    for _ in 0..rounds {
        let mut val: serde_json::Value =
            serde_json::from_slice(&payload).expect("parse value json");
        let list = val
            .get_mut("list")
            .map(serde_json::Value::take)
            .and_then(|v| serde_json::from_value::<Vec<serde_json::Value>>(v).ok())
            .unwrap_or_default();
        total_items += list.len();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(total_items, 200_000);
    println!(
        "BENCH json_parse_1000_entries_value_ast: {rounds}x={ms:.2}ms avg={:.3}ms/page payload={}B",
        ms / f64::from(rounds),
        payload.len()
    );
}
