//! Opening a microphone may wait for user permission. Closing a WASAPI
//! stream joins its callback thread. Neither can run on the mixer thread.
//! One parked owner per endpoint retains the native handle on its creator
//! thread. Only the ring endpoints cross threads, once per device change.
use crate::Result;
use std::{
    sync::{Arc, Mutex},
    thread::{self, Thread},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

enum Request<T> {
    Open(String, oneshot::Sender<T>),
    Close,
    Stop,
}
struct Owner<T> {
    next: Arc<Mutex<Option<Request<T>>>>,
    thread: Thread,
}
impl<T: Send + 'static> Owner<T> {
    fn start<D>(
        label: &str,
        open: impl Fn(&str, Thread) -> Result<(D, T)> + Send + 'static,
    ) -> Option<Self> {
        let next = Arc::new(Mutex::new(None));
        let mailbox = next.clone();
        let worker = thread::current();
        let owner = thread::Builder::new()
            .name(label.into())
            .spawn(move || {
                let mut live = None;
                loop {
                    // A driver may park internally and consume a wakeup.
                    // Always inspect the mailbox before sleeping again.
                    let request = mailbox.lock().unwrap().take();
                    let Some(request) = request else {
                        thread::park();
                        continue;
                    };
                    drop(live.take());
                    match request {
                        Request::Open(name, reply) => {
                            if reply.is_closed() {
                                continue;
                            }
                            if let Ok((driver, endpoint)) = open(&name, worker.clone()) {
                                if reply.send(endpoint).is_ok() {
                                    live = Some(driver);
                                }
                            } else {
                                drop(reply);
                            }
                            worker.unpark();
                        }
                        Request::Stop => break,
                        Request::Close => {}
                    }
                }
            })
            .ok()?;
        Some(Self {
            next,
            thread: owner.thread().clone(),
        })
    }
}
impl<T> Owner<T> {
    // Coalesce changes even while a permission prompt is blocking the owner.
    // The lock protects one command only. No driver call holds it.
    fn send(&self, request: Request<T>) {
        *self.next.lock().unwrap() = Some(request);
        self.thread.unpark();
    }
}
impl<T> Drop for Owner<T> {
    fn drop(&mut self) {
        self.send(Request::Stop);
    }
}

pub(super) struct Port<T> {
    pub stream: Option<T>,
    pub retry: Option<Instant>,
    opening: Option<oneshot::Receiver<T>>,
    owner: Option<Owner<T>>,
    failures: u8,
}
impl<T: Send + 'static> Port<T> {
    pub fn new<D>(
        label: &str,
        open: impl Fn(&str, Thread) -> Result<(D, T)> + Send + 'static,
    ) -> Self {
        Self {
            stream: None,
            retry: None,
            opening: None,
            owner: Owner::start(label, open),
            failures: 0,
        }
    }
    pub fn unavailable(&self) -> bool {
        self.stream.is_none() && self.opening.is_none()
    }
    fn close(&mut self) {
        self.stream = None;
        self.opening = None;
        if let Some(owner) = &self.owner {
            owner.send(Request::Close)
        }
    }
    pub fn lost(&mut self, now: Instant) {
        self.close();
        self.retry = (self.failures < 5).then(|| now + Duration::from_secs(1 << self.failures));
        self.failures += 1;
    }
    /// Only a previously opened device retries. Never repeat a denied
    /// microphone request unless the user asks to open it again.
    pub fn update(&mut self, now: Instant, enabled: bool, changed: bool, name: &str) -> bool {
        if changed {
            self.failures = 0;
            self.retry = None;
            if !enabled {
                self.close();
                return true;
            }
        }
        if !enabled {
            return false;
        }
        if changed || self.retry.is_some_and(|at| at <= now) {
            self.stream = None;
            self.retry = None;
            if let Some(owner) = &self.owner {
                let (tx, rx) = oneshot::channel();
                self.opening = Some(rx);
                owner.send(Request::Open(name.to_owned(), tx));
            }
            return true;
        }
        let Some(opening) = &mut self.opening else {
            return false;
        };
        match opening.try_recv() {
            Ok(stream) => {
                self.stream = Some(stream);
                self.failures = 0;
            }
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(oneshot::error::TryRecvError::Closed) => {
                if self.failures > 0 {
                    self.lost(now)
                }
            }
        }
        self.opening = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;
    use std::sync::mpsc;
    fn complete<T: Send + 'static>(port: &mut Port<T>, at: Instant) {
        let until = Instant::now() + Duration::from_secs(2);
        while !port.update(at, true, false, "") {
            assert!(Instant::now() < until, "stream owner did not reply");
            thread::park_timeout(Duration::from_millis(5));
        }
    }

    #[test]
    fn microphone_prompt_does_not_block_playback_or_reopen_a_cancelled_device() {
        let (opened, events) = mpsc::channel();
        let (release, prompt) = mpsc::channel();
        let mut input = Port::new("mock-input", move |name, _| {
            opened.send(name.to_string()).unwrap();
            if name == "prompt" {
                prompt.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            Ok(((), name.to_owned()))
        });
        let mut output = Port::new("mock-output", |_, _| Ok(((), true)));
        let now = Instant::now();
        input.update(now, true, true, "prompt");
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            "prompt"
        );
        output.update(now, true, true, "speaker");
        complete(&mut output, now);
        assert_eq!(output.stream, Some(true));
        assert!(!input.unavailable());
        input.update(now, true, true, "cancelled");
        input.update(now, false, true, "");
        input.update(now, true, true, "new");
        release.send(()).unwrap();
        complete(&mut input, now);
        assert_eq!(events.try_recv().unwrap(), "new");
        assert_eq!(input.stream.as_deref(), Some("new"));
    }

    #[test]
    fn denial_is_final_and_disconnects_have_bounded_retries() {
        let mut port = Port::new("mock-deny", |name, _| {
            if name == "allowed" {
                Ok(((), ()))
            } else {
                Err(Error::AudioDevice)
            }
        });
        let now = Instant::now();
        port.update(now, true, true, "");
        complete(&mut port, now);
        assert!(port.unavailable() && port.retry.is_none());
        assert!(!port.update(now, true, false, ""));
        port.update(now, true, true, "allowed");
        complete(&mut port, now);
        assert!(port.stream.is_some());
        port.lost(now);
        assert!(!port.update(now, true, false, ""));
        for n in 1..=5 {
            let at = port.retry.unwrap();
            port.update(at, true, false, "");
            complete(&mut port, at);
            assert_eq!(port.failures, n + 1);
        }
        assert!(port.retry.is_none());
        port.update(now, false, true, "");
        assert!(port.retry.is_none() && port.unavailable());
    }
}
