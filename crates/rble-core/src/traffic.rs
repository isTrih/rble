//! One budget per authenticated native session. Bulk requests only run with
//! no voice intent. Small in-chat media is paced separately from voice I/O.
//! The voice path never acquires the transfer mutex or waits for a producer.
use crate::voice::Quality;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, Semaphore, watch},
    time::{Instant, sleep_until},
};

#[derive(Clone)]
pub(crate) struct Traffic {
    calls: watch::Sender<u32>,
    pub bulk: Arc<Semaphore>,
    transfer: Arc<Mutex<Pacing>>,
    voice_link: watch::Sender<Option<watch::Receiver<Quality>>>,
}
impl Default for Traffic {
    fn default() -> Self {
        Self {
            calls: watch::Sender::new(0),
            bulk: Arc::new(Semaphore::new(1)),
            transfer: Arc::new(Mutex::new(Pacing::new(None))),
            voice_link: watch::Sender::new(None),
        }
    }
}

// Transfer tasks sample the existing watch channel only on demand. The
// network and audio paths never call into the transfer scheduler.
struct Pacing {
    quality: Option<watch::Receiver<Quality>>,
    last: Quality,
    observed: Instant,
    next: Instant,
    rate_kib: u32,
    base_ms: u32,
}
impl Pacing {
    fn new(quality: Option<watch::Receiver<Quality>>) -> Self {
        Self {
            quality,
            last: Quality::default(),
            observed: Instant::now(),
            next: Instant::now(),
            rate_kib: 48,
            base_ms: u32::MAX,
        }
    }
    fn adjust(&mut self, now: Instant) {
        let Some(link) = &self.quality else { return };
        if now - self.observed < Duration::from_secs(1) {
            return;
        }
        let quality = *link.borrow();
        let rtt = quality.udp_rtt_ms.unwrap_or(u32::MAX);
        self.base_ms = self.base_ms.min(rtt);
        let slow = rtt >= 180
            || rtt.saturating_sub(self.base_ms) >= 35
            || quality.uplink_lost > self.last.uplink_lost
            || quality.uplink_late > self.last.uplink_late
            || quality.udp_fallbacks > self.last.udp_fallbacks;
        self.rate_kib = if link.has_changed().is_err() || quality.udp_rtt_ms.is_none() {
            32
        } else if slow {
            (self.rate_kib / 2).max(24)
        } else if now - self.observed > Duration::from_secs(5) {
            // A new transfer after a gap should not inherit a high rate.
            48
        } else if rtt.saturating_sub(self.base_ms) <= 15 {
            (self.rate_kib + self.rate_kib / 4).min(8192)
        } else {
            self.rate_kib
        };
        self.observed = now;
        self.last = quality;
    }
}

#[must_use]
pub struct CallPriority(watch::Sender<u32>);
impl Drop for CallPriority {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}
impl Traffic {
    pub fn protect(&self) -> CallPriority {
        self.calls.send_modify(|n| *n += 1);
        CallPriority(self.calls.clone())
    }
    pub fn active(&self) -> bool {
        *self.calls.borrow() > 0
    }
    pub async fn changed_to(&self, active: bool) {
        let _ = self
            .calls
            .subscribe()
            .wait_for(|n| (*n > 0) == active)
            .await;
    }
    pub fn observe(&self, quality: watch::Receiver<Quality>) {
        // Never wait for a throttled transfer while joining or reconnecting.
        self.voice_link.send_replace(Some(quality));
    }
    /// Aggregate pacing with no accumulated credit after network stalls.
    /// One scheduling slot is charged before each bounded read/write.
    pub async fn pace(&self, bytes: usize) {
        if !self.active() {
            return;
        }
        let mut pacing = self.transfer.lock().await;
        if let Some(link) = self.voice_link.borrow().as_ref()
            && pacing
                .quality
                .as_ref()
                .is_none_or(|rx| !rx.same_channel(link))
        {
            *pacing = Pacing::new(Some(link.clone()));
        }
        sleep_until(pacing.next).await;
        let now = Instant::now();
        pacing.adjust(now);
        pacing.next =
            now + Duration::from_secs_f64(bytes as f64 / f64::from(pacing.rate_kib * 1024));
    }
}

impl crate::Session {
    /// Also hold priority while rejoining after a dropped network connection.
    pub fn prioritize_voice(&self) -> CallPriority {
        self.traffic.protect()
    }
    pub fn voice_active(&self) -> bool {
        self.traffic.active()
    }
    pub async fn wait_for_voice(&self, active: bool) {
        self.traffic.changed_to(active).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn uploads_and_previews_share_the_same_rate_and_never_bank_credit() {
        let budget = Traffic::default();
        let clone = budget.clone();
        let start = Instant::now();
        tokio::join!(budget.pace(8192), clone.pace(8192));
        assert_eq!(start.elapsed(), Duration::ZERO);
        tokio::time::advance(Duration::from_secs(60)).await;
        let guard = clone.protect();
        let start = Instant::now();
        tokio::join!(budget.pace(8192), clone.pace(8192), budget.pace(8192));
        assert!(start.elapsed() >= Duration::from_millis(333));
        drop(guard);
        assert!(!budget.active());
    }

    #[tokio::test(start_paused = true)]
    async fn transfers_use_existing_udp_feedback_and_release_immediately_after_a_call() {
        let budget = Traffic::default();
        let call = budget.protect();
        let (tx, rx) = watch::channel(Quality {
            udp_rtt_ms: Some(18),
            ..Quality::default()
        });
        budget.observe(rx);
        budget.pace(8192).await;
        assert_eq!(budget.transfer.lock().await.rate_kib, 48);
        for expected in [60, 75] {
            tokio::time::advance(Duration::from_secs(1)).await;
            budget.pace(8192).await;
            assert_eq!(budget.transfer.lock().await.rate_kib, expected);
        }
        tx.send_modify(|q| q.udp_rtt_ms = Some(89));
        tokio::time::advance(Duration::from_secs(1)).await;
        budget.pace(8192).await;
        assert_eq!(budget.transfer.lock().await.rate_kib, 37);
        tx.send_modify(|q| {
            q.udp_rtt_ms = Some(18);
            q.uplink_lost = 1
        });
        tokio::time::advance(Duration::from_secs(1)).await;
        budget.pace(8192).await;
        assert_eq!(budget.transfer.lock().await.rate_kib, 24);
        drop(call);
        let start = Instant::now();
        budget.pace(8192).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn bulk_waits_across_reconnect_and_cancels_an_in_flight_read() {
        let budget = Traffic::default();
        let reader = budget.clone();
        let task = tokio::spawn(async move {
            tokio::select! {
                _=reader.changed_to(true)=>true,
                _=tokio::time::sleep(Duration::from_secs(1))=>false,
            }
        });
        tokio::task::yield_now().await;
        let call = budget.protect();
        assert!(task.await.unwrap());
        let reconnect = budget.protect();
        drop(call);
        assert!(
            tokio::time::timeout(Duration::from_secs(60), budget.changed_to(false))
                .await
                .is_err()
        );
        drop(reconnect);
        budget.changed_to(false).await;
    }
}
