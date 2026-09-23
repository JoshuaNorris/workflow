//! The M4 spike: what does a `Stop` hook payload say about background work?
//!
//! The whole of Layer 4's status machine turns on one unknown. `Stop` fires
//! when the *foreground* turn ends, but Claude Code runs Task-tool subagents in
//! the background, so a naive `Stop -> done` paints a green dot while five
//! subagents are still working — the exact lie this product exists to prevent.
//! Nebula answers it with ~400 lines of subagent bookkeeping. Our captured
//! `Stop` payload carries `"background_tasks":[]` and `"session_crons":[]`, and
//! if those enumerate live subagents the same gate is ten lines.
//!
//! This is the half-day experiment that decides which. It listens on loopback,
//! prints every hook POST it is sent, and writes them all to a file.
//!
//! No dependencies: a blocking listener, a thread per connection, and enough
//! HTTP to read a `Content-Length` body and answer `200`. That is also a fair
//! preview of what the real hook channel needs, which is the other half of why
//! the spike is written in Rust rather than in a shell.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

fn main() -> std::io::Result<()> {
    let out = std::env::args().nth(1).unwrap_or_else(|| "hooks.log".into());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let log = Arc::new(Mutex::new(
        OpenOptions::new().create(true).append(true).open(&out)?,
    ));

    println!("listening on http://127.0.0.1:{port}/h");
    println!("writing to {out}");
    println!();
    println!("settings JSON for --settings (one event shown; the runner writes them all):");
    println!(
        r#"  {{"hooks":{{"Stop":[{{"hooks":[{{"type":"http","url":"http://127.0.0.1:{port}/h?event=Stop"}}]}}]}}}}"#
    );
    println!();

    for stream in listener.incoming() {
        let stream = stream?;
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            if let Err(e) = serve(stream, &log) {
                eprintln!("connection failed: {e}");
            }
        });
    }
    Ok(())
}

fn serve(mut stream: TcpStream, log: &Mutex<std::fs::File>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;

    let mut length = 0usize;
    let mut auth = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("authorization:") {
            auth = line.trim().to_string();
        }
    }

    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body);

    let entry = format!(
        "--- {}\n{}\n{}\n\n",
        request.trim(),
        if auth.is_empty() { "(no auth header)" } else { &auth },
        body
    );
    print!("{entry}");
    std::io::stdout().flush()?;
    log.lock().expect("log").write_all(entry.as_bytes())?;

    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    stream.flush()
}
