//! Just enough HTTP for one OpenCode server on this machine.

use crate::HarnessError;
use base64::{Engine, prelude::BASE64_STANDARD};
use http_body_util::{BodyExt, Full};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    header,
};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::{fmt, time::Duration};
use tokio::{net::TcpStream, time::timeout};

/// Generous, because a server that is still loading plugins answers late.
const ANSWER: Duration = Duration::from_secs(10);
/// The server sends a comment every 15 s, so longer silence means the stream is dead.
const SILENCE: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
pub struct Client {
    /// `127.0.0.1:port`.
    authority: String,
    authorization: String,
}

#[derive(Debug)]
pub struct CallError {
    /// `None` when the server did not answer at all.
    pub status: Option<u16>,
    pub message: String,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<CallError> for HarnessError {
    fn from(e: CallError) -> Self {
        Self::Protocol(format!("OpenCode: {}", e.message))
    }
}

fn unreachable(e: impl fmt::Display) -> CallError {
    CallError {
        status: None,
        message: format!("its server does not answer: {e}"),
    }
}

impl Client {
    pub fn new(url: &str, password: &str) -> Self {
        let authority = url.trim_start_matches("http://").trim_end_matches('/');
        let login = BASE64_STANDARD.encode(format!("opencode:{password}"));
        Self {
            authority: authority.into(),
            authorization: format!("Basic {login}"),
        }
    }

    /// Send a request and return the JSON answer, `Null` if there is none.
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, CallError> {
        let exchange = async {
            let response = self.send(method, path, body).await?;
            let status = response.status();
            let json = is(&response, "application/json");
            let body = response.into_body().collect().await.map_err(unreachable)?;
            let body = body.to_bytes();
            let answer = match json {
                true => serde_json::from_slice(&body).unwrap_or(Value::Null),
                false => Value::Null,
            };
            if !status.is_success() {
                let why = answer["message"].as_str().or(answer["_tag"].as_str());
                return Err(CallError {
                    status: Some(status.as_u16()),
                    message: why.map_or_else(|| format!("HTTP {status}"), Into::into),
                });
            }
            if !json && !body.is_empty() {
                // OpenCode answers paths it does not know with its web page.
                return Err(CallError {
                    status: Some(404),
                    message: format!("this version does not know {method} {path}"),
                });
            }
            Ok(answer)
        };
        timeout(ANSWER, exchange).await.map_err(unreachable)?
    }

    /// Subscribe to the server's events.
    pub async fn events(&self) -> Result<Events, CallError> {
        let connect = self.send("GET", "/api/event", None);
        let response = timeout(ANSWER, connect).await.map_err(unreachable)??;
        if !response.status().is_success() || !is(&response, "text/event-stream") {
            return Err(CallError {
                status: Some(response.status().as_u16()),
                message: "no event stream".into(),
            });
        }
        Ok(Events {
            body: response.into_body(),
            lines: Lines::default(),
        })
    }

    /// One connection per request: they are few and local.
    async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response<Incoming>, CallError> {
        let stream = TcpStream::connect(&self.authority)
            .await
            .map_err(unreachable)?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(unreachable)?;
        // Ends when the response body is read or dropped.
        tokio::spawn(connection);
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, &self.authority)
            .header(header::AUTHORIZATION, &self.authorization)
            .header(
                header::USER_AGENT,
                concat!("hush/", env!("CARGO_PKG_VERSION")),
            );
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map(Value::to_string).unwrap_or_default();
        let request = request
            .body(Full::new(Bytes::from(body)))
            .map_err(unreachable)?;
        sender.send_request(request).await.map_err(unreachable)
    }
}

fn is(response: &Response<Incoming>, mime: &str) -> bool {
    let kind = response.headers().get(header::CONTENT_TYPE);
    kind.is_some_and(|k| k.as_bytes().starts_with(mime.as_bytes()))
}

/// Percent-encode everything but unreserved characters and those in `keep`.
pub fn encode(text: &str, keep: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => char::from(b).to_string(),
            b if keep.as_bytes().contains(&b) => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

pub struct Events {
    body: Incoming,
    lines: Lines,
}

impl Events {
    /// The next event, or `None` once the stream has ended for any reason.
    pub async fn next(&mut self) -> Option<Value> {
        loop {
            if let Some(event) = self.lines.next_event() {
                return Some(event);
            }
            let frame = timeout(SILENCE, self.body.frame()).await.ok()??.ok()?;
            if let Some(data) = frame.data_ref() {
                self.lines.buffer.extend_from_slice(data);
            }
        }
    }
}

/// Splits a stream into events. OpenCode sends only `data:` lines and comments.
#[derive(Default)]
struct Lines {
    buffer: Vec<u8>,
    /// How much of `buffer` was searched without finding a line end.
    searched: usize,
    data: Vec<u8>,
}

impl Lines {
    fn next_event(&mut self) -> Option<Value> {
        loop {
            let rest = &self.buffer[self.searched..];
            let Some(end) = rest.iter().position(|b| *b == b'\n') else {
                self.searched = self.buffer.len();
                return None;
            };
            let line: Vec<u8> = self.buffer.drain(..=self.searched + end).collect();
            self.searched = 0;
            let line = line.trim_ascii_end();
            if let Some(data) = line.strip_prefix(b"data:") {
                self.data.extend_from_slice(data);
            } else if line.is_empty() && !self.data.is_empty() {
                let data = std::mem::take(&mut self.data);
                match serde_json::from_slice(&data) {
                    Ok(event) => return Some(event),
                    Err(e) => tracing::debug!("skipped an unreadable OpenCode event: {e}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_survive_any_split_and_comments() {
        let stream =
            "data: {\"a\":\"é\"}\n\n: heartbeat\n\ndata: broken\n\ndata: {\"b\":2}\r\n\r\n";
        for size in [1, 2, 7, 1000] {
            let mut lines = Lines::default();
            let mut seen = vec![];
            for chunk in stream.as_bytes().chunks(size) {
                lines.buffer.extend_from_slice(chunk);
                seen.extend(std::iter::from_fn(|| lines.next_event()));
            }
            assert_eq!(seen, [json!({"a": "é"}), json!({"b": 2})]);
        }
    }

    #[test]
    fn paths_are_encoded() {
        assert_eq!(encode("/a b/é", ""), "%2Fa%20b%2F%C3%A9");
        assert_eq!(encode("/a b?", "/"), "/a%20b%3F");
    }
}
