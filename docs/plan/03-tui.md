# Layer 3 — Terminal UI

## What this layer is responsible for

Everything the user sees and types: the ratatui application shell, the project → worktree →
session tree with its rolled-up status dots, the embedded pane that renders an agent's live
screen, key routing between the tree / overlays / attached pane, scrollback and mouse, and the
colour palette. It owns no PTY, no protocol, no persistence and no agent-specific behaviour — it
consumes a screen model from Layer 1 and session state from Layer 2, and gives Layer 4 a narrow
way to contribute status and badges.

All library facts below were verified against crates.io, docs.rs and raw GitHub sources on
2026-09-21, and against nebula's own resolved `Cargo.lock`. Where something is unverified or
contested I say so.

---

## Key decisions

### D1 — TUI framework: `ratatui` 0.30, `crossterm` backend, with a named exit to `termina`

**Verified state of the world:**

| Crate | Version | Released | Notes |
|---|---|---|---|
| `ratatui` | **0.30.2** | 2026-06-19 | MSRV **1.88**. Split into `ratatui-core` / `-widgets` / `-crossterm` in 0.30; `ratatui` is now a facade. Crossterm is still the default backend and still re-exported. |
| `crossterm` | **0.29.0** | 2025-04-05 | ~18 months old. 170 open issues. A breaking 0.30 is staged on master (edition 2024, MSRV 1.85) but **not cut**. |
| `termina` | **0.4.0** | 2026-08-31 | helix-editor org. `ratatui-termina` 0.1.0 is a first-class 0.30 backend. |

**Options.** (a) ratatui + crossterm. (b) ratatui + `termina`. (c) ratatui + termion — unix only,
`ratatui-termion` is literally `cfg(not(windows))`-gated, disqualified. (d) `cursive` — retained
tree, heavier, weaker Windows story.

**DECIDED AT M3.4: termina** — see that entry for the probe's evidence and what the switch was.
Everything below is the original reasoning, kept because it is why the adapter rule existed and
why the switch cost two files.

**RECOMMENDATION: ratatui 0.30 + crossterm 0.29 to start, behind a thin backend adapter, with an
explicit re-evaluation of `termina` at M3.4.**

Crossterm is the mature, default, well-trodden path and it is what nebula ships. But it has one
structural limitation on Windows that we will hit, and it is worth understanding *now* rather
than discovering it in month two:

> **crossterm never parses ANSI input on Windows.** `src/event/read.rs` unconditionally selects
> `WindowsEventSource`, which reads `INPUT_RECORD`s through the console API. It never enables
> `ENABLE_VIRTUAL_TERMINAL_INPUT`.

Three consequences follow, all verified in crossterm 0.29's source:

