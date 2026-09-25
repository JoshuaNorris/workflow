//! Entry point: the terminal, the panic hook, and the sources of messages.
//!
//! One of exactly two files allowed to name `termina` (D1); the other is
//! `input/chord.rs`, which translates its key events. Everything below those two
//! is plain data, which is why the same app runs in `tests/` with no terminal at
//! all — and why moving here from crossterm at M3.4 touched these two files and
//! nothing else.

use std::io::{self, Write};
use std::time::Duration;

use ratatui::backend::TerminaBackend;
use ratatui::termina::escape::csi::{Csi, DecPrivateMode, DecPrivateModeCode, Mode};
use ratatui::termina::escape::osc::{ColorOrQuery, DynamicColorNumber, Osc};
use ratatui::termina::{Event, EventReader, PlatformTerminal, Terminal as HostTerminal};
use ratatui::Terminal;
use tokio::sync::mpsc::{self, Sender};

use wf_tui::input::chord;
use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Pref, Theme, Variant};
use wf_tui::{link, run, App, Model, Msg};

/// The modes the app switches on, in the order it does. Leaving undoes them in
/// reverse, on the way out and from the panic hook alike.
///
/// Bracketed paste is the reason this library was chosen (X4): termina reads VT
/// input on Windows too, so a terminal that marks a paste has its markers seen
/// and the paste arrives as one `Event::Paste` — no guessing from key timing.
const MODES: [DecPrivateModeCode; 2] = [
    DecPrivateModeCode::ClearAndEnableAlternateScreen,
    DecPrivateModeCode::BracketedPaste,
];

/// The mouse, unless switched off: presses and the wheel (1000, no motion —
/// nothing here follows the pointer), reported in SGR (1006), which has no
/// ceiling on the column the way the legacy encoding does.
///
/// With these on, the terminal's own click-and-drag selection is taken away;
/// Windows Terminal gives it back while Shift is held (X6). That is the cost,
/// and `WORKFLOW_MOUSE=off` is the way to not pay it.
const MOUSE_MODES: [DecPrivateModeCode; 2] = [
    DecPrivateModeCode::MouseTracking,
    DecPrivateModeCode::SGRMouse,
];

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let mouse = std::env::var("WORKFLOW_MOUSE").map_or(true, |v| {
        !matches!(
            v.to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    });
    let pref = Pref::from_env();
    let (mut terminal, events, detected) = enter(mouse, pref)?;

    let (tx, mut rx) = mpsc::channel(128);
    let keys = tx.clone();
    std::thread::spawn(move || read_terminal(events, keys));

    let caps = Caps::detect();
    // Empty until the daemon's snapshot arrives; the pane says what it is
    // waiting for meanwhile.
    let model = Model::new(
        TreeBuilder::new().build(),
        Theme::resolve(pref, detected, caps),
        caps,
    );
    let address = link::address();
    let outbox = link::spawn(address.clone(), tx);
    let mut app = App::new(model).with_outbox(Box::new(outbox));
    // The loop's way of putting the host terminal back the way the app needs
    // it, for the redraw key and for a resize (T12). It is a callback because
    // these sequences belong here, with the terminal library (D1).
    let mut modes = |out: &mut TerminaBackend<PlatformTerminal>| assert_modes(out, mouse);
    let result = run(&mut app, &mut terminal, &mut rx, &mut modes).await;

    let _ = leave(terminal.backend_mut());
    // Dropping the terminal hands the console its original modes back. The
    // sessions are the daemon's and carry on without us — unless this is the
    // one way out that takes them with it, which is said here rather than
    // through the link task, because that task is not guaranteed another turn
    // before the process goes.
    drop(terminal);
    if app.asked_to_stop_the_daemon() {
        let _ = link::shutdown(&address).await;
    }
    result
}

/// How long the terminal gets to answer the background question.
///
/// Short on purpose. Most terminals answer in under a millisecond; the ones
/// that do not answer at all — conhost, a pipe, an editor's built-in terminal
/// — never will, and every millisecond spent finding that out is a millisecond
/// before the first frame. Nothing is lost by giving up: the answer would only
/// have chosen a palette, and there is a good default and an override.
const BACKGROUND_TIMEOUT: Duration = Duration::from_millis(120);

/// Ask the terminal what colour its background is, and work out which palette
/// suits it.
///
/// `COLORFGBG` first, because it is already in the environment and costs
/// nothing. Otherwise OSC 11, which is the one question in this app that
/// *waits* for the terminal — hence the timeout, and hence being done here,
/// once, before the loop exists.
///
/// This is the only place a terminal reply is read outside the reader thread,
/// which is why it has to happen before that thread starts: after it, the reply
/// would be swallowed by the filter that keeps escape responses out of the
/// message channel.
fn background(out: &mut PlatformTerminal) -> Option<Variant> {
    if let Some(variant) = std::env::var("COLORFGBG")
        .ok()
        .as_deref()
        .and_then(Variant::from_colorfgbg)
    {
        return Some(variant);
    }

    let query = Osc::ChangeDynamicColors(
        DynamicColorNumber::TextBackgroundColor,
        vec![ColorOrQuery::Query],
    );
    // A terminal that cannot be written to has bigger problems than its
    // palette, and the next thing that writes will report them.
    write!(out, "{query}").ok()?;
    out.flush().ok()?;

    let is_background = |event: &Event| {
        matches!(
            event,
            Event::Osc(Osc::ChangeDynamicColors(
                DynamicColorNumber::TextBackgroundColor,
                _
            ))
        )
    };
    if !out.poll(is_background, Some(BACKGROUND_TIMEOUT)).ok()? {
        return None;
    }
    let Ok(Event::Osc(Osc::ChangeDynamicColors(_, colors))) = out.read(is_background) else {
        return None;
    };
    // A terminal answering its own query with `?` would be nonsense, but it is
    // a shape the type allows, so it is a `None` rather than a panic.
    match colors.first() {
        Some(ColorOrQuery::Color(c)) => Some(Variant::from_background(c.red, c.green, c.blue)),
        _ => None,
    }
}

