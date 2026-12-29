//! 单实例检测与二次启动窗口唤醒（100% Safe Rust，零平台不安全调用）。
//!
//! 实现机制：
//! 1. 启动时检查 `instance.lock` 中的本地回环端口与随机令牌；
//! 2. 若旧实例仍存活，通过 `127.0.0.1` 发送 `WAKE <nonce>` 唤醒已有主窗口后本进程优雅退出；
//! 3. 否则在随机空闲本地端口建立回环监听，并原子写入 `instance.lock` 成为主实例；
//! 4. 退出时自动停止监听并清理属于本实例的锁文件。

use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::net::SocketAddrV4;
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

/// 探测旧实例回环端口的连接与读写超时。
const PROBE_TIMEOUT: Duration = Duration::from_millis(250);

/// 本地回环握手成功应答。
const WAKE_ACK: &str = "PANDESK_OK";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstanceLockFile {
    pid: u32,
    port: u16,
    nonce: String,
}

/// 单实例获取结果。
pub enum AcquireOutcome {
    /// 当前进程成为主实例，并获得唤醒信号接收通道与守护句柄。
    Primary {
        guard: SingleInstanceGuard,
        wake_rx: async_channel::Receiver<()>,
    },
    /// 已成功通知正在运行的旧实例置前窗口，当前进程应立即退出。
    NotifiedExisting,
}

/// 主实例生命周期守护（`Drop` 时自动停止监听并清理锁文件）。
pub struct SingleInstanceGuard {
    lock_path: PathBuf,
    nonce: String,
    port: u16,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl SingleInstanceGuard {
    /// 尝试获取单实例锁；若已有活跃实例则唤醒之并返回 `NotifiedExisting`。
    ///
    /// 若系统禁止绑定本地回环端口，返回 `Err` 供调用方记录告警并降级继续启动。
    pub fn acquire(lock_path: PathBuf) -> Result<AcquireOutcome, String> {
        if let Some(existing) = read_lock_file(&lock_path)
            && try_notify_existing(&existing)
        {
            return Ok(AcquireOutcome::NotifiedExisting);
        }

        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        let listener =
            TcpListener::bind(bind_addr).map_err(|err| format!("绑定单实例回环端口失败：{err}"))?;
        let port = listener
            .local_addr()
            .map_err(|err| format!("读取单实例监听端口失败：{err}"))?
            .port();
        let nonce = Uuid::new_v4().simple().to_string();
        let record = InstanceLockFile {
            pid: std::process::id(),
            port,
            nonce: nonce.clone(),
        };
        write_lock_file_atomic(&lock_path, &record)?;

        let (wake_tx, wake_rx) = async_channel::bounded::<()>(8);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop);
        let expected_nonce = nonce.clone();

        let worker = thread::Builder::new()
            .name("pandesk-single-instance".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_for_thread.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = incoming else {
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
                    let mut line = String::new();
                    let mut reader = BufReader::new(&stream);
                    if reader.read_line(&mut line).is_err() {
                        continue;
                    }
                    let expected_cmd = format!("WAKE {expected_nonce}");
                    if line.trim() == expected_cmd {
                        let _ = stream.write_all(format!("{WAKE_ACK}\n").as_bytes());
                        let _ = stream.flush();
                        let _ = wake_tx.try_send(());
                    }
                }
            })
            .map_err(|err| format!("启动单实例监听线程失败：{err}"))?;

        Ok(AcquireOutcome::Primary {
            guard: Self {
                lock_path,
                nonce,
                port,
                stop,
                worker: Some(worker),
            },
            wake_rx,
        })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // 发起一次本地自连接以立即解除 blocking accept()。
        let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(100));
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Some(current) = read_lock_file(&self.lock_path)
            && current.nonce == self.nonce
        {
            let _ = fs::remove_file(&self.lock_path);
        }
    }
}

fn read_lock_file(path: &Path) -> Option<InstanceLockFile> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_lock_file_atomic(path: &Path, record: &InstanceLockFile) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| format!("创建单实例锁目录失败：{err}"))?;
    }
    let payload =
        serde_json::to_string(record).map_err(|err| format!("序列化单实例锁失败：{err}"))?;
    let tmp = path.with_extension("lock.tmp");
    fs::write(&tmp, payload.as_bytes()).map_err(|err| format!("写入单实例锁失败：{err}"))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|err| format!("提交单实例锁失败：{err}"))?;
    Ok(())
}

fn try_notify_existing(existing: &InstanceLockFile) -> bool {
    if existing.port == 0 || existing.nonce.trim().is_empty() {
        return false;
    }
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, existing.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    let cmd = format!("WAKE {}\n", existing.nonce);
    if stream.write_all(cmd.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut reply = String::new();
    let mut reader = BufReader::new(&stream);
    if reader.read_line(&mut reply).is_err() {
        return false;
    }
    reply.trim() == WAKE_ACK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_instance_notifies_primary_and_stale_lock_recovers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let lock_path = tmp.path().join("instance.lock");

        let first = SingleInstanceGuard::acquire(lock_path.clone()).expect("first acquire");
        let (guard, wake_rx) = match first {
            AcquireOutcome::Primary { guard, wake_rx } => (guard, wake_rx),
            AcquireOutcome::NotifiedExisting => panic!("首次启动不应命中旧实例"),
        };

        let second = SingleInstanceGuard::acquire(lock_path.clone()).expect("second acquire");
        assert!(matches!(second, AcquireOutcome::NotifiedExisting));
        // 主实例通道应立即收到唤醒事件。
        assert!(wake_rx.recv_blocking().is_ok());

        drop(guard);
        assert!(!lock_path.exists());

        // 模拟异常退出留下的陈旧锁文件，重启应自动自愈。
        let stale = InstanceLockFile {
            pid: 999_999,
            port: 1,
            nonce: "stale_nonce".to_owned(),
        };
        write_lock_file_atomic(&lock_path, &stale).expect("write stale");
        let recovered = SingleInstanceGuard::acquire(lock_path).expect("recover acquire");
        assert!(matches!(recovered, AcquireOutcome::Primary { .. }));
    }
}
