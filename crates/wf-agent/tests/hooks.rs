//! The hook channel, over a real socket.
//!
//! The unit tests cover what a payload means; this covers the part that can
//! only be wrong on the wire — the URL an agent is given, the token that
//! authorises it, and the answer a hook gets back. A hook that hangs waiting
//! for a response stalls the agent that sent it, so "it replies, always" is as
//! much a requirement as "it delivers".

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use wf_agent::hooks::{HookEvent, HookServer, Settings};

/// POST a body to `url` with `token`, and answer with the status line.
async fn post(url: &str, token: &str, body: &str) -> String {
    let rest = url.strip_prefix("http://").expect("an http url");
    let (authority, path) = rest.split_once('/').expect("a path");
    let mut stream = TcpStream::connect(authority).await.expect("connect");
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("read");
    answer.lines().next().unwrap_or_default().to_string()
}

const STOP: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"all done"}"#;

#[tokio::test]
async fn a_hook_lands_as_an_event_for_the_agent_that_sent_it() {
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(7);
    let url = server.url(7);
    tokio::spawn(Arc::clone(&server).run(listener));

    assert!(post(&url, &token, STOP).await.contains("200"));
    let (agent, event) = hooks.recv().await.expect("an event");
    assert_eq!(agent, 7);
    assert_eq!(
        event,
        HookEvent::Stopped {
            last_message: Some("all done".into())
        }
    );
}

#[tokio::test]
async fn another_local_process_cannot_paint_your_rows() {
    // The port is loopback, and on Windows that means anything local can reach
    // it. The token is the whole of the defence, so it has to be the whole of
    // the defence.
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    server.register(7);
    let url = server.url(7);
    tokio::spawn(Arc::clone(&server).run(listener));

    assert!(post(&url, "not-the-token", STOP).await.contains("401"));
    assert!(post(&url, "", STOP).await.contains("401"));
    // An agent id nobody registered looks exactly the same from outside.
    let other = url.replace("/7", "/9999");
    assert!(post(&other, "not-the-token", STOP).await.contains("401"));
    assert!(
        hooks.try_recv().is_err(),
        "nothing should have been delivered"
    );
}

#[tokio::test]
async fn a_forgotten_agent_stops_being_listened_to() {
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(7);
    let url = server.url(7);
    tokio::spawn(Arc::clone(&server).run(listener));

    assert!(post(&url, &token, STOP).await.contains("200"));
    hooks.recv().await.expect("the first one lands");

    server.forget(7);
    assert!(post(&url, &token, STOP).await.contains("401"));
    assert!(hooks.try_recv().is_err());
}

#[tokio::test]
async fn a_payload_we_cannot_use_is_still_answered() {
    // The agent blocks on the response. Whatever we think of the body, it gets
    // one — a hook that never answers is a session that stops typing.
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(1);
    let url = server.url(1);
    tokio::spawn(Arc::clone(&server).run(listener));

    assert!(post(&url, &token, "{}").await.contains("200"));
    assert!(post(&url, &token, "").await.contains("200"));
    assert!(post(&url, &token, "]not json[").await.contains("200"));
    assert!(hooks.try_recv().is_err(), "none of those means anything");
}

#[test]
fn the_settings_file_points_at_the_url_the_agent_was_given() {
    let json = Settings::json("http://127.0.0.1:4242/hooks/7", "tok");
    assert!(json.contains("http://127.0.0.1:4242/hooks/7?event=Stop"));
    assert!(json.contains("Bearer tok"));
}