/// Raw mode, the alternate screen, bracketed paste, the mouse when wanted, and
/// a panic hook that undoes them all before the panic message prints.
///
/// Without the hook, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly. termina runs it with a fresh handle
/// to the console and restores the console's own modes after it.
///
/// The background question is asked here and only here, because here is the
/// one moment it can be: raw mode is on, so the reply will not be echoed or
/// line-buffered, and the reader thread has not started, so the reply has not
/// yet been thrown away by the filter that keeps escape responses out of the
/// message channel. It is skipped entirely unless the answer could change
/// anything — an explicit `dark` or `light` costs no round trip.
fn enter(
    mouse: bool,
    pref: Pref,
) -> io::Result<(
    Terminal<TerminaBackend<PlatformTerminal>>,
    EventReader,
    Option<Variant>,
)> {
    let mut output = PlatformTerminal::new()?;
    arm(&mut output, mouse)?;

    let detected = match pref {
        Pref::Auto => background(&mut output),
        _ => None,
    };

    let events = output.event_reader();
    let terminal = Terminal::new(TerminaBackend::new(output))?;
    Ok((terminal, events, detected))
}

/// Everything done to a terminal on the way in: raw mode, the panic hook, and
/// the modes — in that order, so the first thing that can go wrong already has
/// somewhere to land.
///
/// Generic over the terminal rather than taking the platform's one, so the
/// panic test can watch it arm a terminal that records instead of a console
/// (T14). `set_panic_hook` is the reason it has to: it wants a real console
/// handle to give the hook, and there is no making one of those in a test.
fn arm<T: HostTerminal>(out: &mut T, mouse: bool) -> io::Result<()> {
    out.enter_raw_mode()?;
    out.set_panic_hook(restore);
    assert_modes(out, mouse)
}

/// Every mode the app runs in, written into a terminal. Called on the way in,
/// and again whenever the host may have been put back to its own defaults by
/// something outside the app — the redraw key, and every resize (T12).
///
/// Writing a mode that is already set costs a handful of bytes and nothing
/// else, which is what makes re-asserting them worth doing on a resize rather
/// than only when somebody asks.
///
/// Raw mode is not here. It is a console-driver setting rather than an escape
/// sequence, it is undone by leaving the process, and nothing a child does can
/// reach it: the app never passes a child's bytes through to the host (L1 D3).
fn assert_modes(out: &mut impl Write, mouse: bool) -> io::Result<()> {
    let mouse_modes = if mouse { &MOUSE_MODES[..] } else { &[] };
    for mode in MODES.iter().chain(mouse_modes) {
        write!(out, "{}", set(*mode, true))?;
    }
    out.flush()
}

/// What the panic hook does: put the terminal back before the message prints.
///
/// A named function rather than a closure inside `enter` so the panic test can
/// drive the same code the hook runs (T14).
fn restore(out: &mut impl Write) {
    let _ = leave(out);
}

/// Switch off what `enter` switched on, and show the cursor the frames hid.
/// The mouse modes go off whether or not they were on; switching off a mode
/// that is already off costs nothing.
fn leave(out: &mut impl Write) -> io::Result<()> {
    for mode in MODES.iter().chain(&MOUSE_MODES).rev() {
        write!(out, "{}", set(*mode, false))?;
    }
    write!(out, "{}", set(DecPrivateModeCode::ShowCursor, true))?;
    out.flush()
}

fn set(mode: DecPrivateModeCode, on: bool) -> Csi {
    let mode = DecPrivateMode::Code(mode);
    Csi::Mode(if on {
        Mode::SetDecPrivateMode(mode)
    } else {
        Mode::ResetDecPrivateMode(mode)
    })
}

/// Blocking terminal reads, on a thread of their own.
///
/// termina's reader is a cloneable handle onto the console's input, made to be
/// read from wherever is convenient. A dedicated OS thread that blocks on it and
/// hands finished messages to the runtime keeps the loop a plain `select!` over
/// one channel, and ends when the process does.
///
/// The filter keeps back what is not input — replies to queries the app never
/// makes — so they neither wake the loop nor get mistaken for keys.
fn read_terminal(events: EventReader, tx: Sender<Msg>) {
    loop {
        let Ok(event) = events.read(|e| !e.is_escape()) else {
            return;
        };
        let msg = match event {
            Event::Key(key) => match chord::from_event(key) {
                Some(chord) => Msg::Key(chord),
                None => continue,
            },
            Event::Mouse(mouse) => match chord::from_mouse(mouse) {
                Some(mouse) => Msg::Mouse(mouse),
                None => continue,
            },
            Event::Paste(text) => Msg::Paste(text),
            Event::WindowResized(_) => Msg::Resize,
            _ => continue,
        };
        // The receiver is gone: the app has quit and this thread is finished.
        if tx.blocking_send(msg).is_err() {
            return;
        }
    }
}
