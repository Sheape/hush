use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    time::{Instant, Interval, MissedTickBehavior},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::protocol::{CloseFrame, WebSocketConfig},
};

#[derive(Debug, Clone, Copy)]
pub struct Heartbeat {
    pub ping: Duration,
    pub dead: Duration,
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self {
            ping: Duration::from_secs(5),
            dead: Duration::from_secs(15),
        }
    }
}

impl Heartbeat {
    pub fn every(ping: Duration) -> Self {
        let ping = ping.min(Duration::from_secs(5 * 60));
        Self {
            ping,
            dead: ping * 3,
        }
    }

    pub(crate) fn check(&self) -> Interval {
        every(self.dead / 10)
    }
}

pub(crate) fn every(period: Duration) -> Interval {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

#[derive(Debug, Clone)]
pub(crate) struct Seen(Arc<(Instant, AtomicU64)>);

impl Seen {
    fn new() -> Self {
        Self(Arc::new((Instant::now(), AtomicU64::new(0))))
    }
    fn touch(&self) {
        let micros = self.0.0.elapsed().as_micros() as u64;
        self.0.1.store(micros, Ordering::Relaxed);
    }
    pub fn at(&self) -> Instant {
        self.0.0 + Duration::from_micros(self.0.1.load(Ordering::Relaxed))
    }
}

pub(crate) trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

pub(crate) struct Stream {
    io: Box<dyn Io>,
    seen: Seen,
}

impl Stream {
    pub fn new(io: impl Io + 'static) -> (Self, Seen) {
        let seen = Seen::new();
        let stream = Self {
            io: Box::new(io),
            seen: seen.clone(),
        };
        (stream, seen)
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.io).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.seen.touch();
        }
        poll
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

pub(crate) type Socket = WebSocketStream<Stream>;

pub(crate) fn config(max: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(max.min(64 << 10))
        .write_buffer_size(64 << 10)
        .max_frame_size(Some(max))
        .max_message_size(Some(max))
}

pub(crate) fn closed_because(close: Option<CloseFrame>) -> String {
    match close {
        Some(close) if !close.reason.is_empty() => {
            format!("The daemon closed the connection: {}.", close.reason)
        }
        _ => "The daemon closed the connection.".into(),
    }
}
