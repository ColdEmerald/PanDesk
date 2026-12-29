//! 全局异步带宽限速器（平滑 GCRA / 漏桶算法，支持运行期零重启热更新）。

use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::watch;

/// 允许的最大单次突发补偿窗口（毫秒），避免长时间空闲后瞬时拉满宽带。
const MAX_BURST_WINDOW_MS: u64 = 200;

/// 跨并发分片/多任务共享的全局带宽限速器。
///
/// 当限速值为 `0` 时进入无锁零开销快路径；支持运行期随时调用 `set_limit_kbps` 热更新。
#[derive(Debug)]
pub struct BandwidthLimiter {
    limit_bps: AtomicU64,
    next_slot: Mutex<Instant>,
}

impl BandwidthLimiter {
    /// 按指定上限（KB/s，`0` 表示不限速）创建限速器。
    #[must_use]
    pub fn new(limit_kbps: u64) -> Self {
        Self {
            limit_bps: AtomicU64::new(limit_kbps.saturating_mul(1024)),
            next_slot: Mutex::new(Instant::now()),
        }
    }

    /// 热更新限速上限（KB/s，`0` 表示解除限速）。
    pub fn set_limit_kbps(&self, limit_kbps: u64) {
        self.limit_bps
            .store(limit_kbps.saturating_mul(1024), Ordering::Release);
        if limit_kbps == 0 {
            let mut guard = self
                .next_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = Instant::now();
        }
    }

    /// 返回当前生效的限速上限（字节/秒，`0` 表示不限速）。
    #[must_use]
    pub fn limit_bps(&self) -> u64 {
        self.limit_bps.load(Ordering::Acquire)
    }

    /// 为本次已读写或待传输的 `bytes` 申请带宽配额，并在收到取消信号时立即中断等待。
    ///
    /// 返回 `true` 表示正常获得配额（含不限速快路径），返回 `false` 表示等待期间任务状态发生变化。
    pub async fn acquire_or_abort<T>(
        &self,
        bytes: u64,
        control_rx: &mut watch::Receiver<T>,
        is_running: impl Fn(&T) -> bool,
    ) -> bool {
        let bps = self.limit_bps.load(Ordering::Acquire);
        if bps == 0 || bytes == 0 {
            return true;
        }
        let target = {
            let now = Instant::now();
            let min_slot = now
                .checked_sub(Duration::from_millis(MAX_BURST_WINDOW_MS))
                .unwrap_or(now);
            let mut guard = self
                .next_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let base = (*guard).max(min_slot);
            let wait_nanos = u128::from(bytes)
                .saturating_mul(1_000_000_000_u128)
                .checked_div(u128::from(bps))
                .unwrap_or(0);
            let step = Duration::from_nanos(u64::try_from(wait_nanos).unwrap_or(u64::MAX));
            let next = base + step;
            *guard = next;
            next
        };
        let now = Instant::now();
        if target <= now {
            return true;
        }
        let sleep_dur = target.saturating_duration_since(now);
        tokio::select! {
            biased;
            res = control_rx.changed() => {
                if res.is_err() {
                    return false;
                }
                is_running(&control_rx.borrow())
            }
            () = tokio::time::sleep(sleep_dur) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_limiter_has_zero_wait_and_rate_limit_paces_traffic() {
        let limiter = BandwidthLimiter::new(0);
        let (_tx, mut rx) = watch::channel(true);
        let t0 = Instant::now();
        assert!(limiter.acquire_or_abort(1_048_576, &mut rx, |v| *v).await);
        assert!(t0.elapsed() < Duration::from_millis(50));

        // 限制为 200 KB/s，连续请求 3 次 40 KB（合计 120 KB），理论间隔约 400ms~600ms。
        limiter.set_limit_kbps(200);
        let t1 = Instant::now();
        for _ in 0..3 {
            assert!(limiter.acquire_or_abort(40 * 1024, &mut rx, |v| *v).await);
        }
        let elapsed = t1.elapsed();
        assert!(
            elapsed >= Duration::from_millis(250),
            "限速后应产生可见节流延迟，实际={elapsed:?}"
        );
    }

    #[tokio::test]
    async fn limiter_aborts_immediately_on_pause_signal() {
        let limiter = BandwidthLimiter::new(1);
        let (tx, mut rx) = watch::channel(true);
        let _ = limiter.acquire_or_abort(1024, &mut rx, |v| *v).await;
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let _ = tx.send(false);
        });
        let start = Instant::now();
        let ok = limiter.acquire_or_abort(10 * 1024, &mut rx, |v| *v).await;
        let _ = handle.await;
        assert!(!ok);
        assert!(start.elapsed() < Duration::from_millis(500));
    }
}