1. **No kitty keyboard protocol, ever.** `PushKeyboardEnhancementFlags` has
   `is_ansi_code_supported() -> false` on Windows and a winapi path that returns
   `ErrorKind::Unsupported`. `supports_keyboard_enhancement()` is hard-coded `Ok(false)` on
   Windows. (Open as crossterm #1022.) Note this is now a *crossterm* limitation, not a terminal
   one — Windows Terminal shipped KKP in Preview 1.25.622.0 on 2026-03-05.
2. **No bracketed paste.** `EnableBracketedPaste` emits `CSI ?2004h` but the input side never
   parses `ESC[200~`, so **`Event::Paste` is never produced on Windows**. Worse, crossterm #962
   reports that enabling it on Windows actively corrupts pasted newlines into Ctrl+Enter. See X4
   — this matters, because pasting a prompt into an agent is a core gesture of this product.
3. **No AltGr handling** distinct from Ctrl+Alt.

`termina` fixes all three by speaking VT on Windows through ConPTY (Windows 10.0.17763+). Its own
feature table claims KKP, bracketed paste and AltGr in VT mode, none in legacy mode. It is young
(0.4.0; the ratatui backend is 0.1.0) and the ecosystem around it is thin, so it is not the
starting choice — but it is the named escape hatch, and bracketed paste is the thing most likely
to force the switch.

**Practical setup:**
- `ratatui = { version = "0.30", features = ["crossterm_0_29"] }`, and take crossterm via
  ratatui's pinned backend feature rather than declaring it independently — two crossterm versions
  in one graph is a silent, miserable bug class (raw mode toggled on one, events read from the
  other). Nebula does exactly this.
- Use ratatui 0.30's `ratatui::init()` / `ratatui::restore()` / `DefaultTerminal` for M3.0; drop to
  manual setup only when we need the extra modes.
- Keep every crossterm type behind `input/chord.rs` and `main.rs`. Nothing under `view/`,
  `model/` or `update/` should name `crossterm` at all. That is what makes a termina evaluation a
  two-day spike instead of a rewrite.
- MSRV 1.88, and note ratatui 0.30's `Backend` gained an associated `Error` type — every terminal
  method now returns `B::Error`, not `io::Error`.

**Floor we declare: Windows 10 1809 (build 17763) or later**, because that is where the console
gained reliable VT processing and it is also termina's floor. Windows Terminal is the primary
target (1.24.11911.0 is installed on this machine and is the OS default terminal); conhost is
degraded-but-working (X8).

**Cost of being wrong:** low if the adapter rule is kept, high if it is not. Enforce it in the CI
check: grep for `crossterm` outside the two allowed files.

---

### D2 — App architecture: how we avoid a 6,000-line `ui.rs`

Nebula's numbers are the evidence: `ui.rs` is 8,085 lines, `app.rs` 5,277, `event_loop.rs` 35,398
(806 production + ~34,600 inline tests). This did not happen through carelessness. It happened
through four specific choices, each individually reasonable and collectively fatal.

**Options.** (a) Nebula's shape — one `App` god-struct, free functions
`draw_x(f, app: &mut App, area)`, one `Overlay` enum matched in a mega-`fn draw_overlay`, tests
inline. (b) Full Elm/TEA framework — `Model`/`Msg`/`update`/`view`, a `Cmd` executor,
subscriptions, nested components with message mapping. (c) Retained widget tree.

**RECOMMENDATION: (b) stripped down — Model / Msg / `update` / `view` with a plain `Vec<Effect>`,
no framework — plus four hard structural rules that are the actual load-bearing part.**

The Elm shape alone does not prevent a god file. These do:

**Rule 1 — `view` takes `&Model`, never `&mut`.** This is the single most important line in this
document. Nebula's signature is `pub fn draw(f: &mut Frame, app: &mut App)`, and *that* is why
`ui.rs` is 8,000 lines: the draw is also where hit regions get registered, panel widths get
normalised, scroll offsets get clamped, the host cursor position gets written back, and each
overlay's last-drawn rect gets stored. Once drawing may mutate, drawing absorbs logic.

Our `view` returns a **`LayoutReport`** — measured rects (the pane rect above all), hit regions,
desired cursor position — which the loop applies *after* the frame. This is not ceremony; it is
also the correct ordering for the pane, because you cannot know the pane's size until the frame is
laid out, and you must not resize a PTY mid-draw. Nebula reaches the same place the hard way: it
calls `sync_pty_size(&mut app, &mut out)` immediately after `draw_frame`, reading a rect the draw
stashed on `App`.

```rust
fn view(f: &mut Frame, m: &Model, out: &mut LayoutReport);
fn update(m: &mut Model, msg: Msg, fx: &mut Vec<Effect>);
```

**Rule 2 — every overlay is a trait object in its own file.** Nebula has two parallel 17-arm
matches over `Overlay` (`ui::draw_overlay`, 1,870 lines; `overlay_close::overlay_area`), both of
which must be edited for every new modal. Instead:

```rust
trait Overlay {
    fn title(&self) -> &str;
    fn on_key(&mut self, k: KeyChord, cx: &mut Cx) -> OverlayOutcome; // Consumed | Close | Pass
    fn draw(&mut self, f: &mut Frame, area: Rect, th: &Theme);
    fn size_hint(&self, screen: Rect) -> Rect;
}
```
The stack is `Vec<Box<dyn Overlay>>`. Esc / click-outside / the hardwired close live once, in the
router. Adding a modal touches one new file plus one constructor call.

**Rule 3 — no `.rs` file over 500 non-test lines, enforced in CI.** A ten-line script. Mechanical,
unarguable, and the only thing that actually works. At 500 lines the right split is obvious; at
3,000 it never is.

**Rule 4 — tests live in `tests/`, not `#[cfg(test)]` beside the loop.** 34,600 inline test lines
is what turns an 806-line module into a 35,398-line file nobody will open again. Keep tiny unit
tests inline (a pure function, a rank table); anything that drives the app through a `TestBackend`
goes in `tests/`.

Module layout that falls out:

```
src/
  main.rs            entry, terminal setup/teardown, panic hook   [crossterm allowed]
  loop.rs            tokio::select!, Msg production, Effect drain          (~250)
  model/  mod.rs     the Model struct — data, almost no methods
          tree.rs    row flattening, selection, collapse, rollup           (~300)
          pane.rs    attached-pane state: scroll, lock, seq
  update/ mod.rs     Msg -> mutation + Effect  (dispatch only)
          tree.rs  pane.rs  overlay.rs
  input/  chord.rs   KeyEvent -> KeyChord normalisation            [crossterm allowed]
          keymap.rs  the action table
          route.rs   the routing chain
          paste.rs   the Windows paste coalescer (X4)
  view/   mod.rs     top-level layout ONLY                                 (~120)
          tree.rs  pane.rs  footer.rs  overlay/{help,jump,confirm}.rs
  term/   screen.rs  the Layer-1 ScreenView seam
          widget.rs  ScreenView -> ratatui cells                           (~180)
  theme/  mod.rs  palette.rs  caps.rs
```

**Redraw model: immediate-mode, dirty flag, token-bucket frame pacing.** ratatui is immediate-mode
by construction — do not fight it, do not build a retained tree or a diffing layer (ratatui already
diffs against the previous `Buffer`). Do steal nebula's `pacing.rs` idea (≈80 lines): a flat 60fps
cap makes a keypress feel ~20ms slower than it is, because the key's frame and the PTY's echo two
milliseconds later land in the same 16ms shadow. A token bucket — 3 frames may follow each other
2ms apart, one token back every 16ms — gives back-to-back frames on an idle app and exactly 60fps
under a streaming PTY. Genuinely good, and cheap.

**Cost of being wrong:** moderate. Rule 1 is the expensive retrofit — if we ship `draw(&mut Model)`
and later want it back, every view function must be untangled. Rules 2–4 can be adopted any time.
So: adopt Rule 1 at M3.1, before there is anything to untangle.

---

### D3 — The embedded agent pane: `tui-term` vs our own widget

**Verified state of `tui-term` — and two things I had wrong in my first pass, now corrected:**

0.3.4, released 2026-04-07; last commit 2026-09-01; 2 open issues; MSRV 1.88. It is **actively
maintained and does not lag ratatui** — it went 0.2.0 → 0.3.0 within ten days of ratatui 0.30.0,
and it depends on the *split* crates (`ratatui-core` 0.1.1, `ratatui-widgets` 0.3.1) so it composes
with ratatui 0.30.x without a facade clash. It is small: **1,574 lines across 5 files**.

More importantly: **it is not hard-wired to vt100.** `PseudoTerminal<'a, S>` is generic, and
`widget.rs` exposes a **public, unsealed, third-party-implementable trait**:

```rust
pub trait Screen {
    type C: Cell;
    fn cell(&self, row: u16, col: u16) -> Option<&Self::C>;  // VISIBLE coordinates
    fn hide_cursor(&self) -> bool;
    fn cursor_position(&self) -> (u16, u16);
    fn cursor_shape(&self) -> CursorShape { CursorShape::Default }
}
pub trait Cell {
    fn has_contents(&self) -> bool;
    fn apply(&self, cell: &mut ratatui_core::buffer::Cell);
}
```
`vt100_imp.rs` is a ~40-line adapter with no privileged access, gated behind a default-on feature;
`--no-default-features` gives the widget with zero vt100 in the graph. So "it would force vt100 on
Layer 1" — the argument I reached for first — is **false**, and I am striking it.

**RECOMMENDATION: still write our own (~180 lines), but now for different and narrower reasons.**

Three specific conflicts between tui-term's trait shape and decisions made elsewhere in this
document. Each is individually small; together they mean we would be writing an adapter to a
widget in order to avoid writing a widget:

1. **No width or continuation API — and that breaks D3's authoritative-width rule.** `Screen`/`Cell`
   have no width concept at all; a backend cannot say "this is a continuation cell". tui-term works
   by leaving the continuation cell blank and relying on **ratatui's `Buffer::diff` re-measuring the
   symbol string with `unicode-width`** to skip it. That is precisely the re-measurement we must not
   do (see X7: ratatui always uses `width()`, ambiguous = 1, and Windows Terminal 1.25 can now be
   configured to render ambiguous characters wide with no way for us to detect it). With our own
   widget we can set `CellDiffOption::ForcedWidth` from the emulator's own per-cell width. With
   tui-term we cannot.
2. **Visible coordinates only, with the scroll offset baked into the screen.** The trait's contract
   is "row 0 is the topmost *visible* row", and the vt100 adapter shifts `cursor_position()` down by
   `screen.scrollback()`. That is option (a) in D6 — the option I am recommending against, because
   it puts the view's scroll position inside the emulator and makes paged scrollback awkward. Our
   `ScreenView` addresses rows in absolute history coordinates.
3. **`cell()` returns `Option<&Self::C>` — a borrow.** Layer 1 must therefore materialise cells as a
   concrete stored type that outlives the call: no computed rows, no compressed storage, no lazy
   paging out of a ring. A rendering crate should not constrain the emulator's storage layout.
   Row-wise access returning a by-value `CellRef` leaves Layer 1 free.

Two lesser points: the cursor is **drawn into the buffer** rather than placed as the real terminal
cursor (nebula bypasses this too, computing `pty_cursor_cell` itself so the host cursor anchors IME
composition), and selection / link overlays still have to be painted into `buf` afterwards — nebula
does exactly that after `render_widget(PseudoTerminal)`, which is a reliable sign the widget
boundary is in the wrong place for our use.

**What to copy from tui-term rather than invent:** the `Cell::apply(&mut ratatui::buffer::Cell)`
shape (let the cell write itself, so the widget imposes no colour/attribute model), the
`CursorShape` enum mapping DECSCUSR, and the overlay-style trick for a cursor sitting on existing
text (restyle with `REVERSED`, preserve the character underneath).

**Do this:** define `ScreenView` in Layer 3 (see Seams), write `ScreenWidget<'a, S: ScreenView>`,
and **build it first against a local adapter** so M3.3 can land before Layer 1 exists — scaffolding
behind a trait we own, deleted when Layer 1 arrives. *(This said vt100. M3.3 used
`alacritty_terminal` instead, because Layer 1's D1 — written in parallel — found published vt100
cannot implement this seam at all; see the M3.3 entry.)*

**Also worth knowing about vt100 as scaffolding:** nebula had to **vendor a patched fork**
(`vendor/vt100`) because upstream discards rows scrolled out of a top-anchored DECSTBM region on
the primary screen — without the patch, Codex's ratatui inline viewport left the scrollback empty
and wheel-up over a Codex agent did nothing. If we lean on vt100 for M3.3 we may hit the same
thing; it is also a requirement to pass to the Layer 1 owner (see Seams).

**Cost of being wrong:** genuinely low, and lower than I first thought — `tui-term` is a real
fallback, not a dead end. If our widget disappoints, implementing its `Screen`/`Cell` for our
screen type is a day's work plus a coordinate-mapping wrapper, and we would accept ratatui's width
re-measurement as the price.

**Wide / CJK characters.** The hard rule: **the emulator's per-cell width is authoritative — not
`unicode-width`, and not ours.** The child sized its output to what *the emulator* told it the grid
was; if we re-measure and disagree, the pane shears. Concretely:

- `ScreenView` exposes `width: u8` per cell (1, 2, or 0 for a continuation cell).
- ratatui 0.30 gives us the hook for this: a `CellWidth` trait plus `CellDiffOption::ForcedWidth`,
  which overrides the computed width on a `Cell`. Use it — do not let ratatui re-measure pane
  content with `UnicodeWidthStr::width`.
- The glyph goes in the first cell, an **empty string** in the continuation cell (ratatui's
  convention — a space would paint a cell of background where the glyph should show through).
- A double-width glyph whose second half falls outside the rect becomes a space.

For our own chrome (tree rows, badges, footer) we measure with `unicode-width` like everyone else
and stay inside a small vetted glyph set — see X7.

**Resize propagation.** One direction, driven by measurement, every frame:

```
view()  →  LayoutReport.pane_rect  →  loop: if rect != pane.size {
             pane.resize(cols, rows)                                // local screen model, now
             effects.push(Effect::Resize { session, cols, rows });  // → Layer 2 → PTY, debounced
           }
```
Never compute the pane size ahead of the draw — layout constraints, a collapsed sidebar and a
border all move it. **Debounce the outbound `Resize` by ~100ms on Windows**: ConPTY resize reflows
the buffer, can drop content, and costs real work, and a window drag emits a resize per frame.
Nebula does not debounce because unix PTY resize is cheap; this is a Windows-specific addition.

**Cost of being wrong:** low, given the trait.

---

### D4 — Tree model: one indented tree, ids not indices, rollup by rank

**Options.** (a) One indented tree, one cursor. (b) Nebula's actual shape: **Miller columns** —
`Projects | Worktrees | Sessions` side by side, each with its own cursor and scroll, plus a
workspaces bar above. (c) Tree plus a detail pane.

Worth naming a discrepancy: the brief describes nebula as "a tree of PROJECT → WORKTREE → SESSION
rows on the left". Nebula's `ui::draw` actually lays out
`draw_projects | draw_worktrees | draw_sessions | draw_terminal` as four columns. These are
different UIs with different costs.

**RECOMMENDATION: (a), a single indented tree.** One cursor instead of three — nebula needs a
`Focus` enum, a `focus_walk` module, double-tap-to-cross-panels rules and a `settle_focus` pass
purely to manage three cursors. It reads better at narrow widths, which matters more on Windows
where the terminal is often a VS Code panel. And the rollup dot is legible precisely because the
parent sits directly above its children; in Miller columns the rollup is the only thing connecting
two columns, so it has to work harder.

**Model.**

```rust
struct Row { id: NodeId, depth: u8, kind: NodeKind, label: String, status: Option<StatusId>, … }

// on the Model:
collapsed: HashSet<NodeId>,
selected:  NodeId,   // an ID, never an index
scroll:    usize,    // first visible row
```
Rebuild `Vec<Row>` whenever the snapshot or `collapsed` changes — at hundreds of rows this is free
and it removes a whole class of stale-index bugs. **Store the selection as a `NodeId` and resolve to
an index at draw time**; a delta removing a row above the cursor must not silently move it. Nebula
arrives here too (`RowKey`), after starting with indices.

**Status rollup.** A parent shows `max_by_key(rank)` over its descendants. Nebula's rank order is
right and worth copying:

```
NeedsFeedback 4  >  Running 3  >  Finished 2  >  Terminated|Disconnected 1  >  Fresh 0
```
Because it answers "what most wants me?" rather than "what changed most recently?". One refinement
of nebula's worth keeping: *unread* Finished is a distinct colour from *read* Finished — the point
of a done dot is that it wants a human, and green is the colour a terminal teaches you to skip.
**The rank table is not ours to own** — it is Layer 4's status vocabulary (see Seams); Layer 3
holds `rank: u8` as data.

**Do NOT** roll up into an animated shimmer. Nebula runs a `SWEEP_FRAME` timer repainting running
rows continuously so their names can gradient-sweep. It costs a `tokio::select!` arm, a repaint on
an otherwise idle app, and a correctness edge case (the tick after the last sweep must still fire
or a row is stranded mid-gradient). Decoration.

**Cost of being wrong:** moderate. The tree widget is ~300 lines; switching to Miller columns later
means rewriting it and the focus model. **Settled (Q1): the single indented tree.** Built at M3.1;
`model/tree.rs` came out at 302 lines, and the tree turned out to be ragged as well as indented —
a project whose sessions run in its own working directory has no worktree level at all.

---

### D5 — Input: normalise at the boundary, route through one chain, one unbindable hatch

**RECOMMENDATION: a three-stage pipeline.**

**Stage 1 — normalise.** `KeyEvent -> KeyChord` in one function, before anything else looks at it.
Terminals disagree about how a key arrives, and this is where the disagreement dies: `Shift+j` may
be `Char('J')` with or without the SHIFT bit; `BackTab` is really `Shift+Tab`; `Ctrl+]` is spelled
`Ctrl+5` in legacy encoding; raw-mode Enter may be `\r`. Nebula's `keymap::KeyChord::from_event` is
exactly this and it is the best idea in its input layer.

**This is also where `KeyEventKind` is handled — see X1.** Filter to `Press` only, using
crossterm 0.29's `Event::is_key_press()` helper. On Windows, `KeyEventKind::Repeat` is never
emitted — auto-repeat arrives as repeated `Press` records — so `== Press` is both correct and
simpler than `!= Release`.

**Stage 2 — route.** One ordered chain, evaluated top-down. Nebula's order is right:

```
1. hardwired unlock        (Ctrl+Q — never rebindable; closes anything, from any depth)
2. overlay stack top       -> Consumed | Close | Pass
3. attached pane, if LOCKED -> encode to bytes, Effect::Input
4. keymap lookup (scope = Tree) -> Action
5. unhandled               (record for a "that key does nothing" hint; never beep)
```
The hardwired hatch matters more than it sounds. Without exactly one key that always returns you to
the tree, a locked pane or a half-typed field traps the user with no way back, and they will find
it on day one. `Ctrl+Q` is a plain control byte (0x11) that every emulator delivers — conhost
included — with no protocol extensions.

**Stage 3 — actions, not keycodes.** `update` sees `Msg::Action(Action::MoveDown)`, never
`KeyCode::Char('j')`. This is what makes the help screen generable and rebinding possible later
without touching `update`.

**Pane lock model.** The pane either has the keyboard or it does not, and it is visible which.
Enter / Tab-into-pane locks (footer shows `INPUT`); the hatch unlocks. *(As built at M3.4: Enter
on a session only — it still folds a folder — and Tab is not bound.)* The alternative — the pane
is always live when focused — leaves no bare keys for the UI at all. See Q5; this decision shapes
the entire keymap.

**Key → bytes.** Nebula's `keys.rs` (401 lines) encodes `KeyEvent` into xterm-legacy or kitty CSI-u
depending on what the *child* has negotiated. **Seam call: put this in Layer 1**, next to the
emulator, as `encode_key(chord, child_flags) -> Option<Vec<u8>>` — it is the inverse of parsing.
Layer 3 should not know what CSI-u is. Flag to the Layer-1 owner.

**Cost of being wrong:** low for stages 1 and 3. The routing chain is where subtle bugs live (a key
consumed twice). Write it as one function with early returns and a test per stage.

---

### D6 — Scrollback: the offset lives in Layer 3, the history lives in Layer 1

**Options.** (a) Push the offset into the emulator (`screen.set_scrollback(n)`, then read the
screen — nebula's choice via vt100). (b) Keep the offset in pane state and ask the screen for rows
in absolute history coordinates.

**RECOMMENDATION: (b).** It keeps the emulator stateless with respect to the view, which matters
once two things are true: a session may be rendered in more than one place, and scrollback may
later be *paged* from Layer 2 rather than held whole. Nebula hits exactly this — attaching to a
cached session may have dropped its history, so scrolling up fires a `rehydrate_history` round trip
to the daemon and then lands the scroll on a `pending_scroll` it stashed for the purpose. With (b),
"give me rows 4000..4030" is a question the pane asks and Layer 1 answers however it likes.

**Coordinates: absolute line numbers over the whole history, `u64`, monotonically increasing.**
Never row-indices-from-top-of-screen — those shift on every line of output, and any selection or
scroll anchored to them must be rebased (nebula does rebase, and the rebase arithmetic is a bug
farm).

**The wheel over the pane is three-way, and getting it wrong is very visible.** Nebula's logic here
is correct and hard-won:

| child state | wheel does |
|---|---|
| child requested mouse reporting (Claude's alt-screen UI, `vim mouse=a`, htop) | **forward a mouse report** to the child |
| alt-screen, no mouse reporting (plain vim, less) | **synthesise arrow keys**, one per line |
| primary screen, no mouse | **scroll our own scrollback**; the child sees nothing |

Case 1 is the one that bites: synthesised arrows land in Claude Code's input box and cycle its
prompt history. **Typing exits scroll mode** (tmux behaviour) — jump to the live tail on the first
keystroke.

**Cost of being wrong:** low-to-moderate. (b) vs (a) is a trait signature, so settle it up front;
the wheel policy can be fixed any time.

---

### D7 — Theme: semantic roles, indexed colours, explicit light/dark

**RECOMMENDATION: a `Theme` struct of semantic roles** (`accent`, `text`, `muted`, `dim`, `ok`,
`done`, `warn`, `err`, `sel_bg`, `edge`, …), never a colour at a call site. Nebula's `theme.rs` is
good and small (382 lines for ten presets) — copy the shape, not the ten presets.

Two commitments beyond nebula:

**Build the palette from 256-indexed colours; use truecolor only for optional tints.** Nebula does
this deliberately ("presets stick to ANSI-16 and 256-color indexed values so they render
everywhere") with exactly one truecolor exception, a ~10% accent tint the 256 palette cannot
express. That is the right ratio: a truecolor misdetection then costs one subtle background wash,
not a broken UI.

**Ship a light palette from day one.** Nebula has none — all ten presets assume a dark terminal, and
`dim: DarkGray` on a white background is unreadable. Config is `theme = "dark" | "light" | "auto"`.
Unlike my first draft, `auto` is *not* hopeless on Windows — see X10.

**Cost of being wrong:** very low. It is a struct of colours.

---

## Milestones

**M3.0 — Toolchain, and something on screen.** ✔ **DONE 2026-09-22** *(half a day; no dependencies)*
Toolchain: see Task 1 in the overview — rustup MSVC, cargo/rustc 1.98.1, VS Build Tools 17.14.41.
Built: a cargo workspace (`members = ["crates/*"]`, `exclude = ["reference"]` so nebula's own
workspace stays out) with `crates/wf-tui`, and a `ratatui::init()` / `restore()` app drawing a
bordered box with the terminal size and a running clock, quitting on `q`/`Esc`.
**Works:** confirmed on screen — it draws, resizes redraw correctly, `q` restores the terminal.

Four things landed here that later milestones depend on:

- **The panic hook is installed before `ratatui::init()`**, chained to the previous hook, so a
  panic restores the terminal instead of stranding the shell in raw mode.
- **`crossterm` is named in `main.rs` and nowhere else** — the D1 adapter rule, from commit one.
  M3.2 enforced it, as a test rather than the CI grep this said, and widened it to two files:
  `input/chord.rs` translates the key events.
- **`KeyEventKind::Press` filtering is already in**, because Windows emits `Release`
  unconditionally and every key would otherwise fire twice.
- **ratatui is pinned once** in `[workspace.dependencies]` as
  `{ version = "0.30", features = ["crossterm_0_29"] }`. Verified in `Cargo.lock`: exactly one
  `crossterm`, 0.29.0 — the two-versions-in-one-graph failure did not happen.

Not done: the VS Code terminal pass. The `windows-latest` + `ubuntu-latest` CI matrix landed with
M0 on 2026-09-23.

**M3.1 — The tree, static and navigable.** ✔ **DONE 2026-09-22** *(depends: M3.0)*
A hardcoded tree drawn as indented rows with status dots. Arrows move the selection, left/right
and `Enter` collapse and expand, the list scrolls when it outgrows the pane, parents show a
rolled-up dot by rank. Model/view split (Rule 1) from the first commit.
**Works:** the tree draws, the arrows move, left folds, and a folded project's dot stays red while
a session under it needs feedback — asserted headlessly in `tests/tree.rs` (17 tests).

What landed, and the four things later milestones lean on:

- **Rule 1 is real, not aspirational.** `view(frame, &Model, &mut LayoutReport)` — the view cannot
  mutate, so the scroll clamp it would have done mid-draw happens in `Model::apply_layout` after
  the frame, and the loop redraws when that moved anything. `LayoutReport` already carries
  `pane_viewport` for M3.3, which is the case that made the seam worth having: a PTY must be
  resized from a measured rect, after the frame.
- **The crate is a lib plus a thin bin**, so `tests/` can drive the whole app through `TestBackend`
  with no terminal (Rule 4). That is most of M3.2's harness, arriving early because it cost
  nothing once `crossterm` was already behind an adapter.
- **`Key` is our own enum**, translated from crossterm in `main.rs` alone. `update` only ever sees
  an `Action`, so Q6 (rebindable keys) stays open at no cost.
- **The status vocabulary is data** (`model/status.rs`, moved behind `Harness` at M3.7): `{ id, label, rank, role, glyph }`, the
  `StatusKind` half of the Layer 4 seam, seeded so the tree has something to roll up. Layer 3
  resolves the role to a colour and picks the glyph by capability; it knows nothing else.

Two decisions made while building, both cheap to revisit:

- **Rank is seven entries, not five.** Nebula's order with unread-finished slotted between running
  and read-finished, so a parent's dot distinguishes "done, nobody has looked" from "done, seen" —
  which is the whole point D4 makes about green.
- **The ragged tree is load-bearing**, per Josh's answer 4: `project → session` renders beside
  `project → worktree → session`, rollup crosses both, and `tests/tree.rs` pins it.

**The keymap is seven bindings, on Josh's call (2026-09-22): four arrows, `v`/`z`, `Enter`/`Space`,
`Esc`.** The first cut also had `j/k/h/l`, `g/G`, `Home`/`End`, `PageUp`/`PageDown` and `q`; all
were dropped to keep the starting map as small as it can be, then `v` (fold all) and `z` (unfold
all) were added back deliberately. The rule that fell out is worth keeping: **a bare letter has to
earn its place by doing something no arrow can.** Bare letters are the scarce resource the moment
Q5 is answered either way — an always-live pane needs them for the agent, a modal one wants them
for verbs — so `j/k/h/l` duplicating the arrows was not worth the spend, while fold-all has no
arrow to hang off and is. The map is still small enough that the footer *is* the help screen,
which is worth something until M3.7 builds a real one.

**`Esc` is the only way out, and `Ctrl+C` is not a way out at all.** `q` went the way of the other
letters: a fold-all key that quits on a mistype is worse than one more `Esc`. `Ctrl+C` went with
it, which is the part worth stating plainly — in raw mode it is an ordinary key event, not a
signal, so an unbound `Ctrl+C` does nothing rather than falling back to the OS. Two consequences.
The hardwired hatch M3.4 owes us (D5) is now load-bearing rather than belt-and-braces, because
there is no second way out if the pane lock ever traps the keyboard. And `translate` now drops
every `Ctrl`/`Alt` chord at the boundary, which it has to: without that, `Ctrl+V` would arrive as
a bare `v` and fold the tree.

`Model` keeps `tree_height` (the scroll clamp needs it) but `Tree` lost `select_first`,
`select_last` and `select_page` along with the keys that called them: about fifteen lines, and
they come back with M3.2's action table if they are wanted. The scrolling tests now walk to the
ends with repeated arrows, which exercises the clamp on every step rather than in one leap —
a better test than the one it replaced. One test pins the whole decision: the six bare letters
that used to be bound still do nothing.

`v` and `z` fold and unfold the whole tree. Folding everything is the gesture the rolled-up dot
was designed for — three project rows, each still saying what is underneath — so it is also the
cheapest demo of the signature idea. The cursor surfaces to the project it was under rather than
resetting, which `rebuild` already handled for a single fold and needed no new code.

Deferred by design: left on a folded node steps out to the parent rather than opening a jump list
(M3.7), and label truncation counts chars rather than display width — it becomes one call into the
width machinery the pane brings at M3.3.

**M3.2 — App skeleton: loop, actions, effects, tests.** ✔ **DONE 2026-09-22** *(depends: M3.1)*
M3.1 refactored into the real shape: a `tokio::select!` loop over a `Msg` channel,
`update -> Vec<Effect>`, `KeyChord` normalisation at the boundary, the action table as data, the
five-stage routing chain, and the token-bucket pacer. Headless harness in `tests/harness/`, and
both structural rules enforced.
**Works:** nothing new is visible, which was the point — same tree, same seven bindings, same
footer. `cargo test` drives the whole UI headlessly in 49 tests — five files in `tests/` plus the
pacer's own — including the real `run` loop through `TestBackend`; `cargo lint` and
`cargo fmt --check` green.

What landed, and what later milestones lean on:

- **The chain is D5's, in one function with early returns**: hatch, overlay, locked pane, keymap,
  unhandled. Two of the five stages are for things that do not exist yet — `Ctrl+Q` has nothing to
  unlock until M3.4, nothing can lock the pane until M3.3 — and both are wired anyway, because the
  order is the expensive part and a stage nobody asks is a stage nobody notices is missing.
- **`update` emits effects; `Model` lost `quit`.** There is exactly one real effect (`Quit`) and
  one waiting for a consumer (`PaneKey`, which M3.4 encodes). A flag would have left the drain
  declared but never used.
- **`run` is generic over the backend and takes the app by reference**, so `tests/app.rs` drives
  the same function `main` does rather than a copy of it. The three things worth knowing about a
  loop — it draws before anything happens, it stops when asked, it stops when its source dies —
  are asserted on the real one.
- **The keymap lives in `Model` as data**, and reads backwards (`chords_for`, `Action::label`). Q6
  (rebindable keys) is now a different value, not a different `update`.

Five decisions made while building:

- **The structural rules are tests, not CI scripts.** The plan called for two greps in CI; CI does
  not exist — it is the last unfinished piece of M0 — and a script would have had to be written
  twice, for bash and for PowerShell. `tests/structure.rs` runs on every `cargo test` on every
  machine today, and the matrix inherits it for free. M0 now has a milestone entry of its own in
  the overview saying so, because the rules had quietly acquired a second owner and nowhere to
  record it.
- **The `Overlay` trait is pulled forward from M3.7** — the trait and the stack, not any actual
  overlay. The routing chain needs the stage, and `tests/overlay.rs` implements a probe overlay so
  the slot is driven rather than declared. Its `draw` takes `&self`, not the `&mut self` D2
  sketched: an overlay clamping its own scroll mid-draw is exactly how `ui.rs` reached 8,000 lines,
  and Rule 1 has to hold there too or it holds nowhere.
- **Crossterm's async `EventStream` is not used.** A dedicated OS thread blocks on `read()` and
  hands finished `Msg`s to the runtime. It has the same shape from the loop's side, and it keeps a
  feature flag — and a second reader on the same handle — off a crate we deliberately reach only
  through ratatui. If `termina` is evaluated at M3.4, this is the file that changes.
- **Modifier chords now arrive rather than being dropped at the door.** M3.1's `translate`
  discarded every `Ctrl`/`Alt` chord so that `Ctrl+V` could not arrive as a bare `v`; `KeyChord`
  carries the modifiers instead, and an unbound chord simply matches nothing. Same behaviour on
  screen, and `Ctrl+Q` has somewhere to attach at M3.4 without reopening the boundary.
- **`loop.rs` is `app.rs`**, for the dull reason that `loop` is a keyword and `mod r#loop` is worse
  than a rename.

Deferred, with reasons: `input/paste.rs` (X4's coalescer) has nothing to coalesce until a pane
exists, so it goes with M3.4; `model/pane.rs` is one `bool` on `Model` until M3.3 gives it
something to hold; `update/` split into `mod.rs` + `tree.rs` only, because a `pane.rs` and an
`overlay.rs` with one line each would be filing, not structure. `Msg::Resize` carries no size —
the next frame measures it, which is the only measurement Rule 1 trusts.

The pacer is the one piece that is pure groundwork: nothing streams until M3.3, so it only ever
hands out a token immediately. It is here because *"wait for a message, or for the next frame to
be allowed"* is a different loop from *"wait for a message"*, and that is the shape being built.

**M3.3 — The embedded pane widget.** ✔ **DONE 2026-09-22** *(depends: M3.2)*
Define `ScreenView`. Write `ScreenWidget`. Prove it against a **local** PTY so you can watch a shell
run in the pane. Cursor placement, wide-character handling via `ForcedWidth`, resize from the
measured rect with the ConPTY debounce.
**Works:** a shell runs in the right-hand pane, the tree still navigates on the left, and resizing
the window resizes the shell. Confirmed by running the real binary under a PTY and reading its
screen back: Windows PowerShell's banner and prompt in the pane beside the sample tree, and the
layout re-flowed after a resize. `cargo test` is 75 tests, 26 of them new — including
`tests/pty.rs`, which spawns a real child under a timeout. Not yet eyeballed by Josh in Windows
Terminal, VS Code's terminal or conhost.

What landed, and what later milestones lean on:

- **`ScreenView` is the seam, owned here, in `term/screen.rs`**: grid size, lines held, cursor,
  rows by line number, and `resize` as the only mutation. `ScreenWidget` is generic over it and
  never learns which emulator is behind it.
- **Every glyph cell is written with `ForcedWidth`**, narrow ones included — not only wide ones —
  so ratatui never gets a vote on an ambiguous-width character (X7). The continuation cell is `""`
  and the diff skips it, which is why `tests/pane.rs` asserts wide-character layout on the rendered
  buffer and not on the backend: the backend never sees that cell at all, and that is the point.
- **The emulator's answers go back in the same turn.** `update` feeds the bytes, drains whatever the
  emulator wants written (cursor reports, device attributes), and emits `Effect::PaneWrite`. That
  is what un-freezes ConPTY at startup (L1 D0), and `tests/pty.rs` would time out without it.
- **Resize is two halves, and only one is debounced.** `apply_layout` resizes the screen from the
  measured rect at once; the child hears 100ms after the size stops changing on Windows, and at
  once on unix. Only a *change* restarts the wait — the first cut restarted it on every frame,
  which meant a shell streaming output could delay its own resize forever.
- **`PaneIo` is the loop's view of a PTY** (`write`, `resize`), so `tests/app.rs` drives the real
  loop against a recorder, including that the debounced resize fires with nobody at the keyboard.

Decisions made while building:

- **`alacritty_terminal`, not vt100, as the scaffold's emulator.** D3 said vt100. Layer 1's D1,
  written in parallel, found that published vt100 has no API to read a scrollback row, so it cannot
  implement `row(line)` without forking — and it recommends alacritty. Scaffolding with the
  emulator Layer 1 is going to use means what was learned here (the CPR handshake, the spacer
  flags, the colour mapping) carries over even though `term/local.rs` does not. `portable-pty`
  likewise, as Layer 1's D2 chose.
- **`CellRef` carries `ch: char` plus `combining: &[char]`, not `text: &str`.** No emulator we would
  consider stores a cell as a string; asking for `&str` would force it to build one per cell to
  lend us. The widget assembles a cluster only when there are combining marks, which is rare.
- **Rows are a GAT iterator, not a `RowRef` slice.** `type Row<'a>: Iterator<Item = CellRef<'a>>`
  allocates nothing and leaves Layer 1's storage free, which is the property D3 wanted from
  row-wise access in the first place.
- **The pane cursor is painted; the host cursor is placed only while the pane is locked.** A
  blinking caret in the pane while the arrows move the tree says the wrong thing about where
  typing lands. Nothing locks the pane until M3.4, so today the cursor is always the reversed cell.
- **An exited shell keeps its last screen**, says "exited with code N" on its bottom border, stops
  painting a cursor, and releases the lock.
- **The shell is chosen, not configured:** `WORKFLOW_SHELL`, else `pwsh.exe` if it is on `PATH`,
  else `powershell.exe`; `$SHELL` on unix. This machine has no PowerShell 7, so it runs Windows
  PowerShell.

Not done, with reasons:

- **Line numbers are not yet absolute.** The seam's coordinate is "lines currently held", with the
  live grid as the last `rows` of them. alacritty does not count lines evicted from the front of
  its history, so once scrollback is full the numbering shifts. Nothing reads history until M3.6;
  that milestone needs an eviction count from Layer 1, or a different anchor.
- **`alt_screen()` and `mouse_mode()` are not in the trait yet.** Both belong to M3.6's wheel
  policy and nothing asks today; `LocalScreen` has `alt_screen()` as an inherent method for when
  something does.
- **No `opt-level` override for dependencies in dev.** Nebula needed one because its client replays
  up to 1MB on every attach; the scaffold only ever parses live output. Revisit at M3.5.
- **Typing into the shell** is M3.4, as planned — the pane is watchable, not yet interactive.

M3.1's deferred label truncation landed alongside: tree labels are cut by display width with
`unicode-width`, so a CJK label keeps its ellipsis instead of losing it off the pane edge.

**M3.4 — Input routing, the pane lock, and the Windows paste problem.** ✔ **DONE 2026-09-22 —
decision gate closed: termina** *(depends: M3.3)*
The full routing chain, the lock/unlock model with its footer indicator, the hardwired hatch,
`is_key_press()` filtering with a regression test. Then the Windows paste work (X4): the coalescer,
and a timeboxed spike on `termina` to see whether it gives us real bracketed paste instead.
**Works:** Enter on a session locks the pane, the footer becomes an `INPUT` badge and
`ctrl+q back to tree`, you type into the shell, a multi-line paste arrives as one paste, and
Ctrl+Q always gets you back. Confirmed by running the real binary under a ConPTY and driving it:
Down, Down, Enter, then `echo typed-%OS%` typed a key at a time into `cmd.exe` in the pane, then
two lines pasted in one write, then Ctrl+Q and the tree moved again. A child that set mode 2004,
running *inside* the pane, received `ESC[200~line-one\rline-two ESC[201~` intact, so the whole
chain (outer ConPTY, crossterm, coalescer, encoder, inner ConPTY) carries a bracketed paste on
Windows. `cargo test` is 104 tests, 29 of them new. **Not yet tried by Josh in Windows Terminal,
VS Code's terminal or conhost** — the automated host is a ConPTY, which is what the first two are
but conhost is not.

What landed, and what later milestones lean on:

- **Enter is `Action::Open`**: into the pane on a session with a live child, a fold everywhere
  else. The plan had Enter lock outright; that would have left Space as the only fold on a folder
  row for no gain. Space is `Toggle` and only ever folds. `Model::can_lock_pane` is the single
  answer both `update` and the footer ask, so the `enter type` hint shows exactly where Enter
  does that. Tab-into-pane (D5) was not bound — Tab stays unspent until something needs it.
- **While locked, every key belongs to the child** — Esc, Ctrl+C and the arrows included — and
  the hatch is the only chord it never sees. The footer shows the badge and the way out and
  nothing else, because every other hint would be a lie while the pane has the keys.
- **Keys are encoded in `update`, not in the loop**, and leave as `Effect::PaneWrite`; `PaneKey`
  is gone. The encoder is `term/keys.rs`, scaffolding for Layer 1's `encode_key` (D5) with the
  same shape: legacy xterm only, reading the child's modes (`LocalScreen::input_modes` — DECCKM
  and mode 2004) on every key, because a child flips them at will.
- **A paste is `Msg::Paste(String)`, one message however many lines.** It first shipped with a
  timing coalescer on Windows (`input/paste.rs`: three text keys, each within 5ms of the last),
  because crossterm there cannot see paste markers. That coalescer is gone now — see the decision
  below. termina switches bracketed paste on everywhere, and its own paste event is the message.
- **The paste markers go on only when the child asked** (mode 2004), newlines become `\r`, and a
  pasted end marker is stripped. The plan wrapped every burst, which would have printed `[200~` in
  front of any plain shell.
- **A paste while the tree has the keyboard is dropped**, not replayed as keys: one Enter or Esc
  in the clipboard would open the pane or quit the app. M3.7's jump filter is the first overlay
  that will want text.

**The backend decision (D1): termina, on Josh's call.** `spikes/paste-probe` is two tiny binaries,
one per library, in a crate with its own workspace. Each reports whether a multi-line paste
arrived as one paste or as typing:

| | crossterm 0.29 | termina 0.4 |
|---|---|---|
| Windows Terminal / VS Code's terminal (driven under a ConPTY host that pastes the way they do) | 28 key events, 2 of them Enter — ConPTY strips the markers and feeds typing | **One paste event**, lines intact |
| conhost (Josh, by hand) | typing, and every pasted newline arrived as **Ctrl+Enter** — X4's #962, because the probe switches paste marking on | **One paste event**, lines intact |

Three terminals out of three for termina, none for crossterm. Josh chose the switch over keeping
the coalescer, because pasting a prompt into an agent is a core gesture and a guess from key
timing fails exactly where it hurts: a paste that arrives in chunks — Remote Desktop, ssh, a busy
machine — is split, and the agent submits half a prompt.

What the switch was:

- **Two files, as D1's adapter rule promised.** `main.rs` opens termina's `PlatformTerminal`,
  enters raw mode, switches on the alternate screen and bracketed paste, and hands termina a panic
  hook that switches them off before the console's modes are restored. The reader thread reads
  termina's cloneable `EventReader`. `input/chord.rs` translates termina's key events; the
  normalisations are unchanged. Nothing else in `src/` knew.
- **ratatui takes termina through its own `termina` feature**, default features off, so crossterm
  has left the dependency graph rather than sitting beside termina. D1 warned against two
  crossterm versions in one graph (raw mode toggled on one, events read from the other), and two
  different libraries on one console is the same bug.
- **termina 0.3.3, not 0.4**: `ratatui-termina` 0.1.0 pins 0.3. It has the same paste event, and
  the end-to-end run below used it. Moving to 0.4 waits for the backend to follow.
- **The coalescer is deleted**, and with it the Ctrl+Enter weakness Josh's conhost run exposed —
  a crossterm quirk with no termina equivalent. With the terminal marking pastes, a second opinion
  from key timing could only ever be wrong.
- **The kitty keyboard protocol is not requested.** termina can; nothing in the keymap needs it
  (X2), and Windows Terminal stable does not speak it. It is there when Shift+Enter wants a
  meaning of its own.
- **The structure test now holds `termina` to the two files**, as a whole word so every file that
  says `terminal` does not trip it.

Verified the same way as the first cut, under a ConPTY driving the real binary: lock, type into
`cmd.exe`, then a paste delivered in **two chunks 200ms apart** — which the coalescer would have
split — reached a mode-2004 child in the pane as one bracketed paste; Ctrl+Q unlocked, the tree
moved, Esc quit. `cargo test` is 104 tests.

Not done, with reasons:

- **Hand-testing the app itself in the three terminals.** The probe was run by hand in conhost;
  `cargo start` has not been. It needs a person with a clipboard.

**~~Testing this crate on its own could not work~~ — fixed 2026-09-25 (T23).** Recorded here
because it is this milestone's own test that did it. `tests/launch.rs` starts the daemon
**binary**, which `cargo test -p wf-tui` does not build — so after any edit to a wire type it
connected to whatever was last built, died on the fingerprint, never reached its shutdown, and left
a daemon running. On Windows a running executable cannot be relinked, so the *next* build then
blocked in the linker with no output at all. Twenty minutes and three processes killed by hand,
every time, which is the sort of thing that teaches people not to run the tests.

**The fix that mattered was not the cleanup.** The test keyed its instance to its own process id,
so its address could never collide — and that is precisely why the orphan was invisible: the check
that would have caught it could never fire. A fixed name, scoped to the checkout so two worktrees
do not share one pipe, turns the orphan into a refusal in hundredths of a second that names the
pipe, allows for both causes, and gives the pid read out of the daemon's own log rather than
telling somebody to end every daemon they have. The test also builds the binary it needs and takes
the path cargo reports, so a cross-built stale binary fails loudly instead of being used.

*Still true, and the doc comment says so:* the check is address-scoped while the hazard is
file-scoped. A daemon left by this checkout's own session holds the executable open, listens
somewhere else entirely, and would still block the build — inside the test now rather than outside
it.

**~~Starting the daemon stopped the app drawing~~ — fixed 2026-09-30 (T26).** Recorded here
because it is this milestone's launcher. When the app finds nothing answering it starts a
background process for itself, and finding the program on disk, rotating the log, opening it and
asking Windows for a process are all ordinary waiting-on-the-disk work — worse with a scanner
inspecting every one of those opens. All of it happened on the one thread that also draws, so the
app sat still for it: once at startup, and again every few seconds for as long as the daemon
refused to stay up. **Nothing was ever lost over it** — the terminal is read on a thread of its
own and the keys drain afterwards — which is why this was a hitch rather than a bug, and why it
waited.

`spawn_blocking` was the whole of the fix, as the ticket said, and the rest of the link task was
checked rather than assumed: the only other synchronous call on it is `transport::connect`, which
on Windows is a named-pipe open plus three token lookups — sub-millisecond — and on unix is
genuinely async. **That is written down here so the next person to read the link task does not
have to rediscover that it was considered.**

Two things came with it that the ticket did not name:

- **The runtime is built by hand now, not by `#[tokio::main]`.** Not for its own sake: the
  attribute cannot name the blocking pool, and a panic on a blocking thread prints the thread's
  name. Unnamed, a panic in the launcher would have read `tokio-runtime-worker` — the library
  instead of the job. It is named `starting the background process`, after the only thing this app
  ever puts on that pool, and there is a comment saying that the name wants reconsidering the day
  anything else goes there.
- **A doc comment became false and was corrected.** `fell_over` in `main.rs` explained that a
  panic in the link *or in the launcher* reads as `main`, because the runtime is current-thread
  and both are tasks. The launcher is no longer one.

The test rides on `tests/launch.rs`, the only place the cost is real because it starts an actual
daemon: a counter runs on the same current-thread runtime and has to move while the start is in
flight. **It was watched failing with the fix backed out**, so it is not vacuous. Writing it cost
ten minutes to T23's trap wearing a new coat — the assertion sat *before* the guard that holds the
daemon, so the failing run left one running. The guard is taken the instant there is a pid now.
What that orphan then did is **T29**, and it is the more interesting half of this ticket.

*Not done:* `cargo start` has not been run by a person since the startup path changed. The suite
is green and no test drives `wf-tui`'s `main`.

**~~A daemon we start inherits everything we are holding~~ — fixed 2026-09-30 (T29).** The row
T26 raised on its way out, and the only one on the list that had already cost real time. A daemon
the app starts now arrives holding **exactly two things**: a stdin that is the null device, and
the log file it writes into. Before, it arrived holding those *and* a copy of every other handle
the app happened to have open and marked inheritable — most importantly **the output pipe of
whatever started the app**. That is why T26's orphan was so expensive: the leaked daemon held
`cargo test`'s output pipe, nothing can report a pipe closed while it is still open somewhere, and
the command sat there for ten minutes with no daemon in sight to explain it. For the real app the
same shape is a daemon outliving the terminal that started it **while still holding that
terminal's pipe**, which is half of what "detached" was supposed to mean.

On Windows the spawn is ours now: a `STARTUPINFOEXW` carrying one `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
that names the two handles, and `CreateProcessW` called directly. **`bInheritHandles` stays
`TRUE`** — it has to, the list is only consulted when inheritance is on — and the list is what
narrows it. `DETACHED_PROCESS` and the no-console-window behaviour are untouched. Three guards
hold together and the code says so: the handles must be inheritable, inheritance must be on, and
the list must name them; drop the first two and the daemon has no log to complain into, drop the
third and you are back to the bug.

**The premise is a test now rather than a claim.** The standard library's source could not be read
on this machine (no `rust-src`), so it was checked the better way: a test makes a pipe with an
inheritable write end, spawns a child through plain `std::process::Command` with stdio explicitly
set so the pipe is nothing to do with it, closes our own write end, and reads. **The read does not
return** — only the child can be holding it. If the standard library ever changes that, this test
is what says so, and its failure message says the module can then go. *Not verified, and said
plainly rather than implied:* whether the three stdio handles `Command` sets are inheritable
**duplicates**. It is not load-bearing for the fix.

**The cheaper lever was considered and is not enough**, which is the argument worth keeping. The
suggestion was to stop the app holding inheritable handles in the first place. For handles the app
*creates*, that lever is already pulled by the standard library — Rust opens files, sockets and
pipes non-inheritable on Windows, so there is nothing of ours to clear. **The handle that caused
T26 is not one the app created**: it is the parent's output pipe, handed down already inheritable,
so the only move is to find it afterwards and clear the flag. That would have fixed the one
incident and is wrong as a fix: it is a **denylist**, covering what we thought of and nothing a
dependency opens; it **mutates handles the app does not own**, process-wide, changing what every
future spawn gets; and it is the same `unsafe` Win32 surface anyway, so "cheaper" means forty
fewer lines rather than no unsafe. A handle list is an allowlist and bounds the class.

**One deliberate narrowing:** the daemon is located by path only and is no longer searched for on
`PATH`. `Command`'s program search is the one part of `Command` worth having and a hand-rolled
approximation fails in the worst direction — "started the wrong binary", not "did not start".
Everything already names the daemon by path, so the narrower contract costs nothing today and
refuses a `wf-daemon.exe` sitting in whatever directory the app was launched from. The override's
contract narrowed with it, which is **T39**.

**Testing a hang without writing one.** The failure mode is a handle outliving the app, noticed
only by somebody else's `read` never returning — the last thing a test should do. So it is turned
round: a pipe reports its end when the *last* writer lets go, so after we close our own write end,
end-of-file means the child never had it and silence means it does. The read runs on a thread with
a deadline, so the answer is a verdict rather than a wedged suite. **Watched failing with
`EXTENDED_STARTUPINFO_PRESENT` removed** — "the daemon we started is holding a pipe that is none of
its business". Both tests end their child and ask whether it was still up *before* asserting
anything, because a child that had already exited would have let go for the wrong reason — and
because of T23, nothing may panic while a process it started is still running.

**The unix answer, which is that there is nothing to do.** Every descriptor Rust's standard library
opens is close-on-exec, and `Command::spawn` replaces 0/1/2 and execs, so the rest closes without
being asked. The same gap exists in principle — a descriptor a C dependency opened without
`CLOEXEC` would travel — and `wf-tui` has no such dependency. **Ours is right and untested**; the
unix half now carries a header saying exactly that, and the Linux build was cross-checked with
`cargo check` and `clippy` for `x86_64-unknown-linux-gnu`.

`launch.rs` reached 464 of its 500 lines doing this, so it was split in the same move, on the seam
`wf-daemon/src/contain/` already uses: `launch/windows.rs`, `launch/unix.rs`, and a `mod.rs` with
what both share. **T28's lesson applied before the file was at the limit rather than after.**

**Worth recording, and checked rather than assumed: the daemon side does not have this bug.**
`portable-pty` 0.9's ConPTY spawn calls `CreateProcessW` with `bInheritHandles = 0`, so agent
children inherit nothing from the daemon at all — not its log, not its listening pipe. That is the
one other place the same shape could have bitten.

*Not done:* neither test uses the real daemon — they use `cmd.exe` blocked on a pipe, because the
thing under test is the spawn; the real daemon still goes through this code in `tests/launch.rs`.
**`cargo start` has still not been run by a person**, owed since T26 and not paid here. The
marking window is not locked, which is **T37**. And nobody has run any of it on a Windows older
than 11.

**M3.5 — Wire to Layer 2.** ✔ **DONE 2026-09-22 — with a thin daemon pulled forward** *(depends:
M3.4; Layer 2's snapshot + subscribe + attach milestone; Layer 1's screen model)*
The tree comes from the protocol snapshot and updates on deltas. The pane renders a real daemon
session. Resize propagates all the way down. Connection-lost and reconnecting are visible states
rather than a frozen screen. **Works:** the actual product, thin.

**Works, as built:** `cargo daemon` in one terminal, `cargo start` in another. The tree is the
daemon's — one project, the directory the daemon was started in, with one shell in it — and the
pane shows that shell. Enter locks, typing reaches it, Ctrl+Q and Esc leave the app, and the shell
carries on: `cargo start` again finds it with its screen intact. Stop the daemon and the tree title
says `offline`, every session's dot turns disconnected, the pane keeps its last screen with `daemon
lost · reconnecting` on its border, and the keyboard comes back to the tree; start one and the app
finds it by itself. Confirmed by driving the real binaries under a ConPTY through exactly that
sequence: no daemon (the pane says `daemon: not running` and how to start one), daemon up, lock,
`echo drive-%OS%` into `cmd.exe`, quit, a second app on the same daemon showing `drive-Windows_NT`,
kill the daemon, start a new one, reconnected. `cargo test` is 135 tests across the workspace, 113
of them in `wf-tui`; `tests/link.rs` runs the same story against a real daemon in-process.

**The big divergence: none of what this milestone plugs into existed, so the thinnest real version
of it was built here, on Josh's call at Gate 1.** Layer 2 had no code at all, and Layer 1's screen
lived in the TUI as M3.3's scaffold. The alternative — stop and build Layer 2's milestones first —
was slower to anything usable. What was pulled forward, each cut to what this path needs:

| From | What landed | Left for that milestone |
|---|---|---|
| L2 M2.0 | Crates `wf-core` (wire, codec, transport) and `wf-daemon` | The CI matrix, which stayed M0's and landed 2026-09-23 |
| L2 M2.1 | Named pipe / unix socket, the listener as the single-instance lock (on unix, a `flock`'d file beside the socket since M0's first CI run), the handshake | Auto-spawn, stale-build restart, `Shutdown` |
| L2 M2.3 | `Subscribe` → one `Snapshot` → `Upserted` / `Removed`, under one lock so nothing is missed or doubled | — |
| L2 M2.5 | Sessions: spawn, `Attach` / `Detach` / `Input` / `Resize`, one screen task per attach | ~~Restart, spawn gate, reaping~~ done 2026-09-24; **rebinding was declined** — see M2.5 in 02-daemon.md |
| L2 M2.6 | **The pipe's access list: this user only** — the overview asked for it at M2.1, not M2.6 | ~~Squat protection (below)~~ — done 2026-09-24 |
| L1 M1.3 | Crate `wf-screen`: M3.3's `alacritty_terminal` screen, moved, producing a `Grid` | Scrollback travel, the dumper |

Decisions made while building:

- **The emulator is in the daemon and the wire carries screens, not bytes** — the overview had
  already settled this (L1 D3); this entry was written before it. The daemon feeds the screen as
  output arrives and writes its answers straight back into the PTY, so ConPTY's startup cursor query
  is answered with nobody attached. A client is sent a `Frame`: the rows that changed since the last
  frame *that client* was sent, plus cursor and modes. One task per attach, woken by a `watch` and
  spaced by an 8ms gap, so a burst of output is one frame. `Grid::diff` and `Grid::apply` sit side
  by side in `wf-core` and are tested against each other.
- **A cell travels as a six-element tuple, colours packed into a `u32`.** Named-field MessagePack
  (L2 D2) would put field names on the wire per character. Everything else is named.
- **The wire's version is a hash of the files that define it**, taken by `wf-core`'s build script.
  Both binaries link the crate, so they agree exactly when the wire does, with nothing to remember to
  bump (L2 D2's point). A mismatch is `Incompatible`, and the pane says "built from different code".
- **The pane follows the selection.** On a session, that session; on a project or worktree, the pane
  keeps what it shows if it lives underneath, else shows the first session there — so the app opens
  on a project already showing its shell. M3.4 recorded that every session opened the same pane; each
  now opens its own.
- **`RemoteScreen` reports the size the pane wants, not the size the daemon last sent.** They differ
  for a round trip after every resize; reporting the sent one would have the loop re-send the resize
  forever. Rows are cut or padded meanwhile.
- **The tree is derived from a flat `World` of entities and rebuilt on every change**, and
  `Tree::replace` carries the selection and folds across by entity id — nodes now have stable keys.
  A selection whose node vanished moves to its nearest surviving ancestor.
- **Offline, every session reads `disconnected`.** Last-known status from a daemon that has stopped
  answering is not worth showing, and the rollup then says so at the project too.
- **Keys are still spelled here, not in Layer 1** (D5 put `encode_key` next to the emulator). The
  modes travel in every frame that changes them, so encoding on this side costs nothing, and the
  wire carries bytes rather than our own key vocabulary.
- **Requests made while disconnected are dropped, not queued.** Keys typed at nothing go nowhere; the
  snapshot after reconnecting re-attaches the pane at its current size.

  > **Reversed by half at T7 (2026-09-24).** The rule was right about keys and wrong about
  > everything a person *chose*. Typing, resizing, attaching and scrollback are still dropped — the
  > snapshot asks for them again anyway. A confirmed "forget this project", a task started, a
  > checkout put away: those are held across the reconnect and sent when the link returns, because
  > nothing else told the person it happened. The decision now lives on the wire type rather than
  > in this paragraph, and the match is exhaustive, so a message added to the protocol does not
  > compile until it has chosen a side — which is the only reason the next one will not be silently
  > thrown away at the first blip, the way this one was.
- **No `opt-level` override for dependencies in dev** — M3.3 left this to revisit here. An attach is
  one screen now, not a 1MB replay, so the reason nebula needed it is gone.
- **`sample.rs` stays, for the tests.** A test about folding should not need a daemon.
- **`tests/structure.rs`'s line limit now covers every crate**, not just this one.

Not done, with reasons:

- ~~**Auto-start.** Two terminals until L2 M2.1; the pane tells you the command.~~ **Done at M2.1
  (2026-09-23)**: the app starts a daemon when nothing answers, and replaces one built from older
  code.
- ~~**Adding projects, worktrees, more than one session.**~~ **Projects and worktrees done at M2.2
  and M2.4 (2026-09-23)**: `a` adds a project and it is remembered, the jump list forgets one, and
  checkouts follow git within two seconds. A shell that exits still stays exited — nothing starts
  a plain shell but the daemon at startup.
- ~~**Squatting on Windows.**~~ **Done at M2.6 (2026-09-24)**: the client asks the pipe which
  process is serving it and refuses anything that is not this user's. It mattered more since M2.1,
  because the app starts a daemon by itself rather than a person starting one.
- **Scrollback over the wire.** Live grid only; M3.6 needs Layer 1's absolute line numbers first.
- ~~**Process-tree containment.**~~ **Done at M1.2 (2026-09-24)**: a session's processes are held in
  a job object on Windows and a process group on unix, and ending one ends the tree.
- ~~**A large paste holds up the daemon's connection loop**~~ — **fixed 2026-09-24 (T4), and it was
  worse than this said.** The blast radius is not the connection: the daemon's runtime is one
  thread, so a write that blocks stops *every* client, every screen on its way out, the accept
  loop, the reaper and the hook listener. It was also a seize-up rather than a delay — the writer
  was behind a lock the session's reader thread takes too, and that reader is the only thing that
  makes the child consume its input, so a child that stopped reading could wedge both threads
  against each other. Each session now has a thread that **owns** its writer, with a queue in
  front; nothing on the runtime thread touches a pseudoconsole. `Prompt` went the same way, because
  it was the other door into the identical bug and the one a person is most likely to send a
  megabyte through.
- **Hand-testing in Windows Terminal, VS Code and conhost** — still owed from M3.4.

**M3.6 — Scrollback, viewport, mouse.** ✔ **DONE 2026-09-22 — with the line count pulled forward
from Layer 1** *(depends: M3.5 + Layer 1's scrollback seam)*
Absolute-coordinate scrolling, the three-way wheel policy, PageUp/Down, a scroll indicator,
exit-scroll-on-type, wheel over the tree, click-to-select. **Works:** you can scroll back through an
agent's output with the wheel and it does the right thing under vim, under Claude Code and under a
plain shell.

**Works, as built:** the wheel over the pane scrolls a shell back through its history, and the
pane's top border says how far (`↑ 9 lines back`). Output arriving meanwhile does not move the view.
Page Up and Page Down page it while the tree has the keyboard. Esc, scrolled back, goes back to the
live screen instead of quitting, and the footer says `esc back to live` first. Typing into a locked
pane goes back to live before the key is sent. Under a program that asked for mouse reports the
wheel is reported to it; on the alternate screen without one it becomes arrow keys; a pane that
switches to the alternate screen leaves history. Over the tree the wheel scrolls the list and a
click selects the row. Confirmed by driving the real binaries under a ConPTY, on an instance of
their own: 60 rows printed into `cmd.exe`, SGR wheel reports sent at the pane, then Page Up, Esc
(the app kept running), lock + wheel + typing (back to live, `echo typed` answered), a click on
the project row, Esc to quit. The host terminal had mouse reporting on while the app ran and off
after it left. `cargo test` is 166 tests across the workspace, 31 of them new; `tests/scroll.rs`
runs the whole story against the daemon's own emulator.

**The divergence: the history lives in the daemon, so it is fetched.** The plan was written with
the emulator in the TUI; since M3.5 it is not. A frame carries where the numbering stands
(`History { oldest, top, epoch }`), never history itself. A pane that is scrolled back asks for the
lines in view that it does not have, plus 200 above them, with a new `Request::History`, and keeps
what comes back by line number. Following the live screen costs nothing extra on the wire. What was
pulled forward:

| From | What landed | Left for that milestone |
|---|---|---|
| L1 M1.3 | Absolute line numbers in `wf-screen`, counted across eviction and `ESC[3J`; `scrollback(from, count)` | The dumper. *(The DECSTBM gap was also left here; L1 M1.6 found there was none.)* |
| L2 (protocol) | `Request::History` / `Event::History`; mouse mode and numbering in every frame | — |

Decisions made while building:

- **How lines are counted.** alacritty numbers history upward from the live grid and does not say
  when it drops a line off the far end. So the screen is given 1,024 lines more room than the
  10,000 it keeps, input is fed 1,024 bytes at a time, and after each chunk history is trimmed
  back to 10,000; what the trim drops, and what a child's `ESC[3J` clears, is counted. The count
  is the number of the oldest line. It is exact unless one chunk scrolls more than 1,024 lines,
  which takes a flood of scroll-up sequences, not text.
- **A resize starts a new epoch.** Reflow rewraps the lines already numbered, so a client drops
  what it kept rather than showing a line under a number that now means something else.
- **The alternate screen has no history, and does not disturb the count.** Numbers stand still
  while it is up and pick up where they were when it comes down.
- **The scroll offset is a line number on `Pane`,** exactly D6's option (b). The widget takes a
  `top`; the screen never learns it is being scrolled. The cursor is drawn only when the live
  screen is what is showing.
- **The trait grew what D6 owed:** `oldest()`, `live_top()` (now required, not derived), and
  `alt_screen()` / `mouse_mode()`. `history_len()` is gone, because "lines held" was the thing
  that shifted.
- **Esc leaves history before it leaves the app.** The wheel puts people in history without their
  deciding to; an app that quits on the key they reach for to get out of it is a trap.
- **Page Up and Page Down are the tree's keys only.** Once the pane has the keyboard every key is
  the child's (M3.4), so there the wheel is the way back through history. A page is the pane's
  height less one line.
- **The wheel is three lines a notch**, three arrows or three reports. It follows the policy
  whether or not the pane has the keyboard, because scrolling is not typing. A child that has
  exited, or is behind a lost daemon, is sent nothing, but its last screen still scrolls.
- **The wheel over the tree moves the list, and carries the selection with it** when it would
  leave the view, rather than the next clamp dragging the list back to the selection.
- **Mouse on by default (Q3), `WORKFLOW_MOUSE=off` to switch it off.** There is no settings file
  yet; this is the same shape as `WORKFLOW_SHELL`. Modes 1000 and 1006 only: presses and the wheel,
  in SGR. No motion reports, since nothing follows the pointer. Leaving switches them off whether
  or not they were on, from the panic hook too.
- **Hit-testing uses the last frame's layout,** kept whole on `Model` by `apply_layout`, so a
  click means what was on screen when it was made (Rule 1 still holds).

Not done, with reasons:

- **Hand-testing in Windows Terminal, VS Code and conhost.** The run above sent SGR reports
  itself. Whether each terminal delivers the wheel as SGR under termina's VT input, and how
  conhost behaves, needs a person with a mouse. Still owed from M3.4 as well.
- ~~**Clicks inside the pane are not passed to the child.**~~ **Done 2026-09-25 (T2).** A click
  reaches the child, in the spelling the child asked for, only when it asked, at the pane's own
  coordinates. It turned out to be the small change this entry promised, and three things around it
  were not:
  - **A release is ours to invent.** The host is asked for mode 1000, which does report releases —
    but `input/chord.rs` drops them before `update` ever sees one, so there is no release to route.
    Press and release therefore go out **together, as one write**, which is better than routing a
    real one anyway: a release routed by position would be dropped whenever the button came up over
    the tree, and the child would believe it was still held for ever. They are one write rather
    than two because two can come apart — a link drop between them discards the second, and the
    daemon's text queue admits whole messages or none.
  - **A click in a scrolled-back pane comes to live instead of being reported**, the way typing
    does, and the *next* click lands where the pointer is. Review caught this applying to every
    pane rather than only a mouse-reporting one — so a stray click in a scrolled-back shell threw
    away where somebody was reading, for a child the feature is supposed to exclude. The mode is
    read first now.
  - **What it knowingly does not carry, all of it now written down at the code:** left button only,
    ~~no modifiers~~ (**carried since 2026-09-30, T25, below**), and a child that asked for 1002 or
    1003 is given exactly what a 1000 child is given.

  **A click does not give the pane the keyboard, and that is a decision still open.** The child's
  painted cursor moves, so the click visibly worked — then the next key goes to the tree, and if it
  is an arrow the tree scrolls and the pane goes off screen. The help panel carries the warning
  ("a click alone does not send typing") until Josh decides at the keyboard whether a pane click
  should take the lock. Making it take the lock is not free: a mis-aimed click would then steal
  every following keystroke.
- ~~**A modified click reaches the child as a plain one.**~~ **Done 2026-09-30 (T25).** Hold Ctrl
  and click inside a pane and the program in there was told about an ordinary click. It is the
  open-a-link gesture in every terminal, so it was hit by accident rather than on purpose, and the
  child did the ordinary thing instead of the thing that was asked for. Shift and Alt went the same
  way. All three reach the child as what they were now, and so does Shift+wheel.

  `input::Mouse` grew a `mods` field, `input/chord.rs` fills it from what the host reported, and
  `term/mouse.rs` adds xterm's bits into the button number. **Nothing of ours reads `mods`** — no
  gesture in the app means something different with Ctrl held — it is carried only so the report
  can be true.

  - **There is now a deliberate asymmetry between a key and a click**, written down at both ends.
    A Shift+`v` drops its shift bit at the boundary, because the character already carries the case
    and the bit would split one binding in two. A Shift+click keeps it, because a Shift+click
    genuinely is a different report and its only reader is a child that asked to hear what the
    mouse did. **And the two numberings are not the same** — a key uses xterm's
    `1 + shift + 2·alt + 4·ctrl` parameter, a mouse uses 4/8/16 in a different order. Conflating
    them is the obvious way to get this wrong and the code says so.
  - **The wheel carries them too, and it was the closest call in the batch.** Nothing asked for it,
    and Shift+wheel is the one combination a host terminal is likeliest to keep for its own
    scrollback and never pass on — so the feature may be invisible in practice. It went in because
    a spelling that tells the truth about the click and lies about the wheel is harder to explain
    than either rule on its own. The limit: only the *reported* wheel. The wheel we turn into arrow
    keys on the alternate screen, and the wheel that scrolls our own history, both ignore what was
    held, because neither is a mouse report and a modified arrow would be an invention. Both halves
    have a test.
  - **The legacy release carries them as well.** Its button number is 3, and 3 plus the bits with
    something held. A child matching a bare 3 would miss the release of a click it had just been
    told about and believe the button was still down — the exact failure T2's one-write press and
    release exists to prevent.
  - **Right and middle stay dropped**, and the line holds for a reason worth keeping: carrying
    modifiers *finishes a report the app already makes*, where right and middle are a report it
    does not make at all. Each needs a `MouseKind`, an arm in `chord.rs`, and — the part that is a
    question rather than a change — an answer to what a right-click over the *tree* should do. That
    is **T30**.

  *Not hand-tested, and this is the half that matters.* Whether we spell it right is asserted;
  whether each host terminal **delivers** a Ctrl+click or a Shift+wheel to us at all, rather than
  keeping it, is not. Shift+wheel is the one to expect swallowed, and Shift is also what Windows
  Terminal uses to give back its own selection (X6). Folds into the sitting this entry and M3.4
  already owe.
- ~~**Selecting text in the pane.**~~ **Done 2026-10-22, reversing "not planned".** With the
  mouse captured the terminal's own selection needed Shift in Windows Terminal (X6), and Josh could
  not highlight anything at all — the first complaint X6 predicted. Shift-drag could not have been
  the answer anyway: it runs across the tree beside the pane and cannot reach history. So the pane
  has a selection of its own (`model/select.rs`): drag with the left button to highlight, and
  letting go copies it and leaves it highlighted with " copied " on the border until the next
  click or key. Copy on release rather than on Ctrl+C, because Ctrl+C in a pane is the child's
  interrupt. Both ends are line numbers, so a highlight stays on its text as output arrives, and
  dragging past the pane's top or bottom edge scrolls a line per move into history.

  What it cost: the host is now asked for **1002** as well as 1000, and the drag and release are
  no longer dropped in `input/chord.rs`. They are ours, not the child's — a child that asked for
  the mouse still hears the press as one whole click at the press, as before, and never the drag.
  One timing moved: a click **while scrolled back** to such a child used to come back to live on
  the press; it now does so when the button comes up without having dragged, because the press is
  also how a drag through history starts. The clipboard is Windows' own on Windows (the app runs on
  the machine whose clipboard is wanted, and it works in every terminal), and OSC 52 elsewhere or
  when that fails (`clip.rs`).

  *Not hand-tested yet.* Asserted end to end through the harness; whether a real Claude Code pane
  in Windows Terminal and in VS Code delivers the drags, and whether Claude Code minds hearing a
  click at the start of every drag, is the first thing to try.
- ~~**The DECSTBM gap** (Seams, below).~~ **There is no gap — settled 2026-09-24 by L1 M1.6.**
  This said alacritty loses those lines the way `vt100` does. It does not: a region anchored at
  the top of the screen puts what scrolls out of it into history, in order, readable by number,
  and a region with a *top margin* correctly does not, because nothing has left the screen. Both
  halves are asserted in `wf-screen/tests/conform.rs`. The warning was inherited from `vt100`,
  where the bug is real, and was never checked against the emulator we actually use.

**M3.7 — Overlays, theme, the Layer 4 seam and hardening.** ✔ **DONE 2026-09-23 — M3.7
through M3.10, built as one** *(depends: M3.2, M3.5)*

The plan had four entries here. They were built together on Josh's call, because three of them
turn out to be the same change seen from different sides — **the app stopped hardcoding what it
knows and started reading it back.** Help reads the keymap, the legend reads the harness, the
palette reads the terminal. Splitting them would have meant editing `view/` three times and
writing the help screen against a status table that was about to move.

What each of the four was, and what it became:

| Plan | Built |
|---|---|
| M3.7 Overlays: frame, help, jump | As written, plus a front-cutting jump row and paste-into-filter |
| M3.8 Theme and terminal capability | As written, plus 16-colour and monochrome palettes, and `WORKFLOW_ASCII` made true |
| M3.9 The Layer 4 seam | As written, with no Layer 4 to implement it — proved by a harness in `tests/` instead |
| M3.10 Hardening | Made a fixed list, done once, rather than left ongoing |

**Works, as built:** `?` shows every key there is, grouped by what it does, with the mouse and a
legend of what the dots mean, and it scrolls on a terminal too short for it. `/` filters every
session — including ones folded out of sight — by typing part of a name, unfolds whatever was
hiding the one you pick, and scrolls the tree to it. Both close on Esc, on the hatch, and on a
click outside. `WORKFLOW_THEME=light` is readable on a white profile; unset, the terminal is asked
and answers for itself. `WORKFLOW_ASCII=1` now produces a frame that is actually ASCII, borders
included. `cargo test` is 253 tests across the workspace, 87 of them new, in five new files:
`tests/help.rs`, `tests/jump.rs`, `tests/seam.rs`, `tests/theme.rs` and `tests/stress.rs`.

Decisions made while building:

- **Everything on the footer is read out of the keymap now.** It was a hardcoded list that
  happened to match, and the help screen caught it: rebind fold-all and the footer went on saying
  `v/z`. The footer still *chooses* which hints are worth the columns — that is layout, and it is
  its business — but never which keys they are on.
- **`?` and `/` get past the bare-letter rule (Q5)** because neither is a letter. The rule exists
  so a mistyped session name cannot fold the tree or quit; punctuation cannot be mistyped into.
- **An overlay finishing can ask for an action.** `OverlayOutcome::Act(Action)` pops the overlay
  and runs the action through the same dispatch every key goes through, so jump needs no path of
  its own into the model. `Action::Select(key)` is the one action no chord produces, which is also
  why it never reaches the help screen.
- **Closing is decided in three places and implemented in none of them.** Esc is the overlay's own
  `Close`; the hatch clears the stack in `update`; a click outside is tested in `update/mouse.rs`
  against the rect the last frame reported. No overlay can forget to.
- **An overlay is told its rect after the frame, not during it.** `Overlay::measured` is Rule 1 for
  overlays: `draw` has `&self` and cannot record anything, so a list that needs to know how many
  rows it got learns it from the loop, the same way the pane learns its size.
- **The jump list is a snapshot, over every node rather than every row.** A daemon delta arriving
  mid-search must not reorder what is under the cursor; and a session folded three levels deep is
  exactly the one the arrows cannot reach, so it has to be in the list although it has no row.
- **Its own matcher, not a crate.** Tens of items, not thousands. Every position the query's first
  character occurs is tried and the best run wins — greedy-from-the-left alone spends the `t` of
  `the` on `lighT` and highlights the wrong thing.
- **Jump rows cut from the left.** A Windows worktree path spends a hundred characters getting to
  the part that tells one session from another. The footer's label learned the same thing, and
  learned to give a hint its room first.
- **Dark or light: the override always wins.** Detection is the part that can be wrong, and a
  terminal that does not answer, answers late, or answers a colour that is neither is the normal
  case. `COLORFGBG` is read for free; otherwise OSC 11 goes out once, in `enter`, with a 120ms
  deadline — before the reader thread starts, because its filter would throw the reply away.
- **Colour depth downgrades only on an explicit signal.** `NO_COLOR`, `TERM=dumb|linux`, or
  `WORKFLOW_COLOR`. Anything unrecognised keeps the 256 palette, because guessing low on a capable
  terminal is a visible regression and guessing high is what the override is for.
- **The monochrome palette is the proof the app never leans on colour alone.** Terminal foreground
  throughout, reverse video for the selection, every status still carrying its glyph. If it reads
  there, the colour is decoration everywhere else.
- **Borders got a role of their own.** They were borrowing `Dim`, which also means "finished
  session"; on a light palette the grey a rule wants and the grey a finished session wants are not
  the same grey.
- **The harness seam has one implementation and will have one**, since Josh answered Claude Code
  only. Built anyway, because Layer 4's status machine lands next and the cost of it reaching into
  `view/` once is permanent. `tests/seam.rs` is what makes it real: a harness defined outside the
  crate, sharing no status id with Claude Code, driving the dot, the rollup order, the footer's
  wording, the badges, the pane notice, the help legend and the jump list. Hardcode a status in
  `view/` and it goes red.
- **`Effect::Harness(id)` is the return path for a named action.** Nothing carries one out yet;
  the built-in harness offers none, so the only way to produce one is to supply a harness, and
  whoever does that supplies the other end.
- **Hardening is a list, not a posture.** A dozen awkward terminal sizes down to 0×0 with each
  overlay open, 200 rows walked end to end and folded and jumped into, a window dragged while a
  session prints, M3.10's full 10MB through the pane (~128k lines, 2.6s), an empty tree answering
  every key, and a click on every cell of the screen.
- **`badges`, `pane_notice` and `actions` are wired into the real view, and all three are inert.**
  Claude Code supplies no badges, no notice and no actions, so nothing from them appears in the
  shipped app today — only in `tests/seam.rs`. The wiring is the point: Layer 4 fills them in
  without `view/` changing.

  > **Since, at M4 (2026-09-23):** `actions` is no longer inert — the harness offers "put this
  > worktree away" and "pick this session up again", and the jump list runs them. The seam held:
  > `view/` was not edited for either. The status table grew a `failed` row and the ids moved to
  > `wf-core`, because three crates now have to agree on the spelling of "running"; the rank,
  > label, colour and glyph stayed here, where drawing is. `badges` and `pane_notice` are still
  > empty, and the plan entry for M4 says what would fill them.

**Found by review, after the first four commits.** Two agents went over this — one for correctness,
one for whether the entry above is true — and between them found five defects worth the name. They
are listed because the shape of them is the useful part:

- **The pane's harness notice described the row under the cursor, not the session the pane was
  showing.** They are the same until you move the cursor, which is why it passed its own test. It
  could also be handed a *project*, carrying a status rolled up from some other session. The pane
  now looks its own session up by key (`Model::pane_session`).
- **Going offline painted every session with the harness's idlest status.** `disconnected` was a
  literal id looked up through the unknown-id fallback, so a harness spelling it differently got
  its calmest state on every row when the daemon dropped — the exact opposite of what the code
  said it did. It is a hook on the trait now, `Harness::disconnected`.
- **An overlay's scroll could be clamped after the frame with nothing redrawing.** `measured` moved
  state and returned nothing, so a resize left the panel on screen with its old scroll until the
  next keypress — blank rows under the help legend, or under the jump list. `measured` returns
  whether it moved anything, and the loop counts that as a reason to draw again.
- **The jump cursor could be stranded below the panel.** The cursor was clamped against the number
  of matches and the scroll against the panel height, with nothing reconciling the two, so a
  smaller window left no caret on any visible row and Enter jumped somewhere you could not see.
  One function writes `scroll` now, and `height` starts at zero rather than optimistically at
  twelve — a Page Down arriving before the first frame used to outrun the panel.
- **A paste that asked for an action went nowhere.** The key path and the paste path each had their
  own copy of "what does an overlay's answer mean"; the paste one handled `Close` and dropped
  `Act`. One `settle` function now, used by both.

And two the review argued about rather than found: the seam test could not have caught a
*special case* on an id Layer 3 recognises, only a table of its own — so Fleet now reuses
`running` with its own label, glyph and rank, and an `if status == RUNNING` anywhere in `view/`
goes red. `model/tree.rs` was at 499 lines against a 500-line limit, so the arena and the builder
moved to `model/tree/arena.rs` before the next edit to that file failed the rule.

Not done, with reasons:

- **Nobody has looked at a light terminal or a conhost window yet.** The palettes and the ASCII
  frame are asserted against the buffer, which catches an indexed colour reaching a 16-colour
  terminal and a glyph with no fallback reaching an ASCII frame. It cannot catch "this grey is
  hard to read". Still owed, with the M3.4 and M3.6 mouse pass.
- **Automatic dark/light is untested against a real terminal.** The parsing and the luma threshold
  are unit-tested; the round trip is not, because it needs a terminal. If Windows Terminal turns
  out not to answer OSC 11 under termina's VT input, `WORKFLOW_THEME` is the answer and the code
  already falls back to it silently.
- ~~**Terminal-reset recovery**, from M3.10's list.~~ **The ticket was wrong and was not built**
  *(T12, 2026-09-25)*. A child cannot reset the host terminal out from under us: the app never
  sees a child's raw output — the emulator consumes it and the app draws its own frame. The entry
  predates that decision and was inherited from M3.10 without being re-read against it.

  **What was built instead is what the fear was actually reaching for: a way to put the host back
  the way the app wants it.** Ctrl+L redraws everything from scratch and re-asserts the modes the
  app depends on, and a resize re-asserts them too. That is the escape hatch for a host confused by
  something outside this app's control, which is the real version of the case the ticket imagined.
  Four decisions inside it:
  - **The two callers do not send the same bytes.** The alternate screen is re-asserted by the
    **key** and not by a **resize**. xterm's handler for it saves the cursor unguarded, so a second
    request while already on the alternate screen overwrites the slot it restores from on the way
    out — and the symptom is the shell's prompt landing somewhere odd *after the app has quit*,
    about as far from the cause as a symptom gets. Once per deliberate keypress is a fair trade for
    fixing a screen; once per event in a window drag is not.
  - **A routine repaint that changes nothing is dropped**, and the clear happens in the same turn
    as the draw rather than a pacer token earlier. Otherwise a drag on Windows is one blank-and-wait
    per event, which is visible.
  - **Ctrl+L is not eaten by an overlay.** Every overlay consumed modified chords, so the escape
    hatch did not work from the help screen — the screen somebody opens to find out what the escape
    hatch is. It goes past the stack now, except when the pane has the keyboard, where it belongs
    to the child: a child is something the key is genuinely useful *to*, an overlay is only in the
    way.
  - **The pen is reset before the clear**, because an erase uses the current background and blank
    cells are skipped by the diff — so a stale background would have survived the "full" repaint,
    in exactly the situation the key exists for.
- ~~**The panic path is covered by the hook from M3.0 and nothing more.**~~ **A panic mid-frame is
  driven now** *(T14, 2026-09-25)*, **and what it proves is narrow, which was the argument against
  building it.** Drawing is the safest place in this app to fall over — it cannot change any state
  — so the test shows the hook runs and little else. It was built because Josh asked for it, and
  the one thing that makes it worth its space is that it **fails against a broken hook**: emptying
  the restoring body, deleting the installation, or quietly dropping one mode from the leaving
  sequence each turn a named test red, because it asserts the literal bytes rather than comparing
  one call to another.

  The gap review found in it is instructive: the first version asserted only that *a* hook had been
  installed, so a hook that installed and then did nothing passed everything, clippy included. The
  hook is named as a plain function pointer now so its identity can be checked.

  **~~The worse sibling is not fixed~~ — fixed 2026-09-25 (T21).** The hook is process-wide, so a
  panic on a background thread put the host terminal back and then the render loop, still alive and
  still holding a frame, went on drawing into the shell the person was now looking at. The app
  looked like it was working while writing over something else.

  **It needed two notifications rather than one, and the reason is in somebody else's code.** The
  terminal library runs *our* hook first and the panic printer second — so the message reaches the
  screen *after* the terminal has been handed back, not before. One notification therefore has to
  lose one of two races: tell the loop early and the app can exit with the reason half printed;
  tell it late and one more frame still lands on the shell. So the app learns twice. The **instant
  before the first restoring byte**, from inside the hook, it stops drawing — one atomic write,
  which is all that is safe on a thread that is already falling over. Once the reason has printed,
  a hook chained behind the whole chain records which thread it was, wakes the loop, and the app
  leaves with a line saying it is gone rather than stuck, and that the background process and its
  sessions are untouched.

  **Three things review caught, and the first is the point of the whole ticket.** The fix wrote the
  leaving sequence into the shell a **second** time, after the hook had already handed it back —
  and on a terminal that had not already enabled escape processing, `cmd.exe` being the obvious
  one, those bytes print visibly into the prompt. That is the same bug wearing different clothes.
  It could not be closed by reading the state alone, because the hook's restoring body is skipped
  entirely when the library cannot open the console, and in that case the terminal genuinely does
  still need leaving; so whether the hook restored is now its own recorded fact. The second was a
  busy wait that burned a core for the length of a stderr write. The third was ours and the
  smallest and the most galling: naming the reader thread, which the ticket needed so the message
  could say *which* thread, turned an infallible spawn into one that could return an error — and
  that path walked out with the alternate screen and the mouse still on. A change made purely to
  improve a message reintroduced the failure the ticket exists to prevent.

  *Not pinned by a test, said rather than hidden:* the busy wait. The obvious test passed against
  the broken version, because the runtime's own budget makes a spinning loop yield anyway, so
  nothing is starved outright — what is real is the CPU, and asserting that needs a timing
  threshold, which is the flaky kind of test. The reason sits at the code instead.
- **No settings file.** `WORKFLOW_THEME`, `WORKFLOW_COLOR` and `WORKFLOW_ASCII` join
  `WORKFLOW_MOUSE` and `WORKFLOW_SHELL`. M3.8 said "a config override"; the overview cut a config
  file from v1, so an environment variable is the override there is.
- **Truecolor is detected and unused.** The palettes are indexed on purpose (D7). The detection
  earns its place as the answer to "is 256 safe", not as a third palette.

**M3.8–3.10 — folded into M3.7 above.**

**M3.11 — A project is its conversations.** ✔ **DONE 2026-10-05** *(not in the original plan; Josh
asked for it after using the app.)*

The tree was `project -> worktree -> session`. It is now `project -> conversation`, one level,
newest first, and a conversation is anything Claude Code has kept for the project's folder that has
not been archived — started here or in a terminal last week.

| Entry | What was built |
|---|---|
| The list | The daemon lists the CLI's own transcripts for each project every three seconds (`wf-agent::conversations`, `wf-daemon::conversations`). A transcript is a row; archiving one (moving it out of the CLI's folder) removes the row. Named by what the person called it, else the CLI's own title, else the first thing typed. Conversations with nothing typed are left out. |
| Saved and elsewhere | Two new statuses. `saved` has no process behind it: Enter picks it up through the existing start-again path, with the saved row's own conversation id, and the saved row is removed once a session owns the conversation. `elsewhere` is open in another window (the CLI's pid registry, checked against the OS): listed, never offered, because a second copy would write into the same transcript. |
| No checkout layer | The tree has no worktree rows; a session in a checkout is listed under its project. "Put this task's checkout away" now works from the session's row. |
| Checkouts are opt-in | `Project.isolated`, off for every project, turned on from the jump list. Off, the new-task form asks one question and the daemon refuses a branch over the wire. Persisted. |
| Order | `Session.updated` (transcript mtime; creation time for sessions this daemon launched). |

**Where it diverged from the plan, and why.** The plan lists only sessions this app started and
always cuts a worktree per task. Neither survived contact: the conversations that matter on day one
are the ones already running in terminals, and a checkout layer nobody picks between is a layer to
click through.

**Found by using it (2026-10-05): resuming forks.** In this CLI build a resume with an unfinished reply
parks the work in a background job with an id of its own (`jobId`, and `parkedJobId` on the process
that parked it), and the job is registered as a process of its own. Listed naively that is one
conversation twice. A job parked from a conversation that is listed, or that this daemon launched, is
now hidden; the parent shows `elsewhere` while the job is alive even if its own process has gone, so
it cannot be picked up into a second copy of live work.

**Known limits, none verified against a second CLI build.** The directory name, the `ai-title` /
`custom-title` lines and the pid registry are read off the CLI without a documented contract and
fail towards fewer or plainer rows, never a wrong one (the module says so). A *renamed* conversation
showing under its new name is the `custom-title` guess and is unconfirmed. The list was only the
account the daemon runs under until M3.12, which lists each project under its own.
The pane for a conversation picked up is a fresh `claude --resume` with the same freedoms as any
launch.

**M3.12 — An account per project.** ✔ **DONE 2026-10-05** *(not in the original plan; the follow-on
to M3.11, which showed that a project's conversations only exist under one account.)*

The plan assumed one account for the whole app. A project is now run as one Claude account, so Titan
Time and merger-app sit side by side in one window, each listing its own conversations and starting
new ones signed in as the right account.

| Entry | What was built |
|---|---|
| Where it comes from | `~/.claude-accounts/accounts.json`, read and never written (`wf-agent::accounts`). The same resolution the shell wrapper uses: the longest bound folder that contains the project, else the file's default, else `personal`. A byte-order mark (PowerShell writes one) is forgiven; a file that is missing or will not parse means no accounts, and everything behaves as before. |
| Following the file | Re-read every scan, so editing the file moves a project's list within seconds and not at the next restart. `Project.account` is the id, shown beside the project's name. |
| Choosing | `Project.pinned` says somebody chose it, and a choice outlasts the file. The jump list's "choose this project's account" takes an id; blank gives the decision back to the file; an id the file lacks is refused by name, listing the ones it has. Persisted. |
| What it changes | The conversations listed (that account's directory), every session launched or picked up for the project (`CLAUDE_CONFIG_DIR`), and the checkout trust written for an isolated project (that account's global config, not the daemon's). |
| The one trap | The account whose directory is the CLI's own default (`~/.claude`, Titan here) is launched with the variable **removed**, never set to that path: set, the CLI looks for its global config inside the directory, finds none and starts an empty one. `Spawn` gained `env_remove` for it. Pinned by a test. |

**Where it diverged from the plan, and why.** The plan has one account per app, from the
environment. That cannot show two work accounts in one window, which is what was asked for. It also
reads the accounts file rather than keeping a list of its own, so there is nothing to keep in step.

**Not done.** A *running* session never changes account — it is a process with its environment fixed
at launch; the choice applies to the next launch. A binding that names an account the file does not
define lists the daemon's own account (the environment), not nothing.

**M3.13 — A second way back to the tree.** ✔ **DONE 2026-10-05** *(not in the original plan.)*

`Ctrl+Space` now does exactly what `Ctrl+Q` does: close everything and hand the keyboard back to
the tree. Both are hardwired and neither is rebindable; the footer and the help screen name both.

**Update, an hour later: Ctrl+Space does not work on Windows, and Ctrl+Q is the hatch again.** The
input layer on Windows (termina, in its VT mode) reads the console's key records and skips any whose
byte is zero — and Ctrl+Space is the NUL byte, so it never reaches the app at all. Found by Josh
trying it, after Ctrl+Q had been removed on the strength of its working; that left a build with no
way out of a locked pane, so the removal was reverted at once. The Ctrl+Space handling stays (it is
harmless, and would work where NUL is delivered) but it is **not** a way out on this machine. A
replacement for Ctrl+Q has to be a key that arrives as a real sequence: an F-key is the candidate.

**Why not what was asked for.** The first ask was Shift+Enter, then Esc. Shift+Enter arrives as plain
Enter in most terminals (the app does not ask for the richer keyboard reporting) and is Claude's own
"new line" in the pane; Esc is how Claude is interrupted. Ctrl+Space is the NUL byte, which every
emulator sends and nothing in the pane uses. **A latent bug went with it:** a bare NUL reaching the
key normaliser would have been read as the letter before `a` (an underflow); it is now Ctrl+Space.

**M3.14 — Right goes in, Alt+Left comes out, Enter does nothing.** ✔ **DONE 2026-10-05** *(not in the
original plan.)*

`Right` on a conversation takes the keyboard (a saved one is picked up; one open elsewhere is
explained), and on a project unfolds it, then steps into it once open. `Enter` is bound to nothing —
Josh asked for it removed, not kept beside Right (the one place this skips what Gate 1 recommended).
`Alt+Left` joins `Ctrl+Q` as a way back to the tree; the footer and help name both, and every sentence
that names the key into a conversation reads it out of the keymap (`Model::open_key`).

**Update, minutes later: `Ctrl+Q` is gone too, and `Alt+Left` is the only way out.** Recommended
against and done anyway, at Josh's word ("remove it anyway"), *before* Alt+Left had been tried — the
running app predated it, so it could not have been. Two ways it could fail in his terminal, neither
testable from here: the terminal may bind Alt+Left itself (Windows Terminal moves pane focus on it), and
Claude may use it to move a word in its input (here it is the app's first, so that only costs that
shortcut). **If it does not arrive, nothing leaves a locked pane but closing the window**, which ends
the sessions the app holds; Ctrl+Q goes to the child like any other key. The old Ctrl+Space handling is
gone as a hatch (it never arrives on Windows); a bare NUL is still read as Ctrl+Space, not as a letter.

**M3.13 — No startup shell.** ✔ **DONE 2026-10-05** *(a one-line consequence of M3.11.)*

The daemon opened a plain shell in the folder it was started from on every start, as something for
the first screen to show before agents existed. Under a list of conversations it was a row that was
none of them, and it belonged to no account. It is now opened only when `WORKFLOW_SHELL` is set,
which is how the one daemon test that needs a session to type into still gets one. A project with
nothing running shows an empty pane until a conversation is picked up or a task is started.

**M3.15 — Every session in auto mode, and an archived conversation takes its row with it.** ✔ **DONE
2026-10-05** *(not in the original plan.)*

| Entry | What was built |
|---|---|
| Auto mode | `LAUNCH_MODE` is `auto` (was `acceptEdits` since 2026-09-24). Start and resume share one `Plan` default, so a conversation picked up from the list gets it too. A row's tag reads `auto`; any other mode is the one worth noticing. The test that pins the value pins this one, and the T3 finding says what changed. |
| Archived rows | A session this daemon started is a row with a process and a last screen, and nothing ever told it that the conversation behind it had been archived — so it sat as "stopped" for good. The scan now drops a **finished** session whose transcript **was on disk and is no longer**. A task that died before saving anything keeps its row (its screen is the only record of why), and a live one is never dropped. |

**The rule that is not ours.** The archive tool will not move a live conversation; it queues it for when it
exits. So archiving from inside a conversation takes effect after leaving it, and the row goes a few seconds
after that. Saved rows already went within a scan of the file moving.

**Not verified.** Auto mode was seen running in a session this app launched (this one), with no dialog. The
CLI could still ask something once per account that nothing in the app can answer — the T3 shape — and if a
launch ever stops dead on a modal, that is the first place to look.

**M3.16 — Put the projects in the order you want them.** ✔ **DONE 2026-10-05** *(not in the original
plan; Josh asked for it.)*

| Entry | What was built |
|---|---|
| `m` | Picks the project under the cursor up (a conversation under it counts: the cursor jumps to its project). While it is held the arrows move the **project** one place — its conversations go with it — Enter or `m` puts it down, Esc puts the list back as it was. Every other key does nothing until one of those, bar the redraw key; a click does nothing either. The footer reads `MOVING` and the list's title says so. |
| Where the order lives | In the daemon, and in the saved file: the projects were already written in list order and are read back in it, so nothing new is stored. The client used to show projects in id order; it now shows the daemon's. A project added later starts at the bottom. |
| On the wire | `OrderProjects` (the whole order, one request, sent on Enter and only if it changed) and `Ordered` (sent to everyone). The move itself is previewed locally, so a held key repeats without waiting on the daemon. A snapshot ends the mode: it is the daemon's whole word on the order. |

**Diverged from the ask.** "A button" became a letter: the list is text and has no buttons, and a bare letter
is how every other verb here is reached. `m` is not in the footer's short list — `?` has it.

**Not built.** Dragging with the mouse, and moving a conversation between projects. Two windows both holding a
project at once is last-Enter-wins; neither is told.

**M3.17 — Bring a put-away conversation back.** ✔ **DONE 2026-10-05** *(not in the original plan; Josh asked
for it.)*

| Entry | What was built |
|---|---|
| `u` | On a project (or anything under it), asks the daemon what that project has had put away and opens a short list: title, and how long ago it was last written. Up/Down/PageUp/PageDown move, Enter brings the one under the cursor back, Esc closes. No question first — nothing is lost either way, the same reasoning as Backspace. A project with nothing put away gets a one-line panel saying so rather than an empty list. |
| The list | Read off the archive folder each time it is asked (`wf-agent::conversations::archived_in`), the same place `archive_in` and the `archive-session` skill write, so what either put away is listed together. The 20 most recently written, titled the way live rows are; a transcript with no title is left out. |
| Coming back | `unarchive_in` moves the transcript and its tool-output folder back where `--resume` looks, and the daemon scans that project at once, so the row is there on the next frame rather than within three seconds. Refused, with nothing moved, if the list already has a conversation by that id. The id is checked to be a plain conversation id before it becomes part of a path. A conversation this daemon had hidden because a process still held it open is no longer hidden once asked for by name. |
| On the wire | `ListArchived` (answered to the asker alone with `Archived`) and `Unarchive`. The first is dropped if the link is down; the second is held until it is back, like Archive. |

**Diverged from the ask.** "Recently archived" is ordered by when the transcript was **last written**, not when
it was put away: moving a file keeps its write time and nothing else records the moment, so the two agree
except for a conversation written to again after being put away. The list says "ago" for that time.

**Not built.** Choosing several at once, searching the list, and putting the cursor on the restored row when it
returns (it appears in its project's list, but the cursor stays where it was).

**M3.18 — Esc asks before it quits.** ✔ **DONE 2026-10-05** *(not in the original plan; Josh asked for it.)*

| Entry | What was built |
|---|---|
| Esc on the tree | Opens a small "quit" question instead of leaving. `y` quits; Esc, Enter and `n` close it and leave the app running. Enter is not yes, for the same reason as the put-away question: it is the key people press to get through a dialog. |
| Unchanged | Esc on a scrolled-back pane still goes to the live screen, and in an overlay or while carrying a project it still does that thing's own job; only the Esc that would have quit asks. `stop everything and quit` is a separate path and still asks its own question. |

**Diverged from the ask.** None; the question reuses the existing confirmation panel rather than a new overlay. Tests that fed Esc and waited for the loop to end now send `y` as well.

**M3.19 — Mark a session as waiting.** ✔ **DONE 2026-10-08** *(not in the original plan; Josh asked for it.)*

| Entry | What was built |
|---|---|
| `w` on a session | Marks it as waiting on something outside the app; `w` again clears it. Only a live conversation can be marked: a saved one has nothing running to wait on, and a project is not a conversation. |
| The circle | Purple, its own colour, ranked just under "done". It is drawn over the quiet states (fresh, done, done-seen, gone quiet) and, since 2026-12-18, broken and needs you. Running and stopped keep their own circle, so a mark set earlier cannot hide bad news. |
| Auto-clear | The daemon drops the mark when the session starts working again, and (since 2026-12-18) when it starts asking something new. |
| Where it lives | A flag on the session's row, held by the daemon, so it outlasts closing the app and reaches a reconnecting client with the snapshot. |
| Across a restart | *(added 2026-10-09)* The mark is also written to the state file against the conversation's own id, so a daemon restart keeps it: the conversation comes back from disk as a saved row and is marked again. It comes off when the conversation starts working, when `w` clears it, or when the conversation is archived. |

**Diverged from the ask.** None at first. The mark is a flag drawn by the client rather than a new status the daemon sends, so the status machine is untouched and the rule for what it covers lives in one place.

**Revised 2026-10-09.** The first version was not written to disk ("a restart ends the sessions anyway"), and Josh found it forgot every mark on restart. Keeping it meant reversing the rule that only live conversations can be marked: after a restart a marked conversation is a saved one, so `w` now works on saved rows too and the purple circle covers them. A conversation open in another window still cannot be marked.

**Revised 2026-12-18.** Josh hit his weekly usage limit and wanted to park the broken session as waiting; `w` set the mark but the red circle stayed. The purple circle now covers broken too. The rule it bent — a mark set earlier must not hide bad news — still holds: the daemon clears the mark when a session starts working, and a turn must start working before it can fail, so a marked broken session was marked after it broke. Running, needs you and stopped keep their own circle.

**Revised again 2026-12-18.** That was the wrong state: a weekly limit leaves Claude asking what to do (wait, or switch to extra usage), so the row says *needs you*, not broken — the mark was set and still did not show. The purple circle now covers needs you as well, and to keep the rule the daemon now also clears the mark when a session starts asking something new, as it already did when it starts working. A mark found on an asking row was therefore set after the question came. Only running and stopped keep their own circle. A box's daemon applies the new clearing rule once it is next restarted; until then the client already draws the mark.

**M3.20 — Split the sessions panel at a line.** ✔ **DONE 2026-10-08** *(not in the original plan; Josh asked for it.)*

| Entry | What was built |
|---|---|
| The line | Projects with at least one session that is not waiting (as the tree draws it) sit above a horizontal rule; projects with no sessions, or only waiting ones, sit below. A project crosses by itself when its sessions change. With nothing on one side there is no rule. |
| Order | Each side keeps the order set with `m`. `m` and the arrows move a project among the projects on its own side (the next one in the same group), since the sessions decide which side it is on. |
| The cursor | Up/Down step over the rule and a click on it does nothing. It is a row in the tree so scrolling and clicking stay in rows, but never a place the cursor can be. |

**Diverged from the ask.** "Half" is not a 50/50 split: the rule sits where the two groups meet and each side takes the room it needs, so neither half is padded or forced to scroll while the other is empty. The offline view counts every session as disconnected, so everything sits above the line until the link is back.

**M3.21 — Projects on another machine.** ✔ **BUILT 2026-10-11, not yet run against the box** *(not in
the original plan, and it reverses the overview's "no remote/ssh sessions in v1"; the brief is
`merger-app/tasks/11-dev-server/workflow-handoff.md`, 2026-10-07. Built on branch `remote-projects`
in the worktree `Workflow-remote` by an agent while Josh was away, on his word that the brief was
approved to build. Not merged.)*

**Gate 1 — what will be different for the person using it.** The app opens as it does today and the
list shows the projects on this laptop. If a second machine is named in a small settings file, the
projects that live on that machine appear in the same list, with the machine's name beside them, and
everything about them works as it does for a local one: opening a conversation, typing and pasting,
starting a task, the coloured marks, waiting, archiving and bringing back. If that machine cannot be
reached, its projects say so and keep their last known rows, and the reason (the machine refused the
key, timed out, is running different code) is shown where the screen would be; the local projects do
not notice. When it comes back, so do they. With no settings file the app is exactly what it was.
Opening the app is also what opens the browser ports the settings file lists for that machine.

Where this differs from the brief, one sentence each:

- **A project cannot be moved in between projects of another machine** with `m`: each machine
  keeps its own order and the list shows this laptop's first, then each machine's, because the order
  is saved by the machine that owns the project and neither machine knows about the other's.
- **A machine that has never answered since the app opened shows one placeholder row** with its name
  and its state, because there is no saved copy of its projects on the laptop to show instead.
- **Adding a folder on the other machine is typed as `merger-box:/home/josh/thing`** in the existing
  form, rather than a second question asking which machine, because it keeps the form one field and
  the prefix is how ssh already names a path on another machine.
- **Federating in the daemon was not chosen**: the app already sends every request through one
  replaceable outbox and receives everything on one channel, so many connections in the app is a
  router plus an id prefix, where a proxying daemon would be a second hop on every screen and an id
  remapping inside the process that holds the sessions.

**Plan (technical)** — written before the build; what changed on the way is under *As built*.

| Piece | Where | What |
|---|---|---|
| Hosts file | `wf-tui::hosts` | `hosts.json` in `WORKFLOW_DATA_DIR` (`%LOCALAPPDATA%\workflow\hosts.json` by default). A list of `{ name, ssh, forward, relay }`; a `forward` entry is a port (the same at both ends) or `"local:remote"` (added 2026-10-12, so this machine's 8080 could stay free while the box's 8080 is reached on 8008). Missing file: no hosts, and `main` wires the single link exactly as before (the router is not even built). Unreadable file: no hosts, and a panel says why. |
| Ids | `wf-tui::hosts::ids` | A remote daemon's ids get the host's number (1–200) in the top byte; local ids are untouched (top byte 0, which the daemon's counter never leaves). Every `Event` is tagged on the way in and every `Request` untagged on the way out, by exhaustive matches, so a new wire message does not compile until it has been mapped. |
| Router | `wf-tui::hosts::route` | An `Outbox` that sends each request to the link that owns its ids. `OrderProjects` is split per host; `AddProject` goes to the host its `name:` prefix names; an `Attach` on another host first detaches the pane's old session on its own host (the daemon detaches only within a connection). |
| Remote link | `wf-tui::hosts::remote`, `wf-tui::link` | The link's handshake/relay/hold code made generic over the stream and told which host it serves. A remote link dials `ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 -L p:127.0.0.1:p … <alias> <relay>` with stdin/stdout as the stream; subscribes for itself after the handshake; never launches or replaces a daemon; a lost or failed connection is reported with ssh's last stderr line; a different wire is "built from different code; rebuild on <host>". Retries every 3 s rather than 750 ms. |
| Relay | `wf-daemon relay` | A subcommand: connect to this user's daemon socket and pump stdin/stdout both ways until either closes. Nothing else: no bind, no store. Says on stderr, and exits 1, when no daemon answers. |
| Model | `model::world`, `update::daemon` | `Msg::HostLink(host, LinkEvent)` and `Msg::HostDaemon(host, Event)`. A host's snapshot replaces only that host's entities; the world keeps each host's link state, draws that host's sessions as disconnected while it is down, marks its projects `@name` and `(unreachable)`, and keeps projects grouped by host. Every place that asked "is the link down" about the pane now asks about the pane's own host. |
| Add form | `update::projects` | With hosts configured, the field says `or host:/path`, and a `host:` path is not resolved against this machine's working directory. |

Tests: the id mapping and router as unit tests; the world's per-host replace, grouping and
unreachable marks; the relay binary end to end against a daemon (`wf-daemon` tests); and the app
driving a local daemon and a second "remote" daemon at once, the second reached through a real child
process running `wf-daemon relay`, with the remote one stopped and restarted while the local one is
untouched.

**As built.** The plan above held; these are the differences and the things it did not say.

| Entry | What was built |
|---|---|
| Setting it up | Write `%LOCALAPPDATA%\workflow\hosts.json` (or `hosts.json` in `WORKFLOW_DATA_DIR`): `[{ "name": "merger-box", "ssh": "merger-box", "forward": [3000, 8080, 54321, 54323, 8800] }]`. `relay` may be added to override the command run on the host; it defaults to `~/.local/bin/wf-daemon relay`, a path rather than a bare name because ssh's command shell is not a login shell. Unknown keys, a name with a colon or a space, a one-letter name (it would read as a drive), an `ssh` starting with `-`, a repeated name, or more than 200 hosts: the file is refused and a panel titled "other machines" says why. |
| On the host | `wf-daemon relay` must be runnable as the `relay` command over ssh, from the same commit as the laptop's build (the handshake refuses anything else, by name). It connects to `transport::address(WORKFLOW_INSTANCE or "default")` — `$XDG_RUNTIME_DIR/workflow/default.sock` — so the ssh session must have the same `XDG_RUNTIME_DIR` as the `systemd --user` service. |
| The relay ends with its daemon | Found by the end-to-end test, not foreseen: tokio reads stdin on a thread nothing can cancel, so a relay whose daemon went away hung until its client next wrote, and the laptop went on believing the host was up. It leaves with `process::exit` now, and a test holds the client open and silent while the daemon stops. |
| A host's link going down | Takes the keyboard only from a pane on that host. **And this machine's link going down no longer takes it from a pane on a host** — the one change to this machine's behaviour, and it can only happen with a hosts file. |
| What the list says | A host's project is `name @host`, and `name @host (unreachable)` while it is down; a host with nothing listed is one row, `@host (connecting)`, `(unreachable)` or `(no projects)`, below the line. The empty pane on a host's row says `connecting to <host>…` or `<host> unreachable: <ssh's or the relay's last line>`; a pane on a host's session that loses it says `<host> lost · reconnecting` on its border. The tree's `offline` title is still this machine's daemon alone. **A host built from different code says `(out of date)` instead** (2026-10-13), and its empty pane says `<host> runs Workflow built from different code; rebuild it there`: the first real mismatch, a comment-and-field edit to `proto.rs`, read as `(unreachable)` and sent the investigation to ssh, which was fine. Its sessions still grey as they would down, and it still retries, so a rebuild there brings it back without touching this app. |
| Tests | Unit: the file, the id tag both ways, the router (including the cross-host detach), ssh's stderr filtering, a missing program said by name, and the world's per-host replace, grouping, unreachable marks and placeholder. `wf-daemon/tests/relay.rs`: the real relay binary against a daemon — handshake and snapshot, its end when the client leaves, its end when the daemon leaves, and its words when there is no daemon. `wf-tui/tests/remote.rs`: the app on two daemons, the second through the relay as a child process (ssh left out of the command line), typing into the host's shell, the host stopped and brought back with this machine's link and session untouched. The daemon-building helpers `launch.rs` had are shared from `tests/support/daemon_bin.rs` for it. |

**Not done.**

- **The live run** the brief's "done means" asks for — the laptop against the real box, a conversation
  run to a finish there, a multi-line paste, a worktree cut, archive and restore, the Wi-Fi pulled and
  restored. The box's daemon was not installed yet. Nothing in this entry has touched real ssh.
- **Everything daemon-side on Linux** the brief lists as "should just work and must be watched
  working" (trust, the worktree cut, hooks and `--settings` merging, paste, resize, the quit prompt).
  No agent has still been launched on Linux; nothing here changed the daemon apart from the relay.
- **`cargo test` and `cargo lint` on Linux** were not run: only `cargo clippy --target
  x86_64-unknown-linux-gnu --all-targets --all-features -- -D warnings` from Windows, which
  type-checks and lints the Linux build, and is clean. CI's ubuntu leg will run the tests on push.
- A host's last-known projects are not saved on the laptop, so a host that is down when the app opens
  is one placeholder row rather than its projects marked unreachable.
- Notifications from a host's sessions (the brief's later item).

**Calls for Josh to confirm** (each taken the conservative way so the build could go on):

1. **Order across machines.** This laptop's projects always come before a host's, and `m` moves a
   project only among its own machine's. Interleaving would need the laptop to save an order of its
   own, beside the daemons'.
2. **The host mark.** `@merger-box` beside each of its projects, rather than nothing. The brief allowed
   either.
3. **Adding a folder there** is the same form with `merger-box:/path`, not a second question.
4. **Retry every 3 s** for a host, against 750 ms for this machine, and ssh's keepalive at 5 s × 3, so
   a pulled network reads unreachable within about 15 s.
5. **A port already in use on the laptop** (say a local dev server on 3000) is ssh's warning and the
   connection goes on without that forward; `ExitOnForwardFailure` was left off so a busy port cannot
   take the whole host away. Nothing in the app says which forwards failed.

**Later, 2026-10-28: `cargo rebuild` updates the hosts too.** M2.9 changed the wire, the laptop was
rebuilt, and merger-box read "out of date" until it was rebuilt by hand over ssh. Josh asked for that
to be part of every rebuild. Now `xtask` reads `hosts.json` and, alongside the local build, runs on
each host: pull `main` into `~/Workflow` (fast-forward only), `cargo build --release -p wf-daemon -p
wf-tui`, `install` both into `~/.local/bin`, then `wf-daemon same-wire` — the new binary asks the
daemon still running whether it speaks the new wire (exit 0 yes, 1 no, 4 nothing answered). Only on
"no" or "nothing" is `wf-daemon.service` restarted, because a restart ends every session the host
runs and a build that left the wire alone has no reason to. The app starts after the hosts finish; a
host that fails is reported and left as it was, and never stops the app. The host builds what GitHub
has, so unpushed commits here are named in a warning — a wire change has to be pushed before the
rebuild, or the host stays out of date. The checkout path, the service name and the systemd user
service are merger-box's setup, written into the script rather than the hosts file.

**M3.22 — Put a project away for later.** ✔ **DONE 2026-10-20** *(not in the original plan; Josh asked for it.)*

**Gate 1 — what will be different for the person using it.** One key marks the project under the
cursor as one for later, and the same key brings it back. The panel then has three groups split by
two lines: projects with something running, as today; then the projects with nothing running that
are still current (the ones being worked on this week); then, under a line labelled "later", the
ones probably not being touched this week but kept to hand. A later project with a session running
again goes to the top while it runs, and back under the line when it stops. Every project starts
current, so nothing moves until somebody marks it.

| Entry | What was built |
|---|---|
| `t` on any row | Moves the project that row is in between current and later, with no question, because only its place in the list changes. On a project you cannot mark (a host placeholder) it does nothing. |
| The lines | The first line, unlabelled, sits between running and current, as M3.20's did. The second reads `── later ──`. A line is only drawn between two groups that both have something in them, so with nothing above them the later projects have no line at all. Host placeholders stay with the current group. |
| What outranks what | Something running beats the mark: a later project with a session that is not waiting is listed with the running ones. |
| Order | Each group keeps the order set with `m`, and `m` moves a project only among the projects in its own group. |
| Where it lives | A flag on the project's row, held by the daemon and written to the state file, so it survives a restart and every client sees it. `SetLater` on the wire, routed to a host's daemon like `SetIsolated`. A project written before this existed reads as current. |

**Diverged from the ask.** Josh's word was "Archive". It is called *later* because archiving already
means putting a conversation away out of the list, and a later project stays listed and works the
same as any other. The key is `t` (for "this week") and not `l`, because `l` is one of the letters
kept free since the arrows already do what it does (Q5); `tests/input.rs` checks that. The help test now
opens at 32 rows: the extra key line pushed the legend just past a 30-row screen, where it can
still be scrolled to. The daemon's connection file went past 500 lines with the new request, so
the helpers that turn a finished job into an answer moved into a file of their own beside it.

**M3.23 — Archive a project.** ✔ **DONE 2026-11-09** *(not in the original plan; Josh asked for it.)*

**Gate 1 — what will be different for the person using it.** A whole project can be archived. It
leaves the main list and goes into an **archive** folder that always sits at the very bottom, below
the later group. The folder starts closed, opens the same way a project does, and the archived
projects inside open in turn. Archiving a project puts all its conversations away with it, ending
anything running there, except a conversation open in another window, which is not ours to end.
Starting a new session in an archived project brings it out by itself; the key that archived it
brings it back too, without its old conversations, which stay put away to be picked out one at a
time.

| Entry | What was built |
|---|---|
| Backspace on a project | Asks, then archives it: the project moves to the folder and every conversation in it is put away, the way Backspace does one. A conversation open elsewhere and a session that never saved a conversation are left where they are; one that would not move does not stop the rest, and the error says how many. |
| Backspace on an archived project | Brings it back, with no question, because only its place changes. On the folder itself it does nothing. |
| The folder | A row of a kind of its own (`NodeKind::Folder`), a root under a fixed key no entity id reaches, there only while something is in it. It starts folded, in a new tree and when it first appears in a running one; once opened it keeps however it was left. Inside, each archived project and its sessions as anywhere else. |
| Its order *(added 2026-12-14, Josh asked)* | Always alphabetical by name, case ignored, then by account. It used to keep the order the projects had in the main list, which read as random once a few were in it. Moving a project up or down does nothing inside the folder, since the name decides its place. |
| What outranks what | The archive outranks everything: a project in it stays in it even with a conversation open elsewhere, since that is the one kind archiving leaves alone. |
| Coming out by itself | The daemon clears the mark when a session it starts in the project has started. `n` on an archived project starts one there; on the folder there is nowhere to start one. |
| Where it lives | `Project.archived`, written to the state file like `later`, so it survives a restart. `SetArchived` on the wire, routed to a host's daemon like the other marks, and run off the connection's thread because it ends sessions and moves files. |

**Diverged from the ask.** Nothing in what it does. Backspace was kept off projects until now so it
could not remove one by accident; archiving a project asks first for that reason, which a single
conversation does not. The connection file was a line short of the limit, so the "run this
elsewhere and only say if it failed" shape that three requests repeated became one helper.

**M3.24 — Mute a project or a session.** ✔ **DONE 2026-11-15** *(not in the original plan; Josh asked for it.)*

**Gate 1 — what will be different for the person using it.** You'll be able to mute a whole project,
or just one session, with a single key, and press it again to unmute. A muted session makes no
sound at all: no ring when it finishes, and no ring when it stops to ask you something. Muting a
project silences every session in it, including sessions in its separate checkouts. Nothing else
changes. Muted sessions still show working, waiting and done exactly as they do now, still count
toward your time, and keep their place in the list. The point is to let a noisy or unimportant
session run in the background while your ear stays on the ones that matter.

| Entry | What was built |
|---|---|
| `s` | On a session, mutes that session; on a project or anything else under one, mutes the project. `s` again unmutes. No question. `s` for silence: Josh asked for `m`, which already picks a project up to reorder it, and chose `s` instead. |
| The mark | A dim `muted` after the name, on the muted session or project. The only visual change: the dot, the colours and the side of the line are drawn as before. |
| Where it lives | A project's mute is a flag on its row in the state file, like top priority. A session's is written against the conversation's own id, like the waiting mark, so it survives a restart, comes back on a saved row, and follows the conversation when it is picked up again. It goes when the conversation is archived. Nothing takes it off by itself. |
| The sound | Still not the app's: the Stop/Notification hook (`~/.claude/hooks/notify.ps1`, outside this repo) now reads the state file's `muted` list and the matched project's flag, and plays nothing for either. It checks the hook's `session_id` and `cwd`, so a session started outside the app in a muted project is quiet too. |

**Diverged from the ask.** "Everything visually would be the same" — except the small `muted` mark,
because without one there is no way to see why a session went quiet or how to undo it. Two files
went over the 500-line limit with the new request: the client's reconnect policy moved out of the
messages file into a file of its own, and the connection's handling of row marks (waiting, muted,
later, top priority, elsewhere, checkouts) became one helper beside it.

**M3.25 — Archiving leaves a session's apps open.** ✔ **DONE 2026-11-19** *(not in the original plan; Josh asked for it.)*

Archiving a conversation, or a project, used to close every app that session had opened — a
browser, an IDE — because they were born into the session's process job and ending the job ended
them. Now archiving ends the agent and its background processes as before, and leaves running any
process with a visible window of its own, together with what that process started.

| Entry | What was built |
|---|---|
| What counts as an app | A process in the job with a visible top-level window, owned windows included (a Windows Forms window kept off the taskbar has a hidden owner), and every job member it started. `contain/spare.rs`. |
| How it is kept | The job's kill-on-close limit is lifted, then every other member is terminated one by one; the settle wait keeps ending newcomers until only the kept ones are left. If nothing has a window, the job is terminated whole, exactly as before. |
| Where it applies | Only archiving (`end_sessions_keeping_apps`). Deleting a session, a worktree, a daemon shutdown and a session exiting on its own still end the whole tree. |
| Unix | Unchanged: the whole process group is still ended. Apps opened through the desktop there are not children of the session to begin with. |

**Diverged from the module's rule.** `contain` said no process walk may decide anything on the kill
path. This one only ever decides what is *not* ended; whatever it misses is ended as before.

**M3.26 — Reliable boxes.** ✔ **BUILT 2026-12-11, the Windows update not yet run against studio-box** *(not in the original plan; Josh asked for it. The
first of three steps toward sessions on any machine in a project; the next two are one project in
several places, and the desktop daemon as a hub between machines.)*

**Gate 1 — what will be different for the person using it.** Every box in the list behaves the same
way and keeps up to date, however many boxes are added. A box that is down still shows its projects
and sessions, remembered from the last time it answered and marked as not connected yet. One update
command brings every box up to date, Windows boxes included, and still ends a box's sessions only
when the new version cannot talk to the old one. A new box gets its own browser ports without anyone
numbering them, and studio-box moves onto the same numbering. Each box has its own line in the list,
always, saying where it stands: connected, connecting, reconnecting, unreachable, out of date, or
turned away.

**Why this comes first.** Josh expects more than one StudioBox, and wants switching between them to
feel reliable every time. The architecture for sessions across machines was settled the same day:
the desktop's background daemon is the hub, shaped like a front door (the app will ask only it, and
it routes), with the choice of machine for a session staying the person's. Rejected: the app as the
go-between (it dies with the window), every machine linked to every other (setup that grows with
every pair), and a front door on an always-on machine (kept as the upgrade if boxes must see each
other with the desktop off). Each of those needs boxes that come back reliably, which is this entry.

| Entry | What was built |
|---|---|
| Remembered rows | Each host's rows and project order are written to `hosts/<name>.json` in the data directory (`hosts::memory`), on a thread of their own, gathered for a second so a busy session is one write, not one per change. On startup `hosts::outbox` recalls each host's file into the world before any link answers. A file that does not parse, such as one from a build with a different wire, is nothing remembered. Ids are kept tagged and tagged again on recall, so a host that moved in the file keeps its rows. |
| Not trusted until it answers | `HostLine::seen` is false until the host's own snapshot arrives this run. Until then its sessions are drawn disconnected and its projects say `(connecting)`, the same way a host that is down says `(unreachable)`. Only rows a host sent this run are handed out to be written down, so recalled rows are never written back as news. |
| One line per machine | With a hosts file, the foot of the sessions panel has a `machines` rule and one line per host: a dot and its name, then `connected`, `connecting`, `reconnecting` (was up this run), `unreachable` (not reached this run), `out of date`, or `turned away` (ssh said the key was refused or the host key changed). The lines come off the list's own area, so scrolling and the mouse work in what is left, and they give way when the panel would keep fewer than three rows of list. The placeholder row for a host with nothing listed is kept, because its empty pane is where ssh's own words are shown. |
| Automatic ports | A host may list `ports` instead of numbering `forward` entries: each is opened here at the host's port plus 10,000 times the host's turn among the hosts that use `ports` (8080 is 18080 for the first, 28080 for the second). A port that would pass 65535 is refused with a sentence saying to number it in `forward`, and so is any port this machine would be asked to open twice, which ssh only warned about before. **studio-box moved onto it** at Josh's word: its hand-picked numbers were already its port plus 10,000, so as the first host with `ports` it opens exactly the ports it did before. The merger box keeps its own numbers. |
| Updating Windows boxes | `cargo rebuild` asks each host what it is before updating it, by sending `echo $env:OS` (PowerShell says `Windows_NT`, cmd echoes it back, a Unix shell says `:OS`), so `hosts.json` needed no new field. A Unix host gets the bash script as before. A Windows host gets a PowerShell script sent with `-EncodedCommand`, so no shell on the way rewrites it: fetch and fast-forward `~\code\workflow`, `cargo build --release -p wf-daemon` with the cargo in `~\.cargo\bin` (not on the path over ssh), then ask `same-wire` of the running daemon with the new binary. The installed binary is renamed aside under a dated name and the new one copied in, because Windows will not overwrite a running program but will rename it; old copies are deleted next time, each one no longer running. Only on a changed wire is the scheduled task "Workflow daemon" stopped, any daemon it left behind ended (never a relay), and the task started. Each host is now asked and updated on a thread of its own, still alongside the local build. The checkout path and the task name are studio-box's setup, written into the script the way merger-box's are into the bash one. |
| Host names | A name may no longer hold a slash or start with a dot, because it names the file its rows are kept in. |
| Size | `model/world.rs` went past the 500-line rule, so the host half moved to `model/world/hosts.rs`. |

**Where it differs from Gate 1, one sentence each.**

- **"Reconnecting" and "unreachable" are told apart by whether the box answered this run**, because
  the link retries in both cases and the difference that matters is whether it was working a minute
  ago.
- **The placeholder row for a box with nothing listed stays** beside its new line, because its empty
  pane is the one place ssh's own reason is shown.
- **A box's kind is asked, not written down**, so a new box needs nothing in `hosts.json` beyond its
  name, its ssh alias and its ports.

**Not done.**

- **The Windows update has not run against studio-box.** It timed out over ssh while this was built.
  The script parses clean in PowerShell 5.1, and the encoded-command path, its exit codes and its
  failure messages were checked on this machine. The kind check was run against merger-box, which
  answered `:OS`.
- **Remembered rows and the machine lines have not been looked at on the real app** with real
  boxes: they are covered by unit tests and a headless screen test.
- `cargo test` and `cargo lint` ran on Windows only, as before; CI's ubuntu leg runs them on push.

**M3.27 — One project, several places.** ✅ **BUILT 2026-12-11** *(not in the original plan; Josh
asked for it. The second of three steps toward sessions on any machine in a project.)*

**Gate 1 — what will be different for the person using it.** When the same project has a copy on
the desktop and a copy on a box, the list shows it once, with every session from both machines under
it and each session saying which machine it runs on. Starting a new task there first asks where it
should run, offering only machines with a copy, defaulting to the last one used, and greying out a
machine that is down or out of date. A project on one machine behaves as it does today. Copies are
linked automatically when their code shares the same online home, and otherwise linked once by hand
("same project as…"), with likely matches offered first; they can be unlinked the same way. The
links are kept on the desktop. Not in this step: making a copy where there is none, moving code
between copies, and sessions talking across machines.

**Josh's answers at Gate 1.** In a folder of several assistants, a copy only ever links to its
namesake on the other machine. A linked entry shows the desktop copy's archived and later marks, and
setting one sets it on every copy. Offering to make a missing copy is left out.

**Where it differs from the sketch before it.** The sketch matched copies by repository alone. On
studio-box, Titan Time's folder is not a repository (its versioned copies sit below it), so matching
on that alone would miss the StudioBox projects this is for; hence linking by hand beside it.

| Entry | What was built |
|---|---|
| A project's home | `Project::home` on the wire: the repository's `origin`, spelled one way by `wf_agent::home::spell` (host and path, lower case, no scheme, credentials, port, `.git` or trailing slash; a local path stays a path). The daemon sets it in `reconcile`, where it already asks git about the project, so it is asked once at startup and again only when the repository moves. "No origin" (git exits 1, says nothing) is an empty home; git failing any other way leaves the home it had, so a hiccup does not break a link. A wire change: every box shows out of date until `cargo rebuild`, which restarts each box's daemon once. |
| Groups | `model/world/links.rs`. Worked out again whenever a project or a link changes: joined pairs first, then projects on different machines with the same non-empty home and the same assistant — those in a folder of the same name first, then any — unless anything on either side was told apart from anything on the other. The folder pass is for several projects in one repository (a subfolder, a checkout), which share a home: each finds its own copy rather than whichever is first in the list. Checking "apart" across both whole groups is what keeps an unlink from being undone by a third machine's copy. Two groups merge only when they share no machine, so a group never holds two of one machine's projects; where two of this machine's could both match a box's copy, the first in the list gets it. The copy an entry is listed as is this machine's when there is one, else the first in list order, and the entry sits where that copy would. |
| The list | A linked entry is the listed copy's row, its label followed by `+<machine>` for each other copy (with that machine's trouble, if any), and every copy's sessions under it. A session on another machine has a quiet `@<machine>` badge; this machine's have none, as everywhere else in the app. The entry runs when any copy has something going, and is archived only when every copy is, because starting a task takes only that copy out of the archive; otherwise it takes the listed copy's later mark. Moving a project steps past copies listed under another, which have no row. |
| Marks | Later, priority, mute and archive (both ways) on a linked entry are sent to every copy, as one `SendAll` effect; with one copy it is the `Send` it always was. Forget, account, checkouts-per-task, moving and bringing a conversation back act on the listed copy only. |
| Where should it run? | `n` on a linked entry opens a short list (`overlay/choose.rs`) of the machines with a copy: `here` and each host by name, with its state. One that is down, out of date or not yet answered is dimmed and the cursor steps over it. The cursor starts on the machine of the session it was on, else the one used last, else the listed copy. Choosing goes through `Action::RunOn`, notes the machine as last used, and opens the usual new-task form for that copy. |
| Linking by hand | "same project as one on another machine, or not" in the jump list (`Action::Link`). On a single copy it lists candidates on other machines with the same assistant and no copy on this one's machine, the same name first, then the same home, then by name; choosing one links them (`Action::LinkTo`). On a linked entry it tells every copy apart from every other at once, with no question, and records them as apart so matching homes do not link them again; linking again clears that. |
| The links file | `links.json` beside `hosts.json`: joined pairs, apart pairs and the last machine per entry, each copy named by machine, folder and assistant, never by id. Read at startup with the hosts; written whole by the app whenever a person changes it. A file that cannot be read is no links: the automatic ones come back by themselves. |

**Where it differs from Gate 1.** Sessions on this machine carry no machine badge, only the others'
do: the app already treats this machine as the unmarked one everywhere. Unlinking asks nothing,
because linking again is one choice away. "Archived" on a linked entry needs every copy archived
rather than following the desktop's copy alone, found in review: a task started on the box would
otherwise sit running inside the archive.

**Not done.** The machine is remembered as "last used" when it is chosen, even if the task form is
then closed without starting anything. A remote's address given as `file:///C:/repo` spells as
`/c:/repo` rather than the folder; nothing in use is written that way. Not yet run against the real
boxes: they need `cargo rebuild` first, which restarts each box's daemon once for the wire change.

**Changed 2026-12-16: unlinking asks.** With three machines it went wrong in use. Unlinking asked
nothing, so the same choice on an entry already linked to one machine split it, and a third
machine's copy could never be added by hand: each try split every copy and wrote "apart" for every
pair, which then stopped the automatic link too (mendix-agentic and Ameristar Orion X ended up
that way). Now the choice on a linked entry lists the copies it could still take, with "tell its
copies apart" last (`Action::Unlink`, not bindable), and linking two groups clears every "apart"
between them, not only the chosen pair's.

**Changed 2026-12-16: bringing back asks every copy.** `u` on a linked entry asked only the copy the
entry is listed as, so whatever had been put away on a box never showed up and could not be
brought back from the app. Now it sends `ListArchived` to every copy whose machine is connected and
opens the list once all have answered: newest first, a box's conversations marked `@box`, and
Enter sends `Unarchive` to the copy it came from. A machine that is down, drops before answering,
or answers with an error is named on a last line ("Could not reach box."), so it never reads as a
machine with nothing put away. No wire change.

**M3.28 — Box time counted here.** ✅ **BUILT 2026-12-15** *(not in the original plan; Josh asked
for it. It brings forward one small piece of the third cross-machine step, the hub.)*

**Gate 1 — what will be different for the person using it.** Today each machine keeps its own record
of working time, and your laptop's hours panel and today's total only count the laptop's own — so
time spent on studio-box or merger-box never shows up there. After this, your laptop keeps one
record that covers every machine. Time spent in a project counts the same way wherever its session
ran — working, waiting on you, you typing into it or reading it — under the same project, account,
branch and ticket it would have had on the laptop. When a project has a copy on the laptop and a copy
on a box, its time is one project's time under one name, and a minute when both copies were busy
counts once. Each box keeps recording while your laptop is off or out of reach, and the laptop
catches up on everything it missed the next time it can reach the box, so no box time is lost.

**Before it, by hand (2026-12-15).** studio-box had no accounts file, so every project there had a
blank account and so did all its time. It was given one (`titan`, its only account, the default),
and its record since 2026-12-09 was relabelled `titan` in place, with the original kept beside it as
`2026-12.jsonl.bak-before-titan-relabel`.

| Entry | What was built |
|---|---|
| Asking a box | `wf-daemon record <since>` prints the box's projects as saved (a header line: name, folder, assistant, home), then every fact of its record from `since` milliseconds on, at most 20,000 (`diary/far.rs`). It reads files only: never binds, starts anything or asks the daemon there, so an older box that does not know the word fails to bind and exits, harmlessly. |
| The hub's first job | `boxes.rs`: once a minute this machine's daemon reads `hosts.json` again and, for each box, runs `ssh … "<relay's program> record <since>"` (the relay command with `relay` swapped for `record`; no port forwards, hidden console on Windows), a page at a time until a short one. What went wrong is logged once each time it changes. |
| A box's copy | `time/hosts/<name>/` beside this machine's months: the same monthly files, kept by a `Diary` opened with `mirror_in` (no `Start`, because no daemon started here), plus `projects.json`. The next ask starts at the copy's newest fact; facts at that same moment are compared so none is kept twice. A box gone from the hosts file keeps its copy and its time. |
| Counting | Each copy is tallied on its own, so a box's heartbeats and restarts never stand in for this machine's. `diary/merge.rs` then renames a box's span in a linked project to the copy the app lists it as (this machine's, when it has one), joins spans of one project, ticket and kind where they overlap, and cuts ordinary time wherever the project was marked as in another app on any machine. Today's line and the hours panel both come from this (`Daemon::time_report`, `Daemon::today`), and a fetch that brought anything new sends everyone today's line at once. |
| One rule for links | The grouping rule moved from the app to `wf_core::links` (`group`, `Links`, `Place`, the file), because the daemon must agree with the app about which copies are one project. The app's `regroup` calls it; its tests are unchanged and pass. |

**Where it differs from Gate 1 and the hub decision.** The hub was to talk to boxes over the app's
own connection. A new message there changes the wire, and a box restarts its daemon for that,
ending its sessions. A command over ssh asks for nothing the wire has to carry, so the boxes only
need the new build installed, not restarted. When the hub proper is built, this can move onto its
link.

**Not done.** A box's copy is up to a minute behind, so a session there that just started shows in
today's line a minute later. A relay that is not `<program> relay` cannot be asked; no box has one.
A box's daemon still holds its last few days in memory as they were before the relabel until it
next restarts, which matters to nothing now: what is copied is read from its files.

**M3.29 — Moving a session, sending a file.** ✅ **BUILT 2026-12-17, not yet installed anywhere**
*(not in the original plan; Josh asked for it. It brings forward a second small piece of the third
cross-machine step, the hub.)*

**Gate 1 — what will be different for the person using it.** *Moving a session.* You pick a session
in the list, choose "move to another machine", and pick where. It reappears there as the same
conversation, with its full history, ready to carry on. Its work comes with it: saved work that was
never shared online, unsaved edits, new files, and any files it made or changed outside the project
folder. Nothing is lost on the old machine: the session is put away there, not deleted, and its
files stay, and that only happens once everything has arrived and been checked. Nothing is
overwritten on the new machine: if that copy of the project has different unsaved work in the way,
the move stops and says what clashes. A session in the middle of working isn't cut off; you're asked
to let it finish first. Running programs don't move. *Sending a file.* In any session, on any
machine and under any account, you can say "send this file to studio-box-2". It goes there and
you're told where it landed. Folders work too, and it asks before replacing anything. *The desktop
does the carrying*, so it must be on; with it off, a file sent from a box waits until it is back.

**Josh's answers at Gate 1.** A session can only go to a machine that already has a copy of the
project. Passwords and private settings files are not copied; the move lists any it left behind.

| Entry | What was built |
|---|---|
| The two ends | `wf-daemon carry <verb>`, run here as a child process and on a box over ssh like `record` (`carry/`). A line of JSON asks, a line answers, and files follow either way. `find`, `look`, `out` and `in` are run in that order by `carry/hub.rs` on this machine, then `away` puts the session away where it was. What passes through is kept in a private folder here until it is done. |
| A project's work | Real git, in a bundle holding only the commits the other end lacks (`carry/repo.rs`). Unsaved and new files travel as a commit nobody sees, and are unsaved again on arrival. The other end goes forward to the session's commit, switches to its branch, or makes the linked checkout it lacks. A project that is a plain folder of checkouts, as the Mendix ones are, sends the ones the session worked in. |
| Other files | Read out of the conversation (`carry/wants.rs`): what its tools edited, and files its commands named in the project or the home folder. Claude's memory, edit history, task list, subagents and kept output go too. |
| Stopping | `carry/dest.rs` looks at everything first and changes nothing if anything in the project is in the way: different unsaved work, commits on both sides, a conversation that went on separately. A file from *outside* the project that is already there and different is left alone and listed instead. |
| Asking for it | "move this session to another machine" in the jump list, with the same list of machines as "where should it run?". `Request::Carry` and `Event::Carried` are new, and so is `Request::WhereKept`, by which an end asks its own daemon about a session. A wire change. |
| Sending a file | `wf-daemon send <path> <machine>` (`carry/send.rs`, `carry/file.rs`). It lands in the same place in the same project, or in Downloads, or where `--to` says. Something different already there stops it until `--replace`. |
| From a box | A box leaves a note in its outbox and waits; this machine's daemon keeps one quiet ssh connection to each box to hear of them (`carry/outbox.rs`). A box may only send its own files, and only into a project or the home folder, never a settings folder such as `.ssh`. |
| The skill | `send-file`, kept in the program and written into every account by `wf-daemon skill`, which `cargo rebuild` runs on each machine. It asks before replacing. |

**Where it differs from Gate 1.** A session running in a checkout of its own is refused, with the
reason: nothing in the list is set up that way today. What was staged arrives as unsaved, not
staged. Fetching a file from another machine (`--from`) works on the desktop only.

**The wire's fingerprint now covers `proto/time.rs`**, which it had missed.

**How it was checked.** `tests/carry.rs` moves sessions between two folders standing for two
machines, with real git. Then a throwaway daemon here and one on studio-box-2, each with its own
home and data, moved a session there and back over ssh, refused a clash, and sent files both ways.

**Not done.** Not run with merger-box, nor with a real session or a large project. Sessions already
open when the skill is installed may need restarting to see it.

**Coming back over its own copies** *(added 2026-12-22, a bug Josh approved at Gate 1)*. The first
real move there and back, laptop to dev-box, was refused on the way home: a move leaves the first
machine's files as they were, so unsaved work that had gone further met its own older copies and took
them for somebody else's. Now a machine a session leaves writes down what each file held
(`carry/behind.rs`, in the instance's `moved` folder), and when the session comes back a file that
still holds exactly that is replaced: by the newer unsaved version, by the commit it ended up in, or
by nothing if it was dropped. A file touched since still stops the move and is named. The note only
counts once the session has really gone, is used up by its return, and is not trusted when the work
comes back on another branch. Files git ignores and files outside the project are treated the same.
No wire change. Letting a session in a checkout of its own be moved was planned with this and dropped:
all of merger-app's sessions were found to run in the project's folder and work in checkouts from
there, which already moves.

**M3.30 — Sharing a secret between machines.** ✅ **BUILT 2026-12-22, not yet installed anywhere**
*(not in the original plan; Josh asked for it. It builds on M3.29's carrying.)*

**Gate 1 — what will be different for the person using it.** In any session, on any machine, you can
say "give studio-box-2 the database password for this project". The session there can then use it,
without you copying, pasting or seeing it. It never appears in either conversation, in the logs, or
in anything saved along the way: both sessions see only its name, where it landed, and whether it
arrived intact. It arrives in the form the project needs, one entry in a private settings file or a
whole file. Everything else in that file is left alone, a different value already there is asked
about before it is replaced, and it is never put where it would be shared with the project's code.

**Josh's answers at Gate 1.** A session may ask another machine for a secret it is missing, and
nothing leaves until Josh says yes to that request. merger-box is included, and every secret to or
from it is confirmed.

| Entry | What was built |
|---|---|
| The command | `wf-daemon secret send`, `get` and `names` (`carry/secret_words.rs`, `carry/secret.rs`). With no place given for the other machine, it is the same file in its copy of the same project. `names` lists a file's entries without what they hold, so a session never has to open it. |
| The kinds of file | One entry of a `.env` or a JSON file, edited in place so comments, order and spacing stay (`carry/entry.rs`); any other file whole. The result is read back before it is called done. A file that replaces another keeps who may read it, and a new one is the person's alone. |
| Keeping it out of sight | It goes through the desktop's memory, in the question and answer themselves, never on a command line or in a file on the way. The note a box leaves holds only names and places. No error quotes what a file holds. |
| The yes | A window from the desktop's own daemon (`carry/consent.rs`), so the app need not be open and **the wire is unchanged**: no box has to restart its daemon. Every `get` asks. A `send` asks unless both machines are in `trusted-with-secrets.json` beside `hosts.json`, so a new machine is asked about until it is listed. |
| Waiting for it | Each note from a box is now seen to on its own, so one waiting for a yes holds up nothing else. A link that drops while the window is open does not ask twice (`IN_HAND`). |
| Where it may go | Refused if the file is in a repository that does not ignore it. A box may put one only where it may put a file, or in a `.env` file there. |
| `send-file` | A private file sent with it asks in the same cases, or it would be a way round. |
| The skill | `send-secret`, installed beside `send-file`. |

**Where it differs from Gate 1.** The computer's own password store was left out. Windows does not
let a program that arrived over ssh use it (tried on studio-box-2: "Credentials cannot be saved from
this logon session"), and merger-box has none.

**What it does not stop.** A session that means to read a secret on its own machine can, and one that
can sign in to the desktop over ssh, as studio-box-2 can, does not need to ask. This is there so that
no session has to see one, not to hold one that is set on it.

**How it was checked.** Unit tests, then a throwaway daemon here and a throwaway copy on studio-box-2
with made-up secrets: sent, refused, fetched and asked for from the box, with the link cut while the
window was open. Both sides' data and logs were searched for the value.

**Not done.** Not run from a real session, nor with dev-box, which took merger-box's place in
`hosts.json` the same day. Not being listed, it is asked about every time, as merger-box was to be. The window needs the desktop to be
Windows; anywhere else, whatever needs a yes is refused.

**M3.31 — Letting an agent run the app.** ✅ **BUILT 2026-12-22, not yet installed anywhere** *(not in
the original plan; Josh asked for it. It takes "agent-initiated worktree creation" off L4's "maybe
later" list with it.)*

**Gate 1 — what will be different for the person using it.** You can tell an agent "add this project
on studio-box-2 and join it with the one here", and it shows up in your open app as one project. The
same goes for the rest of what you do in the list. *Projects*: add, join, split apart, reorder, mark,
mute, archive, move or remove them. *Sessions*: start one on whichever machine you name, send it a
message, see what it is doing and what it last said, restart it, put it away, bring it back, or move
it to another machine. *Time*: ask where your time went. Anything that would end running work or
delete a working copy puts a yes/no question on the desktop's screen first; everything else just
happens, because it can be undone. An agent cannot answer when another session is asking your
permission for something. An agent on the desktop manages every machine; one on a box manages only
that box for now. Secrets and sending files are left out, because agents can already do both, and so
is anything that only affects your view.

| Entry | What was built |
|---|---|
| The server | `wf-daemon mcp` (`crates/wf-daemon/src/mcp/`): JSON-RPC over stdin and stdout, written by hand, because the four messages it answers are less than a dependency would be. A client of the daemons like the app and the relay: this machine's over its socket, a box's over ssh. One connection per call. **No wire change**, so no box has to restart its daemon. |
| The tools | 23, in one table (`mcp/tools.rs`) that both the list an agent gets and the check on what it sends are read off. Things are named by references such as `studio-box-1#17`; ids are never reused, so an old one finds nothing rather than something else. |
| The yes | The window secrets are asked about in (`mcp/approval.rs`). From a box it goes through the outbox, and is taken back if nobody answers in ten minutes. Archiving asks only if a session is in the middle of something; removing a project asks if anything is open in it at all; deleting a checkout always asks. |
| Speaking to a session | Only one whose turn is over (`mcp/sessions.rs`). Not while it works either: a permission question can come up between looking and pasting, and the Enter that sends the message would answer it. `wait_minutes` waits for the turn to end. Every message ends by saying it came from an agent and is not the person's approval, or "approved, go on" would pass for Josh's at a gate. One starting with `!` is refused, because the CLI runs that as a command. |
| Reading a session | Off its transcript, on its own machine (`carry said`). Not off its screen: showing that is attaching, which resizes it, marks it read and counts as Josh's time. |
| Joining | The rule for joining and splitting moved to `wf_core::links`, so the app and the server share it. The app now looks at `links.json` once a second and takes up what something else wrote; until now it read it at startup only and wrote over any other change. |
| Installing | `wf-daemon skill`, which `cargo rebuild` runs on every machine, also adds one entry to each account's config (`mcp/install.rs`). It runs from a copy, `workflow-mcp` in the data folder, so that a rebuild neither ends it nor is blocked by it. |

**Where it differs from Gate 1.** A message cannot be sent to a session while it is working, only
once its turn ends. A new session has to be given something to do. Claude Code's own permission
settings still apply to the tools on top of all this.

**What it does not stop.** An agent that can run programs can end them, or speak to the daemon
itself. The yes is there so that none does so in passing, not to hold one that is set on it.

**How it was checked.** `tests/mcp.rs` runs the tools against real daemons, with the person's answer
made up both ways. The build was then run against the desktop and all three boxes, looking only, and
against two boxes' projects with throwaway settings, joining and splitting. Claude Code started it
and connected.

**Not done.** The window itself, a question asked from a box, and moving a session from an agent have
not been run for real: the boxes need this build first. Claude Code sessions already open will not
have the tools until they are started again. Moving a project's folder *from the app* still loses what
it was joined with by hand; from an agent it does not.

**M3.32 — Copying and opening what a session wrapped.** ✅ **BUILT 2026-12-23** *(not in the original
plan; Josh asked for it)*

**Gate 1 — what will be different for the person using it.** Copying a paragraph or a command that
only wrapped to fit the window gives one continuous line, without the margin Claude puts down the left
side; real line breaks and code's own indents stay. A web address is one link however many rows it
covers: copying gives the whole of it, and Ctrl+click on any part opens it in the browser of the
machine you are sitting at. Where it is not clear whether a break is real, the break stays.

| Entry | What was built |
|---|---|
| Rows back into text | `model/flow.rs`. A break is undone when the next word would not have fitted on the row, unless something says it may be real: a list item, a comment, the end of a statement, a table, lines lined up deeper than Claude's margin outside a list. A word cut at the edge is joined without a space. A shell's own wrapping, which has no margin, is undone exactly. |
| Decoration | The dot a reply starts with, the elbow under a tool call and the bar beside a quote are not copied. The margin every highlighted line shares is dropped, and only that. |
| Links | Ctrl+click opens one (`browser.rs`), http and https only, and the program in the pane is not told. An address over several rows is also marked as a link for the host terminal (OSC 8), because Windows Terminal finds addresses a row at a time and keeps a Ctrl+click on one to itself: without the mark it opens the first row's part and the app never hears of it. In VS Code the terminal opens links and reports the click too, so there the app leaves it to the terminal. |

**No wire change.** The emulator knows which rows the terminal itself wrapped and the wire could carry
it, but Claude Code does its own wrapping, so that would have helped shells only, at the price of
restarting every daemon. Links Claude puts behind a name ("see the docs") need the same: their address
is dropped before it reaches the app, so Ctrl+click on one still goes to Claude, as before.

**How it was checked.** `tests/flow.rs` reads the text back off screens recorded from Claude Code
2.1.357 at two widths (`tests/rows/`), which is also where the rules came from. *Not hand-tested:*
Ctrl+click in Windows Terminal and in VS Code.

**Where it will guess wrong.** Two long lines of code at the left edge of a block, the first ending
within a word of the pane's edge and not in a way that ends a statement, are joined. Wrapped prose
that breaks after a semicolon, or before a dash, keeps its break.

**M3.34 — Waiting sessions below the line.** ✅ **BUILT 2026-12-30** *(not in the original plan; Josh
asked for it. M3.33 is the Mac work, on its own branch.)*

**Gate 1 — what will be different for the person using it.** A project with both kinds of session is
listed twice: its in-progress sessions under it in the top section, and its waiting ones under it
again below the line. The top section holds only what is in play, and everything parked is together
below. Waiting means the purple circle; a session that finished, or is asking something without the
mark, stays at the top.

| Entry | What was built |
|---|---|
| Two listings | `World::bands` (was `band`) gives one or two groups for a project, and each listing shows only the sessions that belong in its group. With one kind of session a project is listed once, as in M3.20. The waiting half of a later project is under the "later" line. An archived project is listed once, whole. |
| Same project | Both rows carry the project's own key, so every action from either is on the whole project. A flag on the row says which listing it is. |
| Folds | Each listing folds on its own. One that only crosses the line takes its fold with it; one that splits off starts like the one it left, or as it was when the two last merged, so a machine dropping out for a moment does not lose it. |
| The cursor | Follows the session it is on across the line. When the listing it lands in is folded, it stops on that project's row. |
| `m` | Moves the project among those in the section it was picked up in. The two halves share one order, so the other half can move too. |

**Kept from M3.20.** Sessions on a machine that cannot be reached are drawn as disconnected and stay
above the line until it is back, waiting or not.

**Fixed 2026-12-31: archiving a project with a copy on a sleeping machine.** The Mac's copies linked
themselves to projects here, and an entry is archived only when every copy is, so with the Mac asleep
archiving changed nothing in the list. Backspace again then read this machine's copy, already archived,
and brought it back. Now a copy with no sessions on a machine that is not answering has no say
(`World::is_archived`), and Backspace goes by where the entry is listed. A copy still not archived when
its machine answers puts the entry back in the list, and Backspace there archives it.

**Fixed 2027-01-01: clearing an ended session whose conversation moved on.** Picking an ended session up
again gives its conversation to a new row and leaves the old one showing its last screen. Archiving that
old row was refused, because it had no conversation left to put away, so nothing could clear it until the
daemon restarted. Backspace now removes an ended row with no conversation behind it. Archiving a whole
project still leaves such rows alone.

---

## Seams

### Consumed from Layer 1 — the screen model

```rust
pub trait ScreenView {
    type Row<'a>: Iterator<Item = CellRef<'a>> where Self: 'a;
    fn grid_size(&self) -> (u16, u16);              // cols, rows of the live grid
    fn oldest(&self) -> u64;                        // line number of the oldest line held
    fn live_top(&self) -> u64;                      // line number of the live grid's top row
    fn cursor(&self) -> Option<(u16, u16)>;         // grid coords; None when hidden
    fn row(&self, line: u64) -> Option<Self::Row<'_>>; // None: gone, or history not yet here
    fn resize(&mut self, cols: u16, rows: u16);
    fn alt_screen(&self) -> bool;                   // for the wheel policy
    fn mouse_mode(&self) -> MouseMode;              // Off | Click | Drag | Motion, + encoding
}

pub struct CellRef<'a> {
    pub ch: char,                 // the base character…
    pub combining: &'a [char],    // …and any combining marks: one grapheme cluster
    pub fg: Color, pub bg: Color, // our own Color, not ratatui's
    pub attrs: Attrs,             // bold/dim/italic/underline/reverse/strike/hidden
    pub width: u8,                // 1, 2, or 0 for a continuation cell — AUTHORITATIVE
}
```
Row-wise (`row()` returning an iterator) rather than `cell(x, y)`: the widget walks rows, and a
virtual call per cell over 80×40 every frame is measurable. **As built at M3.3** — see that entry
for why `text: &str` became `ch` + `combining` and why the row is a GAT. **Line numbers are
absolute and monotonic as of M3.6**, as D6 asked; that entry says how they are counted and why
history is fetched rather than sent.

**Layer 1 owns:** byte parsing, line wrapping, scrollback storage and eviction, the authoritative
per-cell width, the child's negotiated keyboard flags, key→byte encoding (recommended, D5), and
what the child has asked for in mouse mode.

**Deliberately NOT in this seam:** Layer 1 never sees a `Rect`, a `Theme`, a `ratatui::Color`, or a
scroll offset. Layer 3 never holds a parser, never sees a byte, and mutates the screen only through
`resize`. No callback from Layer 1 into the UI — if the emulator must surface something (an OSC 52
clipboard write, a title change), it parks it and Layer 3 drains it on the next tick.

**Two things to pass to the Layer 1 owner**, both learned from nebula:
- **The DECSTBM scrollback gap.** Upstream `vt100` discards rows scrolled out of a top-anchored
  DECSTBM region on the primary screen. Nebula had to vendor a patched fork because of it — without
  the patch, Codex's ratatui inline viewport left the scrollback empty and wheel-up over a Codex
  agent did nothing. Any emulator we write must put those rows in scrollback.

  > **Passed on and checked, 2026-09-24 (L1 M1.6).** `alacritty_terminal` 0.26 already does it
  > right, and right in both directions: top-anchored regions feed scrollback, regions with a top
  > margin do not. No patch and no fork. The check is `wf-screen/tests/conform.rs`, and it stays
  > as the regression test for the day the emulator is swapped — which is what this warning was
  > really for.
- **Parsing is the hot path.** Nebula sets `opt-level = 3` for dependencies in *dev* builds
  specifically because a 1MB scrollback replay parses in 50–140ms unoptimised versus under 15ms
  optimised, and every session switch paid it. Budget accordingly.

### Consumed from Layer 2 — session state over the protocol

```rust
enum ServerMsg {
    Snapshot { projects: Vec<Project>, worktrees: Vec<Worktree>, sessions: Vec<Session> },
    Upsert(Entity),
    Remove(EntityId),
    Attached { session: SessionId, base_seq: u64, replay: Bytes },
    Output   { session: SessionId, seq: u64, data: Bytes },
    Exited   { session: SessionId, code: Option<i32> },
    Error    { req: ReqId, message: String },
}

enum Effect /* Layer 3 -> Layer 2 */ {
    Subscribe,
    Attach { session: SessionId, from_seq: Option<u64> },
    Detach { session: SessionId },
    Input  { session: SessionId, data: Vec<u8> },
    Resize { session: SessionId, cols: u16, rows: u16 },
}
```
Flat vectors with parent ids, not a nested tree — the UI does its own flattening and the protocol
stays dumb. Entities carry id, parent id, display name, and an opaque `status: StatusId` that
Layer 3 resolves through Layer 4's table.

**Open fork for the Layer 2 owner (Q2):** does the emulator run client-side (Layer 2 ships bytes +
a sequence number; Layer 3 holds the parser — nebula's choice, and what the shape above assumes) or
daemon-side (Layer 2 ships screen diffs)? Client-side keeps the protocol trivially simple and is
proven; daemon-side is better over ssh and with several attached clients. **Decide before M3.5.**

**Deliberately NOT in this seam:** no UI state in the protocol. Nebula ships an opaque `ui_state`
JSON blob through the daemon so a restart restores the cursor — tempting, and it makes the daemon a
store for something it has no business knowing. Persist UI state client-side in a local config file.
No rendering hints, no colours, no row ordering from the server.

### Exposed to Layer 4 — how a harness contributes

**As built at M3.7** — see that entry. `crates/wf-tui/src/harness.rs`:

```rust
pub type StatusId = &'static str;          // NOT a String — see the constraint below

pub struct StatusKind {
    pub id: StatusId,          // "running", "needs_feedback", …
    pub label: &'static str,   // for the row, the footer and the help screen
    pub rank: u8,              // rollup severity — Layer 4 owns the ordering
    pub role: Role,            // a THEME ROLE, not a colour
    pub glyph: Glyph,          // { unicode: char, ascii: char } — Layer 3 picks
}

pub struct Badge { pub text: String, pub role: Role }
pub struct HarnessAction { pub id: &'static str, pub label: &'static str }
pub struct SessionView<'a> { pub label: &'a str, pub status: Option<StatusId> }

pub trait Harness: Sync {
    fn statuses(&self) -> &[StatusKind];                      // the only one required

    fn badges(&self, s: &SessionView) -> Vec<Badge> { … }     // "3 tools", "opus", …
    fn pane_notice(&self, s: &SessionView) -> Option<String> { … }   // "starting…"
    fn actions(&self) -> &[HarnessAction] { … }              // named, for the jump list

    // Provided; a harness overrides one only to disagree with it.
    fn status(&self, id: &str) -> &StatusKind { … }          // unknown id → unknown()
    fn unknown(&self) -> &StatusKind { … }                   // the lowest-ranked entry
    fn disconnected(&self) -> &StatusKind { … }              // every session, daemon gone
    fn rank(&self, id: &str) -> u8 { … }
}
```
Layer 4 supplies **data**: strings, ranks, theme roles, glyph pairs. Layer 3 decides layout, resolves
roles to colours, picks the unicode or ASCII glyph by terminal capability, and truncates to fit.

**The one constraint worth knowing before Layer 4 is written:** `StatusId` is `&'static str`, so a
harness cannot mint a status id at runtime. Its vocabulary is a fixed table it declares. That is
what lets the tree hold `&'static dyn Harness` and roll up without borrowing the model back, and it
is also why a config-file harness would have to leak its table once at startup.

**`disconnected()` is the one status Layer 3 asks for by meaning rather than by id**, because it is
the one Layer 3 decides: the last word from the daemon is not a status anyone should trust once
there is no daemon. It defaults to looking up `"disconnected"`; a harness that spells it otherwise
overrides it, and one that does not gets `unknown()` — its idlest state, which is wrong, so
overriding is the point of the hook existing.

**Deliberately NOT in this seam:** Layer 4 does not draw. There is no
`fn render(&self, f: &mut Frame, area: Rect)`, no `Rect`, no `Style`, no `Span`. The moment a harness
can draw, `view/tree.rs` grows a per-harness arm and we are back to nebula's 8,000-line file.
Layer 4 also does not contribute keybindings — it contributes *named actions*, which the jump list
offers by name and `Effect::Harness(id)` hands back. Binding one to a key would need an `Action`
that carries an id, and nothing wants that yet. And Layer 4 never sees the screen model; status
detection runs where the emulator is and arrives here as a `StatusId`.

---

## Cross-platform risks

Everything in this section was checked against crossterm 0.29's actual source, live GitHub issues,
or probed on this machine.

**X1 — `KeyEventKind` on Windows. The biggest one.** crossterm's own doc comment on `KeyEvent::kind`
says the kind is set *"Unix: only with `REPORT_EVENT_TYPES` pushed; **Windows: always**"*, and
`event/sys/windows/parse.rs` is literally
`let kind = if key_event.key_down { Press } else { Release };`. So **on Windows you get a Release
for every keystroke, unconditionally, with no way to turn it off**, where unix gives Press only.
Unfiltered, **every key fires twice** and every toggle appears broken.
Filter to `Press` at the single routing entry point — crossterm 0.29 has `Event::is_key_press()`
for exactly this, and it is what ratatui's own 0.30 quickstart uses. Note **Windows never emits
`KeyEventKind::Repeat`** — auto-repeat arrives as repeated `Press` — so `== Press` is correct and
simpler than `!= Release`. Add a test that feeds a Release and asserts the model is unchanged.
Nebula gets this right despite having no Windows support at all, which suggests it bit someone.

**X2 — No kitty keyboard protocol on Windows, and it is crossterm's fault, not the terminal's.**
`PushKeyboardEnhancementFlags` has `is_ansi_code_supported() -> false` on Windows and a winapi path
returning `ErrorKind::Unsupported`; `supports_keyboard_enhancement()` is hard-coded `Ok(false)`.
Open as crossterm #1022. Windows Terminal *does* implement KKP (microsoft/terminal #11509 closed
2026-02-17, shipped in **Preview 1.25.622.0, 2026-03-05**) — but the stable channel is still 1.24.x,
and crossterm cannot reach it regardless.
**Consequence: design the default keymap so every action is reachable with legacy encoding only** —
plain keys, Ctrl+letter, Alt+letter, function keys. A kitty-only chord may only ever be a *second*
binding on an action that already has a legacy one (nebula does this: `focus_next` is `tab` *and*
`ctrl+shift+l`). Never `Shift+Enter`, `Ctrl+Shift+*` or `Ctrl+Esc` as a sole binding.

**X3 — AltGr is Ctrl+Alt on Windows** under crossterm's legacy console input. On non-US layouts
AltGr+key arrives as Ctrl+Alt+key, so any `Ctrl+Alt+*` default binding eats a character the user was
trying to type. **Rule: no Ctrl+Alt defaults, ever.** (termina's VT mode claims proper AltGr; the
legacy path does not.)

**X4 — Bracketed paste does not work on Windows. This one is product-relevant.**
`EnableBracketedPaste` emits `CSI ?2004h`, but crossterm's Windows input path never parses
`ESC[200~`, so **`Event::Paste` is never produced**. A paste arrives as a burst of
`Event::Key(Char)` plus Enter for each newline. crossterm #737 has been open since 2022-12-31, and
crossterm #962 (open) reports that enabling it on Windows actively corrupts pasted `\n` into
Ctrl+Enter on some terminals.

This is not cosmetic: pasting a multi-line prompt into Claude Code, without bracketed-paste markers,
submits after the first line. Three responses, in order:

1. **Do not call `EnableBracketedPaste` on Windows at all** (avoids #962).
2. **Write a paste coalescer** in `input/paste.rs`: buffer `Char` events that arrive with under
   ~5ms between them in runs longer than ~3, flush as one chunk, and wrap it in
   `ESC[200~ … ESC[201~` ourselves before handing it to the child. Heuristic and imperfect — a very
   fast typist can trip it — but it is the difference between paste working and not.
3. **Evaluate `termina` at M3.4** (D1). *(Done, and adopted: termina delivered a real paste in all
   three terminals, crossterm in none, and the coalescer from response 2 was deleted — see M3.4.)* Its VT mode gives real bracketed paste on Windows 10
   17763+, which crossterm structurally cannot.

**X5 — Ctrl+C.** In raw mode crossterm disables processed input, so Ctrl+C arrives as a key event
rather than a console control event — but conhost, Windows Terminal and VS Code's terminal have
historically differed on whether `CTRL_C_EVENT` still reaches the process. Do not rely on signals
for quit; bind it explicitly, and install a console-control handler only as a last-ditch
terminal-restore path.

**X6 — Mouse.** `EnableMouseCapture` hard-codes `is_ansi_code_supported() -> false` on Windows and
goes through `SetConsoleMode(ENABLE_MOUSE_INPUT)`, so mouse events come from `INPUT_RECORD`s
identically on conhost and Windows Terminal — no SGR parsing involved. It generally works. Known
live defects: **crossterm #986** (Shift modifier does not work on mouse events, Windows 11 Terminal,
open since 2025-04-13) and **#1108** (third-party Windows terminals that emit *unix-style* SGR mouse
sequences — the JetBrains/RustRover embedded terminal — produce garbage key events instead, open
2026-08-10). Separately, with capture on, **the terminal's own text selection is taken away**; in
Windows Terminal the user holds Shift to get it back, which is neither obvious nor universal, and it
will be the first complaint. **Recommendation: capture on by default, a config flag to turn it off,
and nothing in the UI that requires a mouse.** See Q3.

**X7 — Unicode width.** Four separate disagreements, all real:
- `unicode-width` 0.2.2 (Unicode 17) vs what a terminal actually paints. ratatui's constraint is
  `>=0.2.0` with no upper bound since PR #2498.
- **ratatui #1271 "Fix unicode text width calculation" is open since 2024-08-03** —
  `UnicodeWidthStr::width` counts a newline as one column, wrong for terminal rendering, with ~45
  call sites and no one-off fix. ratatui #925 (ZWJ emoji displayed wrong) has been open since
  2024-02-05.
- **Ambiguous width.** `unicode-width` offers `width()` (ambiguous = 1) and `width_cjk()`
  (ambiguous = 2); **ratatui always uses `width()`**. Windows Terminal merged a configurable
  ambiguous-width policy (microsoft/terminal #19864, 2026-02-27, closing a 7-year-old issue), so a
  WT 1.25 user can set ambiguous-wide — at which point ratatui under-measures and columns drift.
  **There is no negotiation protocol; you cannot detect the setting.** Unavoidable known hazard.
- **conhost vs modern WT.** WT implemented grapheme clustering in #16916 (2024-06-26) and fixed
  emoji width in #17342 (2024-07-03); conhost and pre-2024 builds still disagree with
  `unicode-width` on emoji.

Mitigations: **trust Layer 1's per-cell width for pane content**, using ratatui 0.30's
`CellDiffOption::ForcedWidth` so ratatui does not re-measure (D3). For our own chrome, measure with
`unicode-width` and stay inside a small vetted glyph set. **Avoid entirely: emoji, ZWJ sequences,
variation selectors, combining marks, and anything from the Nerd Font private use area.**

**X8 — Windows Terminal vs conhost.** WT (1.24.11911.0 is installed here; the OS is 26200, and no
`DelegationConsole` override is set, so WT is also the OS default terminal) is the primary target.
conhost with `ForceV2` (set on this machine) supports VT processing on 1809+, but its default raster
font has no `●` and limited box-drawing, its colour handling is coarser, its mouse is worse, and
resizing reflows the buffer in ways that can lose content.
**Plan: detect and degrade.** `WT_SESSION` present ⇒ Windows Terminal; `TERM_PROGRAM=vscode` ⇒
VS Code; otherwise assume conhost and switch to the ASCII glyph set (`*`/`o` for dots, `|-+` for
rules). Test conhost once per milestone; do not optimise for it.

**X9 — Truecolor detection. `COLORTERM` is a dead end on our primary target.**
Probed on this machine with a clean environment: a fresh Windows Terminal window reports
`COLORTERM=[]`, `TERM=[]`, `TERM_PROGRAM=[]`, `WT_SESSION=[<guid>]`. This is by design and it is not
about to change — **microsoft/terminal #11057 "WT should set COLORTERM" has been open since
2021-08-26** (milestone: Backlog), and PR #20420, which would have set it, was **closed unmerged on
2026-09-02**. The VS Code terminal *does* set `COLORTERM=truecolor` (also probed).
So a `COLORTERM`-based check reports "no truecolor" on a terminal that has always had truecolor.
Crates that only sniff env vars inherit this: `supports-color` 3.0.2 is env-only and has had no
commit since 2024-11-26.
**Rule:** `COLORTERM` contains `truecolor`/`24bit` ⇒ yes; else on Windows, if
`ENABLE_VIRTUAL_TERMINAL_PROCESSING` can be enabled ⇒ assume yes (conhost has had 24-bit since
Win10 1703 and WT always has); else 256. Always allow a config override. If we want a crate rather
than four lines, use **`anstyle-query` 1.1.5** (2025-11-13, maintained by epage as part of the
rust-cli/anstyle workspace behind `clap`) — it has real Windows probes, not just env sniffing.
And per D7, build the palette from indexed colours so a wrong answer costs one tint.

**X10 — Light vs dark background detection is viable on Windows Terminal, and only there.**
I was wrong in my first draft to write this off. Windows Terminal answers **OSC 10/11** background
queries as of **1.22** (microsoft/terminal #3718, closed 2024-08-21), and
**`terminal-colorsaurus` 1.0.3** (2025-12-28) documents Windows support "starting with Windows
Terminal v1.22", does the perceived-lightness maths, and skips querying on `TERM=dumb`. Use it for
`theme = "auto"`. Do **not** use `termbg` 0.6.2 — its README lists Windows Terminal under
*unsupported*, and it has not been updated since 2025-04.
Three caveats to plan for: (i) **legacy conhost has no OSC 11 query** — fall back to dark;
(ii) **MSYS2 / Cygwin / Git Bash sit between you and the terminal and break the query**, which is a
live report on #3718 and matters on a dev machine like this one; (iii) **response leakage is a
current bug class** — microsoft/terminal #19904 (closed 2026-03-05) and #18714 (open since
2025-03-24) describe the OSC 11 reply landing in the input buffer and visibly corrupting a prompt.
So: short timeout, raw mode, and a dark fallback on any failure. Never block startup on it.

**X11 — Terminal reset and mode loss.** Nebula re-asserts mouse/paste/focus modes on a 2-second
timer because iTerm2's ⌘R silently drops them. That is a macOS workaround — **do not port the
timer.** Do port the resize recovery: on `Event::Resize`, re-enter the alternate screen, re-assert
modes, and **force a full repaint** rather than letting ratatui diff against a frame the host no
longer shows. Nebula's trick for the repaint is worth stealing verbatim: call `terminal.resize()`
with the size you already have, because `Terminal::clear()` opens with a cursor-position query
(`CSI 6n`) and blocks up to two seconds for a reply a pty-under-test or a recorder never sends.

**X12 — ConPTY resize is lossy and expensive.** Unlike a unix PTY, ConPTY reflows its buffer on
resize and can drop content, and each resize costs real work. Debounce the outbound resize (D3).
Mostly Layer 1's problem, but it surfaces here as pane flicker during a window drag, so we own the
debounce.

**X13 — Console write throughput.** Windows console writes are slower than unix. Wrap stdout in a
`BufWriter` with a large capacity (nebula uses 64KB) so a full-frame redraw is a few syscalls rather
than one per line, and keep the frame pacer. Without this a streaming PTY visibly lags on Windows
where it would not on macOS.

**X14 — Paths.** `C:\Users\Josh\Desktop\Workflow` is long and backslashed. Tree row truncation must
be path-aware (elide the middle, keep the last segment) rather than right-truncating, or every row
reads `C:\Users\Josh\Deskt…`. Consider displaying `~\` for the home prefix.

**X15 — Line endings.** The repo already pins LF via `.gitattributes`. Keep source at LF; raw-mode
Enter may arrive as `\r` — handle it in `KeyChord` normalisation, not at the byte layer.

**X16 — crossterm's own release cadence is a risk.** 0.29.0 is from 2025-04-05, ~18 months old, with
170 open issues and 76 open PRs. Master carries breaking changes (edition 2024, MSRV 1.85,
`IsTty` removed) under an `# Unreleased` heading with no milestone I could find. We are depending on
a crate whose next release is unscheduled and will be breaking. The backend adapter (D1) is the
mitigation.

---

## What nebula does here that we should consider NOT doing

Nebula's TUI crate is ~17,500 production lines across 45 modules. By my count roughly **13,000 of
those are not the idea** — they are a product built around the idea.

**Core, keep:** the tree with rolled-up status; the embedded pane; attach/detach; scrollback and the
three-way wheel policy; a keymap with a generated help screen; a fuzzy jump palette; theme roles;
frame pacing; resize-from-measured-rect; headless `TestBackend` tests.

**Accretion, skip — with line counts so the scale is clear:**

| Feature | Modules | ~Lines |
|---|---|---|
| Pull requests: preview, cache, comments, open-PR lists and background sweeps, PR rows | `pull_request` `pr_cache` `pr_preview` `pr_row` | ~2,860 |
| GitHub issues modal | `issues` | ~2,870 |
| Branch switcher | `branch_switch` | ~3,330 |
| Agent presets + preset editor | `agent_presets` `preset_overlays` | ~2,090 |
| Markdown renderer + syntax highlighter | `markdown` `syntax` | ~2,320 |
| Diff tree + git diff viewer | `diff_tree` `git_diff` | ~1,260 |
| File finder, grep, tree browser, file tabs, fuzzy | 5 modules | ~2,180 |
| Embedded vim modal | `vim_term` | ~290 |
| Workspaces (a fourth tier above projects) | in `app`/`ui` | ~600 |
| ssh hosts picker, update check, metrics modal, splash | 4 modules | ~880 |

Beyond the feature list, these **structural habits** are the ones that actually hurt, and are worth
refusing independently of which features we build:

- **`draw(f, app: &mut App)`.** The draw mutates. Root cause of the 8,000-line `ui.rs`, and it is
  one line of signature.
- **Parallel mega-matches over an enum.** `ui::draw_overlay` (1,870 lines, 17 arms) and
  `overlay_close::overlay_area` (17 arms) must both be edited for every new modal. A trait makes
  both disappear.
- **Inline tests beside the loop.** 34,600 of `event_loop.rs`'s 35,398 lines.
- **Animation timers on an idle app.** The splash animation, the status-name "sweep" shimmer and the
  `"23m ago"` label refresh are each a `tokio::select!` arm forcing a repaint with nothing to show.
  The sweep alone needs a "the tick after the last tick must still fire" special case or a row is
  stranded mid-gradient. Decoration with real complexity.
- **Optimistic UI with rollback.** `optimistic.rs` (~15KB) plus `WorktreeRollback` maintains a second
  source of truth so a create/delete looks instant and can be undone on error. Show a pending state
  instead.
- **Five independent debounce timers.** attach, prewarm, issues-prefetch, keep-warm, PR-detail — each
  with its own `Instant`, select arm and tuned constant. If we need this at all, one generic
  deferred-action mechanism.
- **Splitter drag, persisted panel widths, OSC 22 pointer shapes, focus tints, ten theme presets, a
  key-combo HUD.** Each small; together a thousand lines of chrome.
- **`ui_state` persisted through the daemon.** Client state belongs in a client config file.

---

## Open questions for Josh

1. ~~**Single indented tree, or side-by-side columns?**~~ **Answered: the single indented tree**,
   and built at M3.1. One cursor, better narrow, rollup reads adjacently. Josh's answer 4 added the
   part the original question missed: the tree is *ragged*, because a project may run its sessions
   in its own working directory with no worktree level at all.

2. **Does the terminal emulator run in the TUI process or in the daemon?** Client-side (Layer 2 ships
   bytes + seq) is simpler and proven; daemon-side (Layer 2 ships screen diffs) is better over ssh
   and with several attached clients. **Changes the Layer 2 protocol. Needed before M3.5**, and it is
   really a joint call with the Layer 1 and Layer 2 owners.

3. ~~**Is the mouse a requirement or a nicety?** If a nicety, skipping capture removes a whole risk
   class on Windows — including "I can no longer select text in my terminal", which is the complaint
   you would hit first. If a requirement, wheel-scrolling the pane is the part worth having, and it
   lands in M3.6.~~ **Answered: wanted, on by default**, as Josh approved in M3.6's Gate 1, with
   `WORKFLOW_MOUSE=off` for anyone who would rather keep the terminal's own selection. Nothing
   needs the mouse; every mouse action has a key.

4. **Is the VS Code integrated terminal a target, or only Windows Terminal?** This session is running
   in VS Code (`TERM_PROGRAM=vscode`, no `WT_SESSION`). It is xterm.js: no kitty protocol, different
   mouse handling, different font metrics. If it is a target it constrains the keymap further and
   adds a third terminal to every test pass.

5. ~~**Is typing into an agent modal (a lock you enter and leave), or is the focused pane always
   live?**~~ **Answered: modal**, as Josh approved in M3.4's Gate 1, and built at M3.4. Enter on a
   session locks, Ctrl+Q unlocks, and bare letters stay free for the UI's verbs.

6. **Rebindable keys at v1, or a fixed keymap?** Nebula's rebinding machinery is ~1,530 lines plus a
   settings UI plus a "will your terminal actually deliver this chord" warning system. A fixed map
   with a generated help screen is ~150 lines and grows into the former later without rework, as long
   as `update` only ever sees `Action`.

7. **Is "workspaces" — a tier *above* projects — in scope?** Nebula has it: a fourth level, a top
   bar, per-instance scoping and a switcher. I have assumed **no**.

8. **How much does paste into an agent matter to you?** If pasting multi-line prompts into Claude
   Code is a daily gesture, the crossterm Windows bracketed-paste gap (X4) is a first-class problem
   and may justify switching the backend to `termina` early rather than shipping a heuristic
   coalescer. If you mostly type, the coalescer is fine and we stay on the mature crate.
   **Answered: it matters** — Josh chose termina at M3.4 on the probe's evidence, and the
   coalescer was deleted.
