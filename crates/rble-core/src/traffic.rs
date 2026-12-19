//! One budget per authenticated native session. Bulk requests only run with
//! no voice intent. Small in-chat media is paced separately from voice I/O.
//! The voice path never acquires the transfer mutex or waits for a producer.
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, Semaphore, watch},
    time::{Instant, sleep_until},
};

#[derive(Clone)]
pub(crate) struct Traffic {
    calls: watch::Sender<u32>,
    pub bulk: Arc<Semaphore>,
    next: Arc<Mutex<Instant>>,
}
impl Default for Traffic {
    fn default() -> Self {
        Self {
            calls: watch::Sender::new(0),
            bulk: Arc::new(Semaphore::new(1)),
            next: Arc::new(Mutex::new(Instant::now())),
        }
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
    /// Aggregate pacing with no accumulated credit after network stalls.
    /// One scheduling slot is charged before each bounded read/write.
    pub async fn pace(&self, bytes: usize) {
        let mut next = self.next.lock().await;
        sleep_until(*next).await;
        let rate = if self.active() { 48 } else { 1024 };
        *next = Instant::now() + Duration::from_secs_f64(bytes as f64 / (rate * 1024) as f64);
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
        assert!(start.elapsed() >= Duration::from_millis(7));
        tokio::time::advance(Duration::from_secs(60)).await;
        let guard = clone.protect();
        let start = Instant::now();
        tokio::join!(budget.pace(8192), clone.pace(8192), budget.pace(8192));
        assert!(start.elapsed() >= Duration::from_millis(333));
        drop(guard);
        assert!(!budget.active());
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
