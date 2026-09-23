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

#[tokio::test]
async fn a_caller_that_asks_and_never_finishes_does_not_hold_the_daemon() {
    // Everything an unauthorised caller controls happens *before* the token is
    // checked: the request line, the headers, and a body it promises and never
    // sends. Without a clock on the whole connection, one line with no end to
    // it or one `Content-Length` that never arrives holds a task and its
    // buffers open for as long as the daemon lives, and nothing caps how many
    // of those a local process may open at once.
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(1);
    let url = server.url(1);
    tokio::spawn(Arc::clone(&server).run(listener));

    let authority = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .expect("an authority")
        .0
        .to_string();

    // Promises a megabyte, sends nothing.
    let mut stalled = TcpStream::connect(&authority).await.expect("connect");
    stalled
        .write_all(
            format!(
                "POST /hooks/1 HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\
                 Content-Length: 1048576\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .expect("write");

    // Sends a header line that never ends.
    let mut endless = TcpStream::connect(&authority).await.expect("connect");
    for _ in 0..64 {
        if endless.write_all(&[b'x'; 4096]).await.is_err() {
            break;
        }
    }

    // Neither delivered anything, and the listener is still serving.
    assert!(hooks.try_recv().is_err());
    assert!(post(&url, &token, STOP).await.contains("200"));
    assert!(hooks.recv().await.is_some());
}

#[tokio::test]
async fn only_a_post_is_a_hook() {
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(1);
    let url = server.url(1);
    tokio::spawn(Arc::clone(&server).run(listener));

    let rest = url.strip_prefix("http://").expect("an http url");
    let (authority, path) = rest.split_once('/').expect("a path");
    let mut stream = TcpStream::connect(authority).await.expect("connect");
    let request = format!(
        "GET /{path}?event=Stop HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("read");
    assert!(answer.contains("401"), "{answer}");
    assert!(hooks.try_recv().is_err());
}

#[tokio::test]
async fn a_body_shorter_than_it_claims_is_not_a_hang() {
    let (server, mut hooks, listener) = HookServer::bind().await.expect("a loopback port");
    let token = server.register(1);
    let url = server.url(1);
    tokio::spawn(Arc::clone(&server).run(listener));

    let rest = url.strip_prefix("http://").expect("an http url");
    let (authority, path) = rest.split_once('/').expect("a path");
    let mut stream = TcpStream::connect(authority).await.expect("connect");
    let request = format!(
        "POST /{path}?event=Stop HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\
         Content-Length: 900\r\n\r\n{{}}"
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    drop(stream);

    // The half-told story is dropped rather than half-believed.
    assert!(hooks.try_recv().is_err());
}
