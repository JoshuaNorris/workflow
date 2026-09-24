//! Record what a real program sends, as a conformance fixture (L1 M1.6).
//!
//! The harness is only worth what its fixtures are worth, and a fixture we
//! wrote by hand proves that the emulator agrees with our idea of a program
//! rather than with a program. So this runs the real thing under a real
//! pseudoconsole and keeps every byte it sent.
//!
//! It is the daemon's own path, deliberately: the same PTY crate, and a
//! [`Screen`] fed the same bytes so the child's questions are answered while it
//! runs. Without that a Windows child never gets past its startup cursor query
//! and the fixture is empty.
//!
//! ```text
//! cargo run -p wf-daemon --example record -- \
//!     --out crates/wf-screen/tests/fixtures/powershell.120x30.log \
//!     --cols 120 --rows 30 --for 6000 \
//!     --send 800:"Get-ChildItem\r" \
//!     -- powershell.exe -NoProfile
//! ```
//!
//! `--send <ms>:<text>` types something once the child has had a moment;
//! `--resize <ms>:<cols>x<rows>` moves the terminal under it. `\r`, `\n`, `\t`,
//! `\e` and `\\` mean what they look like. The file name carries the size it
//! was recorded at, which is what the conformance test reads it back with.
//!
//! **The log ends where the watching ends.** A child we stop is sent a hangup,
//! and a full-screen program answers one by leaving the alternate screen and
//! saying so; `vim` prints "Caught deadly signal HUP" over the file it was
//! showing. That is us in the recording rather than the program, so the log is
//! taken before the kill. A child that left on its own is drained first
//! instead, because none of what it said is ours.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use wf_screen::Screen;

const USAGE: &str = "\
usage: record --out FILE [--cols N] [--rows N] [--for MS]
              [--send MS:TEXT]... [--resize MS:COLSxROWS]...
              -- PROGRAM [ARG]...";

