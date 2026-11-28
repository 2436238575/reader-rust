//! 入站活动时间戳：后台闲时任务据此判断「用户最近有没有在用」。
//!
//! 鉴权中间件在每个请求入口 `touch()`；后台预取在每次请求上游前检查
//! `idle_for(阈值)`，用户一回来就停止，避免与阅读/浏览抢书源。

use crate::util::time::now_millis;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct ActivityTracker {
    last_ms: Arc<AtomicI64>,
}

impl ActivityTracker {
    /// 从「现在」起算：启动后至少空闲一个阈值才会触发后台预取。
    pub fn new() -> Self {
        Self {
            last_ms: Arc::new(AtomicI64::new(now_millis())),
        }
    }

    pub fn touch(&self) {
        self.last_ms.store(now_millis(), Ordering::Relaxed);
    }

    /// 距最后一次入站请求是否已超过阈值。
    pub fn idle_for(&self, threshold: Duration) -> bool {
        let last = self.last_ms.load(Ordering::Relaxed);
        now_millis().saturating_sub(last) >= threshold.as_millis() as i64
    }
}

impl Default for ActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::ActivityTracker;
    use std::time::Duration;

    #[test]
    fn just_created_is_not_idle_for_a_long_threshold_but_is_for_zero() {
        let tracker = ActivityTracker::new();
        assert!(!tracker.idle_for(Duration::from_secs(3600)));
        assert!(tracker.idle_for(Duration::ZERO));
    }
}
