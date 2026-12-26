//! What waits to be written to one client.

use crate::lock;
use std::{collections::VecDeque, sync::Mutex};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::{
    Utf8Bytes,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

/// Frames written before looking for a reason to stop or ping.
const BATCH_BYTES: usize = 256 << 10;
const MAX_FRAMES: usize = 16 << 10;
/// Samples come once a second per machine and only the latest matters.
const MAX_SAMPLES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Close {
    TooSlow,
    TooBig,
    Protocol,
    Revoked,
    RevokedItself,
    Stopping,
}

impl Close {
    pub fn frame(self) -> CloseFrame {
        let (code, reason) = match self {
            Self::TooSlow => (CloseCode::Again, "this device could not keep up"),
            Self::TooBig => (CloseCode::Size, "the message is too large"),
            Self::Protocol => (CloseCode::Protocol, "not a hush message"),
            Self::Revoked | Self::RevokedItself => (CloseCode::Policy, "this device was revoked"),
            Self::Stopping => (CloseCode::Away, "the daemon is stopping"),
        };
        CloseFrame {
            code,
            reason: reason.into(),
        }
    }

    /// Whether to still write what is queued.
    fn drains(self) -> bool {
        matches!(self, Self::RevokedItself | Self::Stopping)
    }
}

pub enum Next {
    Frames(Vec<Utf8Bytes>),
    Close(Close),
}

pub struct Outbox {
    max_bytes: usize,
    queue: Mutex<Queue>,
    changed: Notify,
    closed: Notify,
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<Utf8Bytes>,
    bytes: usize,
    samples: VecDeque<Utf8Bytes>,
    close: Option<Close>,
}

impl Outbox {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            queue: Mutex::default(),
            changed: Notify::new(),
            closed: Notify::new(),
        }
    }

    /// Queue a frame that must arrive, or close if there is no room for it.
    pub fn push(&self, frame: String) {
        let mut queue = lock(&self.queue);
        if queue.close.is_some_and(|c| !c.drains()) {
            return;
        }
        let full = queue.bytes > 0 && queue.bytes + frame.len() > self.max_bytes;
        if full || queue.frames.len() == MAX_FRAMES {
            drop(queue);
            return self.close(Close::TooSlow);
        }
        queue.bytes += frame.len();
        queue.frames.push_back(frame.into());
        self.changed.notify_one();
    }

    /// Queue a frame the client can do without.
    pub fn push_sample(&self, frame: String) {
        let mut queue = lock(&self.queue);
        if queue.samples.len() == MAX_SAMPLES {
            queue.samples.pop_front();
        }
        queue.samples.push_back(frame.into());
        self.changed.notify_one();
    }

    /// The first reason given wins.
    pub fn close(&self, why: Close) {
        let mut queue = lock(&self.queue);
        if queue.close.is_none() {
            queue.close = Some(why);
            if !why.drains() {
                queue.frames.clear();
            }
            queue.samples.clear();
            self.changed.notify_one();
            self.closed.notify_waiters();
        }
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.queue).close.is_some()
    }

    /// Completes once [`Self::close`] has been called.
    pub async fn closed(&self) {
        let closed = self.closed.notified();
        if !self.is_closed() {
            closed.await;
        }
    }

    /// Wait for something to write. For one caller at a time.
    pub async fn next(&self) -> Next {
        loop {
            if let Some(next) = self.take() {
                return next;
            }
            self.changed.notified().await;
        }
    }

    fn take(&self) -> Option<Next> {
        let mut queue = lock(&self.queue);
        let mut frames = vec![];
        let mut bytes = 0;
        while bytes < BATCH_BYTES
            && let Some(frame) = queue.frames.pop_front()
        {
            bytes += frame.len();
            frames.push(frame);
        }
        queue.bytes = queue.bytes.saturating_sub(bytes);
        if bytes < BATCH_BYTES {
            frames.extend(queue.samples.drain(..));
        }
        if !frames.is_empty() {
            return Some(Next::Frames(frames));
        }
        queue.close.map(Next::Close)
    }
}
