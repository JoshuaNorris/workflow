//! A real child under a real PTY, end to end: spawn it, parse what it prints,
//! send back what the emulator answers, and see it exit.
//!
//! This is the test that would hang if the cursor query went unanswered —
//! ConPTY holds the child at startup until it hears back (L1 D0). So it runs
//! under a timeout, and a timeout is the failure it exists to catch.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::timeout;

use wf_tui::term::{LocalPty, LocalScreen, PaneIo, ScreenView, Shell};
use wf_tui::Msg;

const MARKER: &str = "hello-from-the-pty";

fn echo() -> Shell {
    if cfg!(windows) {
        Shell {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), format!("echo {MARKER}")],
        }
    } else {
        Shell {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo {MARKER}")],
        }
    }
}

fn screen_text(screen: &LocalScreen) -> String {
    (0..screen.history_len())
        .filter_map(|line| screen.row(line))
        .map(|row| row.map(|c| c.ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_real_child_prints_into_the_screen_and_exits() {
    let (tx, mut rx) = mpsc::channel(64);
    let mut pty = LocalPty::spawn(&echo(), 80, 24, tx).expect("spawn");
    let mut screen = LocalScreen::new(80, 24);

    let mut exit = None;
    let outcome = timeout(Duration::from_secs(20), async {
        while let Some(msg) = rx.recv().await {
            match msg {
                Msg::PaneOutput(bytes) => {
                    screen.feed(&bytes);
                    let replies = screen.take_replies();
                    if !replies.is_empty() {
                        pty.write(&replies);
                    }
                }
                Msg::PaneExited(code) => exit = Some(code),
                _ => {}
            }
            // Either can come first: output can trail the exit by a read or two.
            if exit.is_some() && screen_text(&screen).contains(MARKER) {
                break;
            }
        }
    })
    .await;

    assert!(
        outcome.is_ok(),
        "the child never finished — was the cursor query answered?\n{}",
        screen_text(&screen)
    );
    assert!(screen_text(&screen).contains(MARKER));
    assert_eq!(exit, Some(Some(0)));
}

#[test]
fn the_shell_is_named_after_its_program() {
    let shell = Shell {
        program: r"C:\Program Files\PowerShell\7\pwsh.exe".into(),
        args: Vec::new(),
    };
    if cfg!(windows) {
        assert_eq!(shell.name(), "pwsh");
    }
    let shell = Shell {
        program: "/usr/bin/zsh".into(),
        args: Vec::new(),
    };
    assert_eq!(shell.name(), "zsh");
}