fn main() {
    let options = match Options::read() {
        Ok(options) => options,
        Err(why) => {
            eprintln!("record: {why}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(why) = record(&options) {
        eprintln!("record: {why}");
        std::process::exit(1);
    }
}

struct Options {
    out: PathBuf,
    cols: u16,
    rows: u16,
    run_for: Duration,
    /// Typed at the child, each after its own delay from the start.
    sends: Vec<(Duration, Vec<u8>)>,
    /// The terminal moved under it, likewise.
    resizes: Vec<(Duration, u16, u16)>,
    program: String,
    args: Vec<String>,
}

impl Options {
    fn read() -> Result<Options, String> {
        let mut out = None;
        let (mut cols, mut rows) = (120u16, 30u16);
        let mut run_for = Duration::from_secs(6);
        let mut sends = Vec::new();
        let mut resizes = Vec::new();
        let mut rest: Vec<String> = Vec::new();

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            let value = |args: &mut dyn Iterator<Item = String>| {
                args.next().ok_or(format!("{arg} wants a value"))
            };
            match arg.as_str() {
                "--out" => out = Some(PathBuf::from(value(&mut args)?)),
                "--cols" => {
                    cols = value(&mut args)?
                        .parse()
                        .map_err(|_| "--cols wants a number")?
                }
                "--rows" => {
                    rows = value(&mut args)?
                        .parse()
                        .map_err(|_| "--rows wants a number")?
                }
                "--for" => {
                    let ms: u64 = value(&mut args)?
                        .parse()
                        .map_err(|_| "--for wants milliseconds")?;
                    run_for = Duration::from_millis(ms);
                }
                "--send" => {
                    let value = value(&mut args)?;
                    let (at, text) = split(&value)?;
                    sends.push((at, unescape(text)));
                }
                "--resize" => {
                    let value = value(&mut args)?;
                    let (at, size) = split(&value)?;
                    let (c, r) = size
                        .split_once('x')
                        .ok_or("--resize wants MS:COLSxROWS".to_string())?;
                    let c = c.parse().map_err(|_| "--resize wants numbers")?;
                    let r = r.parse().map_err(|_| "--resize wants numbers")?;
                    resizes.push((at, c, r));
                }
                "--" => {
                    rest.extend(args.by_ref());
                    break;
                }
                other => return Err(format!("unknown option {other}")),
            }
        }

        let mut rest = rest.into_iter();
        let program = rest.next().ok_or("no program to run")?;
        Ok(Options {
            out: out.ok_or("--out is required")?,
            cols,
            rows,
            run_for,
            sends,
            resizes,
            program,
            args: rest.collect(),
        })
    }
}

/// `MS:REST`, which is how both timed options are spelled.
fn split(value: &str) -> Result<(Duration, &str), String> {
    let (ms, rest) = value
        .split_once(':')
        .ok_or_else(|| format!("{value} should be MS:..."))?;
    let ms: u64 = ms.parse().map_err(|_| format!("{ms} is not a number"))?;
    Ok((Duration::from_millis(ms), rest))
}

fn unescape(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    let mut buf = [0u8; 4];
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('e') => out.push(0x1b),
            Some('\\') => out.push(b'\\'),
            Some(other) => {
                out.push(b'\\');
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    out
}

fn record(options: &Options) -> Result<(), String> {
    let pair = native_pty_system()
        .openpty(size(options.cols, options.rows))
        .map_err(|e| e.to_string())?;

    let mut cmd = CommandBuilder::new(&options.program);
    cmd.args(&options.args);
    cmd.cwd(std::env::current_dir().map_err(|e| e.to_string())?);
    cmd.env("TERM", "xterm-256color");
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = Arc::new(Mutex::new(
        pair.master.take_writer().map_err(|e| e.to_string())?,
    ));

    // Every byte, exactly as it arrived, in one file - and the same bytes
    // through a screen, whose job here is only to answer the child.
    let log = Arc::new(Mutex::new(Vec::new()));
    let keeping = Arc::clone(&log);
    let answering = Arc::clone(&writer);
    let (cols, rows) = (options.cols, options.rows);
    let reading = std::thread::spawn(move || {
        let mut screen = Screen::new(cols, rows);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    keeping.lock().expect("log").extend_from_slice(&buf[..n]);
                    screen.feed(&buf[..n]);
                    let replies = screen.take_replies();
                    if !replies.is_empty() {
                        let mut writer = answering.lock().expect("writer");
                        let _ = writer.write_all(&replies).and_then(|()| writer.flush());
                    }
                }
            }
        }
    });

    let started = Instant::now();
    let mut sends = options.sends.clone();
    let mut resizes = options.resizes.clone();
    sends.sort_by_key(|(at, _)| *at);
    resizes.sort_by_key(|(at, ..)| *at);
    let (mut next_send, mut next_resize) = (0, 0);
    let mut left_on_its_own = false;
    while started.elapsed() < options.run_for {
        while next_send < sends.len() && sends[next_send].0 <= started.elapsed() {
            let mut writer = writer.lock().expect("writer");
            let _ = writer
                .write_all(&sends[next_send].1)
                .and_then(|()| writer.flush());
            next_send += 1;
        }
        while next_resize < resizes.len() && resizes[next_resize].0 <= started.elapsed() {
            let (_, cols, rows) = resizes[next_resize];
            let _ = pair.master.resize(size(cols, rows));
            next_resize += 1;
        }
        if child.try_wait().ok().flatten().is_some() {
            left_on_its_own = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // **The fixture ends where the watching ends.** A child we end is sent a
    // hangup, and a full-screen program answers one by leaving the alternate
    // screen and saying so — `vim` prints "Caught deadly signal HUP" over the
    // file it was showing. That is us in the recording, not the program, and a
    // golden of it is a golden of our own teardown. So the log is taken before
    // the kill. A child that left on its own is the other case: there is
    // nothing of ours in what it said, and the last of it may still be in
    // flight, so that one is drained first.
    let bytes = if left_on_its_own {
        drop(pair.master);
        let _ = reading.join();
        log.lock().expect("log").clone()
    } else {
        let bytes = log.lock().expect("log").clone();
        let _ = child.kill();
        let _ = child.wait();
        drop(pair.master);
        let _ = reading.join();
        bytes
    };

    if let Some(parent) = options.out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&options.out, &bytes).map_err(|e| e.to_string())?;
    eprintln!(
        "record: {} bytes from {} into {}",
        bytes.len(),
        options.program,
        options.out.display()
    );
    Ok(())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}
