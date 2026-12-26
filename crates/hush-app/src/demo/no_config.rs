//! The demo on a phone, which has no Config page.

use hush_core::event::Event;
use hush_net::client::View;
use hush_protocol::{ErrorCode, Failure, Request, Response};

pub fn reset() {}

pub fn answer(_: &View, _: Request) -> (Result<Response, Failure>, Vec<Event>) {
    let failure = Failure::new(ErrorCode::Unsupported, "The demo cannot do this here.");
    (Err(failure), Vec::new())
}
