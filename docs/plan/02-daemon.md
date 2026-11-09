# Layer 2 — Daemon & State

## What this layer is responsible for

A single long-lived background process that owns every running session, the
entity tree (projects → worktrees → sessions), and the only persistent state on
disk. It accepts connections from short-lived clients (the TUI, one-shot CLI
verbs, agent callbacks), hands each a snapshot plus a live delta stream, and
relays PTY bytes both ways. It does not emulate a terminal, does not draw, and
knows nothing about which agent CLI it is running.

---

## Key decisions

### D1 — IPC transport

The single biggest divergence from nebula. Nebula binds a unix socket in a
`0700` runtime dir (`/tmp/nebula-<uid>/daemon.sock`) and treats directory mode
as the entire auth boundary — `nebula-core/src/paths.rs` calls `geteuid()` via a
raw `extern "C"` block. None of that exists on Windows.

| Option | Windows | Unix | Security | Cost |
|---|---|---|---|---|
| A. Named pipe + UDS on tokio, cfg-split | `tokio::net::windows::named_pipe` | `tokio::net::UnixListener` | DACL via `unsafe` FFI / dir mode | two accept loops, ~150 lines |
| B. `interprocess` 2.4.4 local sockets | wraps named pipes | wraps tokio's UDS | **safe SDDL path, best-in-class** | one API, one passive-maintenance dep |
| C. Loopback TCP + token file | same code | same code | token only; port open to every local process | one code path, weakest boundary |
| D. AF_UNIX on Windows 10+ | exists in Winsock, **not in tokio, never will be** | native | file mode | needs a hand-rolled async socket |

**RECOMMENDATION: named pipe on Windows, unix domain socket on unix, behind one
two-variant seam — built on tokio's own primitives (A), with `interprocess` (B)
a live and respectable alternative. This one is close; see below.**

```rust
// transport.rs — the entire cross-platform surface
pub async fn bind() -> Result<Listener>;              // also the single-instance lock
pub async fn connect() -> Result<Stream>;             // Stream: AsyncRead + AsyncWrite + Unpin
```

Everything above this line — framing, protocol, registry — is platform-blind.

Reasoning:

- **It is the OS's own local-IPC primitive on each side.** Both give a
  kernel-enforced boundary with no secret on disk, no port to scan, no
  connect-before-the-token-is-written race.
- **Loopback TCP (C) is genuinely weaker, and the token file is costlier than
  it looks.** Any local process can `connect()` to `127.0.0.1:<port>` — the only
  documented Windows loopback restriction is for UWP/AppContainer, not ordinary
  Win32 processes. So the token *is* the boundary. Three problems:
  - **Rust's std cannot set a Windows file ACL.** `OpenOptionsExt` has no
    `lpSecurityAttributes`, and `fs::Permissions` on Windows is the read-only
    attribute alone — the std docs themselves say the user can change that flag.
    Making "0600" mean something on Windows is ~100–150 lines of `advapi32`
    calls (Jupyter's `secure_write` is the reference implementation, and
    jupyter-core still shipped CVE-2025-30167 on an adjacent path).
  - **Peer PID can't rescue it.** On Windows it's a `GetExtendedTcpTable` scan;
    on Linux `SO_PEERCRED` is AF_UNIX-only and the `/proc` route is gated by
    `PTRACE_MODE_READ_FSCREDS` — it fails for precisely the peers you'd care
    about; on macOS it's an O(processes × fds) `libproc` scan. Non-atomic
    everywhere; usable as telemetry, not authorization.
  - Even done perfectly, a `%LOCALAPPDATA%` token stops peer standard users but
    not Administrators, not SYSTEM, and **not another process running as you** —
    which is the threat that actually matters on a single-user desktop.

  A named pipe with an explicit DACL needs no secret at all.
- **`interprocess` (B) vs tokio (A) is genuinely close, and the case for
  `interprocess` is stronger than it first looks.** It is the *only* maintained
  crate that sets a named-pipe DACL **without `unsafe`**:
  `os::windows::security_descriptor::SecurityDescriptor::deserialize(sddl)` →
  `os::windows::local_socket::ListenerOptionsExt::security_descriptor()` →
  `create_tokio()`. It also uniquely exposes `client_process_id()` and
  `impersonate_client()`. Tokio's only creation-time route is
  `unsafe create_with_security_attributes_raw()` plus your own
  `ConvertStringSecurityDescriptorToSecurityDescriptorW` and `LocalFree`.

  What tips it to tokio anyway:
  - **The "one uniform API" benefit is mostly illusory.** `Stream`/`Listener`
    are `#[cfg]`-gated enums with one variant per platform, and access control
    is two *different* sealed extension traits. You branch for exactly the
    things that matter.
  - **It buys nothing on the unix half.** `interprocess` dropped its own UDS in
    2.0.0 and wraps tokio's; and its `mode()` is unsupported on **macOS**
    (the racy umask fallback was removed in 2.3.0), so we're restricting the
    parent directory ourselves regardless.
  - **Bus factor and the specific feature.** Single maintainer, a "passive"
    maintenance badge, an 11-month gap through 2025, and open issue **#95 is a
    failing test on the security-descriptor path itself** (Apr 2026) — the one
    feature we'd be adopting it for.
  - Tokio is already a dependency and is first-party maintained (1.53.1).

  **The decision is deferrable**, which is the real reason not to agonize: the
  DACL work lands at M2.6, not M2.1 — **in the event it landed at M3.5, and the question was
  closed at M2.6 with the code in front of us: tokio's own primitives, no helper crate** — and
  tokio's `create_with_security_attributes_raw`
  accepts a `SECURITY_ATTRIBUTES` that `interprocess`'s
  `AsSecurityDescriptorExt::write_to_security_attributes_ptr` can fill. So we can
  even take `interprocess` as a *SDDL-construction helper only*, keeping tokio's
  transport, if writing ~40 lines of FFI looks worse at the time. Decide at M2.6
  with the code in front of you.
- **AF_UNIX-on-Windows (D) is a dead end — verified, not assumed.** tokio issue
  **#2201** has been open since Jan 2020 with a maintainer saying "We don't
  currently have any plans to work on this feature"; mio PR **#1667** was closed
  unmerged (Dec 2023); rust std PR **#147335** was closed unmerged (Nov 2025).
  `uds_windows` 1.2.1 is maintained but **blocking-only, no tokio integration**,
  and Azure's `tokio-uds-windows` was never published and is archived. Do not
  plan around this.

Three specifics that must land with this, or it is not actually done:

1. **The pipe needs an explicit restrictive DACL — this is not optional.**
   Verified against Microsoft's *Named Pipe Security and Access Rights*: with a
   NULL security descriptor, the default ACLs "grant full control to the
   LocalSystem account, administrators, and the creator owner. They also grant
   **read access to members of the Everyone group and the anonymous account**."
   Read access to Everyone means any local process can read the pipe — which on
   our protocol is every byte of every agent's terminal output. Write denial for
   a different standard user *follows* from the access-rights table but is
   nowhere stated outright, so treat "they can read" as fact and "they cannot
   drive your agents" as inference.

   So: build a `SECURITY_ATTRIBUTES` from an SDDL string granting the creating
   user's SID (better, the **logon SID** — MS explicitly recommends it "to
   prevent remote users or users on a different terminal services session from
   accessing a named pipe") and `SYSTEM`, and nothing else, and pass it to
   `ServerOptions::create_with_security_attributes_raw()`. Also
   `reject_remote_clients(true)`.

   One trap in the same doc: `FILE_GENERIC_WRITE` on a pipe implies
   `FILE_CREATE_PIPE_INSTANCE` (it shares a bit with `FILE_APPEND_DATA`), so
   granting a client "write" also lets it create instances of our pipe name and
   impersonate the daemon. MS's own advice is to grant individual rights rather
   than `FILE_GENERIC_WRITE`. Do that.

   Note Mandatory Integrity Control does **not** save us: the default
   `NO_WRITE_UP` label blocks a low-integrity *write*, but reads are unaffected.

   Budget half a day and a `windows-sys` dependency (feature
   `Win32_Security_Authorization` for the SDDL converter; the descriptor it
   returns is self-relative and must be `LocalFree`d). tokio depends on
   `windows-sys` but does not re-export it, so this is our own dep.

2. **The pipe name is machine-global.** `\\.\pipe\workflow` is one namespace for
   the whole machine — two users cannot both have it, and a test run collides
   with the real daemon. Name it
   `\\.\pipe\workflow-<sha256(user_sid + instance_key)[..16]>`, where
   `instance_key` comes from `WORKFLOW_INSTANCE` (empty by default) so tests and
   parallel instances get their own. Unix gets the same discriminator as a
   subdirectory name. (Pipe names are case-*in*sensitive; Windows mutex names
   are case-sensitive — one more reason not to use a mutex for this.)

   **And the unix side has its own version of this problem, which I'd missed:**
   an *abstract-namespace* socket on Linux has no permissions at all
   (`unix(7)`: "Socket permissions have no meaning for abstract sockets"), so
   any process in the network namespace can connect. Use a **filesystem path**
   under a 0700 per-user directory, nebula-style — never the abstract
   namespace, and never bare `/tmp`.

3. **Ordering habit, from a real CVE.** GHSA-7rrj-xr53-82p7 / CVE-2023-22466:
   calling `ServerOptions::pipe_mode()` *after* `reject_remote_clients()`
   silently reset the latter to false. Fixed long ago (we'd be on 1.53.1), but
   **set `pipe_mode` first** is a free habit. Tokio already defaults
   `reject_remote_clients` to true, which is stricter than Win32's own default.

**Cost of being wrong:** low. The seam is two functions and a type alias. If
named pipes turn out to fight us (see Cross-platform risks), falling back to
loopback TCP + token is a day, and nothing above `transport.rs` changes. That
cheapness is why the seam is drawn where it is.

### D2 — Wire protocol & framing

Nebula: `[u32 LE len][MessagePack]` via `rmp-serde`, one `ClientRequest` enum and
one `ServerEvent` enum, `MAX_FRAME_LEN = 4 MiB`, and a `PROTOCOL_VERSION` const
**currently at 40** that the daemon refuses mismatches on. The client then
prints a 40-line essay explaining which side is stale
(`nebula-tui/src/ipc.rs::version_skew_message`).

That version counter at 40 is the honest signal here: this protocol changes
constantly, and nebula never once did schema evolution — it version-gated and
forced an exact match. That is the right call when client and daemon ship in the
same binary, which ours will too.

Keep the framing (`u32 LE` length prefix + cap). It is correct and boring.

On the format:

- **MessagePack (`rmp-serde` 1.3.1)** — compact, binary-clean via `serde_bytes`.
  `to_vec` encodes structs as *positional arrays*; adding a field in the middle
  silently misparses. `to_vec_named` encodes named maps and costs nothing on the
  hot path (PTY `Output` frames are a `serde_bytes` blob plus three small
  fields). **Enum variants are encoded by NAME, not index** — verified in
  source (`serialize_unit_variant` calls `serialize_str(variant)`; the u32 index
  is discarded), and note rmp-serde's *own docs state the opposite*, which
  upstream issue #327 acknowledges as a documentation bug. That makes inserting
  and reordering protocol variants safe, which for us is the whole ballgame.
  Bonus: its deserializer accepts both map- and array-encoded structs, so the
  encoding itself can be migrated without a flag day.
- **JSON** — readable without tools, but has no byte-string type: `serde_json`
  renders a `serde_bytes` payload as a JSON *array of integers*, so PTY output —
  the highest-volume message in the system — inflates roughly 4×. Fine as a
  debug mode, not viable as the only format.
- **postcard** — smallest and fastest, and exactly wrong here. Its own spec says
  users "are expected to have a mutual understanding of the encoded data" and
  that "backwards/forwards compatibility between revisions of a postcard schema
  are considered outside of the scope". Variants are a varint index; field names
  aren't on the wire. Reorder a variant during a refactor and you get silent
  data corruption, not an error.
- **bincode — disqualified outright.** `RUSTSEC-2025-0141`: unmaintained as of
  Jan 2026, **no patched version**, after the team halted work. Don't.
- **CBOR (`ciborium`)** — encoding-wise equivalent to `rmp-serde`-named, but
  **dormant**: no release since 0.2.2 in Jan 2024, and the last commits are
  dependabot/CI only. It's also the slowest and largest of the binary options.
  No reason to prefer it.

**RECOMMENDATION: MessagePack via `rmp-serde` 1.3.1, named-field encoding
(`to_vec_named` / `with_struct_map`), length-prefixed, with `WORKFLOW_WIRE=json`
flipping both ends to `serde_json` for debugging.** Both are serde formats, so
one message enum serves both and the switch is a `match` in two functions.
`#[serde(default)]` on every added field, `#[serde(alias)]` for renames.

One thing that does **not** work, worth knowing before someone tries it:
`#[serde(other)]` — the catch-all `Unknown` variant — is only allowed on
internally- or adjacently-tagged enums, and serde's default (what rmp-serde,
CBOR and JSON all emit) is externally tagged. So an unknown request variant is
a hard decode error, not a graceful skip. That is one more reason the version
handshake below carries the weight rather than the codec.

**And: make the protocol version a build fingerprint, not a hand-bumped const.**
Nebula's `PROTOCOL_VERSION = 40` means someone remembered to bump it forty
times, and the failure mode when they didn't is a silent misparse. We already
need nebula's `buildstamp` idea (it hashes `current_exe` at startup) for
"is the running daemon on my new build". Merge the two: the handshake exchanges
the client's own binary fingerprint, and any mismatch means *rebuilt*. During
development that is exactly the semantics you want — `cargo build` then
`wf` → the client kills the stale daemon and respawns from its own exe, no
prompt, no essay. Add a hand-managed version const later, if and when there are
releases where a running daemon should survive a client upgrade.

**Cost of being wrong:** near zero for the format (one `codec.rs`). The
fingerprint-as-version decision has a real cost if we ever want a daemon to
outlive a client upgrade — it forces a restart on every rebuild, which kills
live sessions. That is *correct* while iterating and *wrong* once there are
users. Revisit at first release, not before.

### D3 — Persistence

Two datasets with opposite shapes:

- **Metadata** — projects, worktrees, session rows, names, status, resume ids,
  sort order. Small (hundreds of rows), relational, queried, schema churns
  constantly, one writer.
- **Scrollback** — a per-session byte ring. Large, binary, append-only, never
  queried, replayed whole.

**Finding: nebula does not persist scrollback at all.** `pty/ring.rs` is a
1 MiB in-memory `VecDeque` per session; on daemon restart every pane is blank
and `store.sweep_disconnected()` marks live agents `disconnected`. So the "big
binary blobs" problem is one nebula chose not to have.

**RECOMMENDATION (scrollback): do the same — keep it in memory only, in Layer 1,
and do not persist it in v1.** The daemon restarting is a rare, already-visible
event (it takes the PTYs with it). If it later matters, persist each ring to its
own capped file `sessions/<id>.scroll` — never into a database, which buys
nothing for an append-only byte stream and costs page churn.

**RECOMMENDATION (metadata): a single JSON document, rewritten atomically,
behind a `Store` trait.** Not SQLite in v1.

| | JSON doc | `rusqlite` 0.40.2 + bundled | `redb` 4.3.0 |
|---|---|---|---|
| Native build | none | compiles SQLite 3.53.2 via `cc` | none, pure Rust |
| Migrations | `#[serde(default)]` + a `version` field | real, and real work | hand-rolled |
| Debuggable | `cat` it, edit it | needs a client | opaque |
| Scales to | ~10k rows comfortably | millions | millions |
| Health (2026-09) | n/a | 167 open issues, MSVC+GNU in CI | **4 open issues**, commits today |

`sled` and `fjall` are both out. sled has had **no stable release in five
years**, 1.0 never shipped, and its own README says "if reliability is your
primary constraint, use SQLite. sled is beta" and warns the on-disk format will
still change. fjall states outright that "a single database may not be loaded in
parallel from separate processes" and makes no Windows support claim at all.

One argument I want to explicitly *not* make: rusqlite's C build is not a real
obstacle. Its README calls `bundled` "a good option for cases where linking to
SQLite is complicated, such as Windows", and if we take the `x86_64-pc-windows-
msvc` Rust host (M2.0) we already have the MSVC toolchain the `cc` crate needs.
It adds build time, not a new prerequisite. The case against SQLite here is
entirely about schema churn, not portability.

The argument is nebula's own store: **2,214 lines and 27 migrations** —
including migration 5 and 6 adding a `pinned` column for a feature removed
2026-08-28 and left in place "rather than costing a table rebuild", and
migrations 8/10/15/21 creating, rescoping, renaming and then dropping a notes
feature. That entire archaeology exists to manage a dataset that fits in a 50 KB
file with one writer. Given an explicit brief that features will be *removed* as
we go, paying SQLite's migration tax on a schema that is going to shrink is the
wrong trade.

Shape:

```rust
trait Store {
    fn load(&self) -> Result<Tree>;
    fn commit(&self, tree: &Tree) -> Result<()>;   // debounced, coalesced
}
```

`Tree` is one serde struct holding `Vec<Project>`, `Vec<Worktree>`,
`Vec<Session>` plus a `schema_version: u32`. The daemon holds it in memory (it
already must), marks dirty on mutation, and flushes at most every ~250 ms and
unconditionally on shutdown — so a burst of status flips is one write, not
thirty. Write via tmp-file + `fs::rename` (which replaces on Windows too), with
a short retry on `ACCESS_DENIED` for the antivirus/indexer case, and keep one
`.bak` generation.

**Cost of being wrong:** moderate but bounded and *signposted*. Trigger to move:
session rows past a few thousand, or a second writer process, or flush latency
showing up. **The upgrade target is `redb` 4.3.0, not SQLite** — it is the
healthiest of the four (4 open issues, commits the day I checked), pure Rust
with no build script, a stable-and-versioned file format, `windows-latest` in
CI, and file locking through std's `File::try_lock` → `LockFileEx` on Windows /
`flock` on unix. Reach for SQLite only if we actually want SQL. Either move is
about a day behind the `Store` trait, and by then the schema will have stopped
moving — the best time to adopt real migrations, not the worst.

(A side benefit if we ever take redb: opening an already-open database returns
`DatabaseError::DatabaseAlreadyOpen`, which is a second, independent
single-instance signal.)

### D4 — Daemon lifecycle

- **Start**: auto-spawn on first client connect. Keep nebula's shape
  (`tui/src/ipc.rs::connect_or_spawn`): try connect → spawn `current_exe()
  daemon` detached → poll-connect with a deadline → handshake. Add the
  fingerprint check from D2: a *live but stale* daemon gets a `Shutdown` and is
  respawned rather than producing an error.
- **Detached spawn**: unix `pre_exec(setsid)`; Windows `creation_flags`. Two
  ~15-line cfg blocks, plus `Stdio::null()` on all three streams. Note nebula's
  comment on *why* `setsid` and not just a new process group — the daemon shells
  out to the user's interactive shell, which will grab the foreground process
  group and SIGTTIN-stop the TUI mid-frame. That reasoning is unix-only but the
  lesson generalizes: the daemon must own no console.

  On the Windows flags, **the usual cargo-cult is wrong**. `DETACHED_PROCESS`
  alone does both jobs: a process created with it is not attached to a console,
  so there is no window, *and* `CTRL_CLOSE_EVENT` goes only to "all processes
  attached to a console", so it survives the terminal closing. `CREATE_NO_WINDOW`
  is documented as **ignored** when combined with `DETACHED_PROCESS` — don't add
  it. Use:
  `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`,
  where the breakaway flag is passed **optimistically with a retry without it**:
  it only works if the enclosing job set `JOB_OBJECT_LIMIT_BREAKAWAY_OK`, and it
  is a no-op if we're in no job at all. It guards against a parent terminal that
  put us in a kill-on-close job — plausible for Windows Terminal or VS Code, but
  genuinely undocumented either way, so test it with `IsProcessInJob` rather
  than assuming. `CommandExt::creation_flags` has been stable since Rust 1.16.
  There is **no usable cross-platform detach crate** — `daemonize` and friends
  are all unix-only; write the ~30 lines.
- **Single instance**: **the listener is the lock**, and on Windows this is
  strictly better than anything unix offers. `first_pipe_instance(true)` →
  `FILE_FLAG_FIRST_PIPE_INSTANCE`; a second create fails with
  `ERROR_ACCESS_DENIED` (tokio surfaces `ErrorKind::PermissionDenied`). Crucially
  it is **self-cleaning**: MS states a pipe instance "is always deleted when the
  last handle to the instance … is closed", including when the owning process
  ends. **No stale artifact, ever** — unlike a unix pathname socket, which
  `unix(7)` says "must be deleted by the caller", forcing the
  try-connect-then-unlink dance that is folklore rather than a documented
  pattern.

  Three mechanics: the flag goes on the *first* `create()` only; the accept loop
  must always keep one idle instance open or the exclusion lapses momentarily
  (the same discipline the accept loop already needs); and
  `ERROR_ACCESS_DENIED` is **overloaded** — it also covers a mismatched pipe
  type and genuine ACL denials — so treat it as "probably an incumbent", then
  *connect* to confirm, which is the path we wanted anyway.

  On unix, keep nebula's `flock`'d lockfile beside the socket (flock attaches to
  the open file description and releases on process death). One function,
  `acquire_singleton()`, two impls. **Do not reach for a lock crate**:
  `single-instance` is stale (2021), `named-lock` forces a `Global\` prefix
  which is wrong for a per-user daemon, and none of them gives you the
  pipe-as-lock. Also skip the named-mutex approach — MS's own warning is that
  "a malicious user can create this mutex before you do and prevent your
  application from starting".
- **Stop**: an explicit `Shutdown` request is the main path (a detached daemon
  never sees Ctrl-C anyway). Also handle SIGTERM/SIGINT on unix and
  `tokio::signal::windows::ctrl_close` / `ctrl_shutdown` on Windows, both just
  cancelling the same `CancellationToken`.
- **Paths**: `directories::ProjectDirs` as nebula does, with corrections — use
  `data_local_dir()`, because `data_dir()` on Windows is `%APPDATA%`
  (**Roaming**, i.e. a domain profile syncs our database and pipe state across
  machines) while `data_local_dir()` is `%LOCALAPPDATA%`; and `state_dir()` /
  `runtime_dir()` return `None` on both Windows **and** macOS, so logs need an
  explicit fallback. On macOS note `config_dir() == data_dir()` — don't rely on
  them differing.

  Two caveats on the crate itself. Its **GitHub repo is archived**; development
  moved to Codeberg, and 6.0.0 (Jan 2025) is ~20 months old — alive but more
  "finished" than active. And it transplants an XDG-ism onto Windows: you get
  `%LOCALAPPDATA%\<Org>\<App>\data`, where a native Windows app would use
  `%LOCALAPPDATA%\<Org>\<App>` directly. If that bothers you, `etcetera` 0.11
  gives the native layout and lets you pick the convention explicitly; `dirs`
  7.0.0 (Sept 2026) is the healthier low-level option if we want to join our own
  app folder. Any of the three is ~20 lines behind a `paths.rs`; I'd start with
  `directories` and not think about it again.

  Finally: nebula's `env::home_dir()` reads `$HOME` only and is simply broken on
  Windows. Use `ProjectDirs` / `UserDirs` throughout and never read `$HOME`
  directly. Keep `WORKFLOW_DATA_DIR` / `WORKFLOW_INSTANCE` overrides from day
  one — they are what makes e2e tests possible.
- **Boot sweep**: rows persisted as `alive` had their processes die with the
  last daemon. Correct them on load. (Nebula's `sweep_disconnected`; cheap and
  non-negotiable.)

**Cost of being wrong:** low for everything except the listener-as-lock choice.
If `first_pipe_instance` proves awkward against the continuous-instance accept
loop, fall back to a lockfile on both platforms — a Windows lockfile is a file
opened with no `FILE_SHARE_*` flags, which is exclusive and released by the OS
on process death, so it is actually sounder than a unix pidfile. Half a day
either way. **Verify this interaction empirically at M2.1**; it is the one
lifecycle detail I am least sure of from documentation alone.

### D5 — Git discovery

Nebula shells out: `git.rs` is 1,230 lines and every single operation is
`Command::new("git").arg("-C").arg(repo).args(args)`.

**RECOMMENDATION: shell out to `git`, same as nebula.**

- **`gix` 0.87.1 can list worktrees but cannot create them.** Confirmed four
  ways: `crate-status.md` has worktrees → "create, move, remove, and repair"
  **unchecked**; issue #2596 asking for it was closed with no comment; PR #2601
  (`add_worktree`) was closed unmerged in June 2026; and PR #2977 "worktree
  mutations", by the maintainer himself, is **open WIP with `[ ] create`
  unticked** as of 2026-09-16. The maintainer's own guidance is that `Worktree`
  "lacks mutation capabilities and doesn't support creating official worktrees
  like `git worktree add`". (Trap for later: the `worktree-mutation` feature
  flag does *not* mean this — it means mutating the files inside a worktree.)
- **`git2` 0.21.0 *can* — I was wrong to imply otherwise.** It wraps
  `git_worktree_add` as `Repository::worktree(name, path, opts)`, with
  `find_worktree`, `prune`, `lock`/`unlock`. Full CRUD. So the case against
  `git2` is not capability, it is cost: `libgit2-sys` compiles libgit2 through
  `cc` (needs MSVC `cl.exe`) and `libz-sys` is an unconditional C dependency —
  a C build, on all platforms, to get a verb we can have from a subprocess we
  already require. Also note 0.21.0 **removed `ssh`/`https` from default
  features**, which is the kind of churn we don't need.
- Shelling out inherits the user's git config, credential helper, hooks,
  `safe.directory`, and SSH agent for free. A library re-implements all of that
  badly. Cargo itself ships `net.git-fetch-with-cli` for exactly this reason,
  and gitoxide's maintainer says plainly that "using the `git` binary might
  still be easiest for many tasks".
- `git.exe` behaves identically on Windows (git 2.53 is already installed on
  this machine). Paths come back with forward slashes from `git worktree list
  --porcelain`, which is a normalization detail, not a portability problem.

Cost on Windows is process-spawn latency (tens of ms, vs single-digit on unix).
Keep nebula's mitigation, which is good: an mtime probe over `.git/HEAD`,
`.git/worktrees/` and each linked checkout's `HEAD` gates the full
`git worktree list` reconcile, so the 2-second poll usually costs one `stat`
sweep and no process at all. Resolve `git` on `PATH` once at startup and fail
loudly if absent.

**Cost of being wrong:** low, and there is a clean hybrid waiting if the spawn
cost ever bites. Git access sits behind ~15 async functions; the *read* paths
(`list_worktrees`, `current_branch`, status, log) can move to `gix`
one at a time, and `gix` on Windows is now effectively pure Rust — it uses
`zlib-rs`, not `libz-sys`, and its `max-control` profile is documented as "no C
toolchain is involved". So the end state could be gix for reads, `git worktree
add` as a subprocess for creation, and no C dependency anywhere. Don't start
there; it's just good to know the door is open. (`gix` is still pre-1.0 and
says so.)

### D6 — No second listener for agent callbacks

Nebula runs **an axum HTTP server on `127.0.0.1:0` with a random 32-byte bearer
token**, stamped onto every agent PTY as `NEBULA_API_URL` / `NEBULA_API_TOKEN`,
purely so agent CLI hooks can POST status. That is a whole second IPC surface
with its own transport, its own auth, and — on Windows — its own "any local
process can reach the port" problem, solved with a token that is handed to every
child process in its environment.

**RECOMMENDATION: no HTTP server. Hooks shell out to our own CLI
(`wf _report …`), which connects over the same pipe/socket as every other
client and sends one frame.**

> **Overturned at M4.1 (2026-09-23), recorded here 2026-09-24.** Claude Code supports an `http`
> hook that POSTs the payload to a URL with headers of our choosing, which was verified live. That
> deletes the script on disk, the shell, the quoting and the `.ps1`/`.sh` fork — nebula's installer
> is a thousand lines and ours is one file — at the price of the loopback port this recommendation
> was written to avoid. The port is bound to loopback with a bearer token per agent, which is the
> protection D6 actually wanted. The cost-of-being-wrong paragraph below is therefore moot, and is
> struck in the appendix. Nebula already does exactly this for `nebula
rename`, `nebula worktree`, `nebula spawn` and `nebula open` — it just didn't
generalize it and kept axum for the status path.

This deletes axum, the token, the port, `subtle`, and one whole class of
cross-platform security question.

**Cost of being wrong:** a process spawn per hook event (~20–40 ms on Windows vs
~2 ms for an HTTP POST from an already-running node process). Claude fires
several hooks per turn, so this is single-digit milliseconds of agent latency
per turn — but it is the one number in this document I would actually measure at
M2.6 rather than assume. If it hurts, the fallback is a persistent connection
from a tiny helper, not resurrecting HTTP.

---

## Milestones

Layer-1 dependency is noted per milestone. M2.1–M2.4 need **nothing** from
Layer 1 — the daemon is useful and demonstrable before a single PTY exists.
(`wf` below is a placeholder binary name.)

**M2.0 — Toolchain & workspace** *(small; blocking everything)*
Rust is **not installed on this machine** and there is no MSVC compiler
(`C:\Program Files\Microsoft Visual Studio\2022` exists but is empty).
Install rustup with the `x86_64-pc-windows-msvc` host plus VS Build Tools —
that is what `windows-latest` CI runners use, and matching them is worth the
install. Cargo workspace with `wf-core` (protocol, ids, paths), `wf-daemon`,
`wf` (CLI). CI matrix `windows-latest` + `ubuntu-latest` from commit one —
cross-platform claims that aren't tested on both are fiction.
*Works at the end:* `cargo test` green on Windows and Linux in CI.

**M2.1 — Transport + handshake + auto-spawn.** ✔ **DONE 2026-09-23** *(the transport half was
built at M3.5; the rest here)*
`transport.rs` (D1), framing + codec (D2), single-instance via the listener
(D4 — on unix, via the `flock`'d file beside the socket that D4 asked for, since M0's first CI
run on Linux found what the connect-to-probe shortcut cost), detached spawn, fingerprint
handshake, `Shutdown`.

**Works, as built:** `cargo start` on its own. No daemon answering is no longer a sentence in the
pane telling you what to type in another terminal — the app starts one beside itself, detached,
with its output in `<data>/<instance>/daemon.log`. `cargo build` and then `cargo start` replaces
the daemon still running the old code by itself, saying so in the pane for the second it takes
rather than asking you to do anything about it. `tests/launch.rs` drives the real binary end to
end: spawn it, wait for the socket, handshake, check the pid it greets with is the one we started,
stop it again.

Decisions made while building:

- **`DETACHED_PROCESS` alone on Windows**, as the overview's findings said: it gives both no window
  and survives-the-terminal-closing, and the usual `CREATE_NO_WINDOW` beside it is documented as
  ignored. On unix, a process group of its own, so the terminal's Ctrl+C reaches the app and not
  the daemon.
- **The daemon is looked for beside the app's own binary, not on `PATH`.** `cargo build` puts both
  in one directory, and picking up a different build of the daemon from somewhere else is exactly
  the mismatch the handshake exists to catch. `WORKFLOW_DAEMON` overrides it.
- **One start per three seconds at most.** A daemon that starts and immediately exits — a socket
  it cannot take, a directory that has gone — would otherwise be started again on every retry,
  which is not a fix and is a fork bomb with a timer.
- **A stale daemon is replaced once.** Twice means the binary on disk is the wrong one, and the app
  says so rather than restarting for ever.
- **`Shutdown` is answered before the handshake as well as after.** The client that most needs to
  send it is the one the daemon has just refused as incompatible, and a unit variant named on the
  wire (D2) survives a wire that has moved on around it.
- **Stopping the daemon takes the app with it.** Not politeness: the app starts one whenever
  nothing answers, so an app that stayed would start another within the second. The request is
  written by the binary on its way out rather than handed to the link task, which is not guaranteed
  another turn before the process goes.

*Not done:* nothing has watched a detached daemon survive its terminal closing on Linux — the
process-group call is one line and is the documented way, but this machine is Windows.

*~~And a request made while the link is down is still dropped rather than queued~~* — **fixed
2026-09-24 (T7).** The case this entry named turned out to be the sharp one, and it was not really
"while the link is down" at all: a "forget this project" confirmed a few milliseconds before a
reconnect finished was thrown away **as stale although the connection was already back**, because
the client emptied its pending requests on completing the handshake. The dialog closed, the project
stayed, and nothing said a word.

Deliberate actions are now held across a reconnect and sent when the link returns, ahead of
whatever the app asks for on hearing that it is up. Keys, resizes, attaches and scrollback are
still dropped — M3.5's rule was right about those. Two decisions worth keeping:

- **The classification is on the wire type and the match is exhaustive**, so a message added to the
  protocol does not compile until somebody has decided which it is. That is the only mechanism that
  stops the next message being silently discarded the way this one was; a rule written in a plan
  document plainly did not.
- **Held for seconds, then the person is told.** Five, which is six or seven attempts at the retry.
  Long enough for the two things this is for — a daemon being replaced, a socket dropping under a
  reconnect already on its way — and short enough that nobody has moved on. Past it, the action is
  reported as *not done* in the same panel everything else that failed uses: an action that quietly
  lands a minute after it was given up on is its own kind of wrong, and so is one that vanishes.

*~~The log is truncated on each start~~ —* **fixed 2026-09-24 (T6).** It is appended to now. The
collision was real and the single-instance lock was never going to catch it: two apps both find
nothing answering, both pass a cool-off that is each process's own state and coordinates nothing,
and both open the file — while the lock is taken by the *daemon*, after the spawn, in a third
process. Losing that race un-truncates nothing. Two truncating handles keep independent offsets, so
one empties the file under the other and the survivor's next line lands past a hole of NULs;
appending, they interleave, and the loser's "already running on ‹name›" — the one line that explains
what just happened — survives to be read.

**The cap came with it, because truncation was the only thing that had ever bounded this file.**
Nothing else trims it and the daemon is not quiet: every kill escalation, every line an agent says.
Fixing the collision on its own would have traded a rare scramble for a slow unbounded one. A
megabyte, then one previous generation beside it, then a fresh file. **Said plainly, because the
comment could be read as more than it is:** the size is looked at when a daemon is *started*, so a
daemon that stays up for a month is still writing into one file that nothing trims — nothing here
can reach inside a running daemon's inherited handle. It is a cap on restarts, not a cap on growth.
On Windows it is softer still: a rotation while some daemon holds the file simply fails, and is
ignored on purpose, because a log we could not move aside is still a log we can write to and "no
daemon, because its output got long" would be absurd.

**M2.2 — Store + entity tree.** ✔ **DONE 2026-09-23** *(depends: M2.1)*
`Tree` / `Store` (D3), debounced atomic writes, boot sweep, `WORKFLOW_DATA_DIR`.
Entities: `Project`, `Worktree`, `Session` — **three**, not nebula's six.

**Works, as built:** `a` in the app asks for a folder and the daemon registers it; it is still
there tomorrow, with the checkouts under it and — the part that matters — with whether each
one is ours to remove. The file is `<data>/<instance>/state.json`, it is pretty-printed, and you
can fix it in an editor.

**The plan said a command-line tool would register a project.** There is no such tool in this repo
and the app is the product, so it is a key in the app instead: `a`, a folder, done. Forgetting one
and stopping the daemon are rows in the jump list rather than letters, because both are hard to
undo and a list is where a thing has to be read before it is chosen.

Decisions made while building:

- **No debounce, against D3.** That ~250ms coalescing flush was sized for nebula's store, which
  also holds every session's status and so writes on every flip of a dot. Ours changes when a
  person adds a project or a checkout appears or goes — a handful of times an hour, never in a
  burst a timer would collapse. A timer would be machinery with no load to justify it, and it would
  put the one thing that must survive a crash behind a quarter-second window.
- **Sessions are not written down, but their ids are.** Their processes do not come back (the
  overview, Josh's answer 2), so rows for them would be rows for the dead — D3's boot sweep for
  `alive` rows has nothing to sweep. The id counter is kept all the same: a client holds ids on its
  folds and its selection, and a restarted daemon handing the same one out again would move
  somebody's cursor onto a row they never chose.
- **Where the files live is twenty lines here rather than the `directories` crate.** The plan
  reached for it and then spent three paragraphs on what is wrong with it — archived repo, and
  an XDG-ism transplanted onto Windows. What it was wanted for is `%LOCALAPPDATA%` (**local**,
  never roaming, or a domain profile syncs our daemon's state between machines) and
  `~/.local/share`. `WORKFLOW_DATA_DIR` moves the lot, and everything is under one directory per
  instance, so a test instance shares no file with the everyday daemon. The per-session agent files
  moved there too, out of the temp directory.
- **A document we cannot read is moved aside, not overwritten.** It is the only record of which
  checkouts are ours to remove, and a person who hand-edited it into a syntax error should be able
  to see what they did. Same for a version we do not know: guessing risks misreading ownership,
  which is the one field with a destructive consequence.
- **Adding a project is idempotent, and the *asking* is where "already there" is answered.** A
  daemon restarted in a directory it already knows must find its project rather than grow a second
  one; a person pressing `a` on one already registered asked a different question and is told.
  Paths are canonicalised and compared with separators levelled everywhere and case folded on
  Windows only, because git answers in forward slashes, we build with backslashes, and Windows does
  not care about case while Linux very much does. A relative path is made absolute in the *app*
  before it is sent, because the daemon's own directory is wherever the app that started it was
  launched from, which may be another day's.
- **Forgetting a project touches nothing on disk, and its wording is under test.** It takes the
  row, its checkouts' rows and whatever is running in it. The action beside it in the jump list
  deletes a checkout, so "nothing on disk is touched — not the repository, not a checkout, not a
  branch" is the sentence that tells them apart, and a test fails if it goes.

*~~Not done: no `.bak` generation, and no retry on a rename that `ACCESS_DENIED`s~~* — **both done
2026-09-24 (T8).** D3 asked for them, M2.2 shipped without them, and neither had ever been
provoked. They are worth having anyway, because what a failed save loses is not the document — that
is intact — but the **delta**: the project just added, or the `ours` flag on a checkout just cut,
which is the one field with a destructive consequence.

- **The two steps a scanner can refuse get a few goes each**: placing the temporary file, and
  renaming it over the document. Five attempts, 20ms apart and rising, a fifth of a second at
  worst — short enough to spend on a thread somebody is waiting behind, long enough for a scanner
  that is going to let go to have let go. `PermissionDenied` and nothing else, because a directory
  we genuinely may not write answers the same way *every* time, so a real permission problem still
  fails with its own error, a fifth of a second later.
- **One previous generation is kept, and it is a copy rather than a move.** The brief said move; a
  move is wrong here, and the agent that built it said so: a rename leaves a moment with no
  document at all, and if the landing then failed we would have traded the live file for a copy of
  it — the opposite of the point. A failed copy is one line in the log and the save goes ahead,
  because refusing to write the delta in order to protect the previous generation loses exactly the
  thing being protected.
- **The temporary file no longer outlives a failed attempt.** Not tidiness: the leftover is the
  file the next save has to create over, and the handle a scanner that has just noticed it would be
  holding — so a failure used to make the next failure likelier.

**What the `.bak` is for, said against the thing it is easily confused with.** Moving an unreadable
document aside fires on the *read* path, for a file that would not parse or whose version we do not
know: it is forensics for something a person hand-edited. It never fires on a well-formed document
we wrote over ourselves, which is the T9 failure mode, and until now there was no generation to go
back to at all — the moment a rename landed, what was there before was gone.

*Still not done:* the write is flushed and then renamed over a temporary file beside the real one,
which replaces atomically on both platforms; the *directory* is not flushed, so a power loss in the
wrong microsecond can still lose the rename itself (not the file's contents, which is the loss that
mattered). **And a save that fails permanently is still only a line in the log** — no dirty flag,
no second attempt later, and no flush on the way out. That was held out of T8 on purpose rather
than half-built. The cheap half of it is genuinely cheap, and is worth writing down so it is not
rediscovered: `persist()` already exists, and calling it at the top of `shutdown()` — before the
sessions are torn down, while the delta is still in memory — is one line and one more attempt at a
quieter moment than the one that failed. It is not the dirty flag, and it does nothing for a daemon
that is killed rather than asked.

**~~And forgetting a project loses the ownership it was built to keep~~ — fixed 2026-09-25 (T9),
by deciding the opposite of what this entry called the honest fix.** Remembering cut checkouts past
the project that held them is the dangerous answer, and it took until somebody asked for it to be
built to see why: a record that outlives its project can only be matched back up by **path**, and
paths get reused. Forget a project, delete the folder, let something else claim that path, add the
project back — and the app believes it cut a checkout it never cut, and is willing to delete it.
That is the single failure the whole ownership design exists to prevent, so the fix that looked
honest would have traded a lost capability for a live hazard.

**So the claim is spent at the moment of forgetting instead, and nothing outlives anything.** A
project with checkouts this app cut gets a different confirmation: it says how many, says this is
the last moment they can be put away, and offers a box. Ticked, they are removed first and then the
project goes. Left alone — and it is never ticked to begin with — forget still means forget and
nothing on disk is touched. Three decisions inside that are worth keeping:

- **The wording had to change with it.** The old panel promises "nothing on disk is touched", which
  would become a lie the instant somebody ticked the box, so a project with nothing of ours keeps
  that panel byte for byte and a project with something of ours gets one that states both
  outcomes. A dialog that rewrites itself under the cursor was considered and rejected: a question
  that changes as you answer it is harder to trust than one that says what each answer does.
- **A checkout that will not go does not take the project down with it.** The reclaims run first,
  the failures are collected, the project row goes regardless — a confirmed forget is a confirmed
  forget — and the person is told which ones are still there. The message also says what that
  leaves, because the end state is the original T9 bug scoped to the stuck checkout: add the
  project again and it comes back as a row this app may not remove. Somebody would otherwise find
  that out by trying.
- **Reported trouble is trouble that is real.** Two ways the old shape could have said the opposite
  of the truth, both closed in review: a failure list earned during a slow retry could be discarded
  wholesale if a second client removed the project row first, and a checkout the sweep had already
  dropped answered "no such worktree" into a sentence that claims it is still on disk. The disk
  decides who goes in that list now.

**One thing review caught that had nothing to do with T9 and everything to do with trusting a
panel.** The confirmation could be *ticked* on a terminal too short to *draw* the box — six rows or
fewer — so the one destructive answer in the app was the only state with no visible indicator.
Fixed by refusing a tick nobody could see, and the footer that offered the key for it now agrees.
Underneath was an older bug: the panel was hard-coded to three inner lines whatever it held, so the
existing forget wording has been losing its last sentence off the bottom since the day it was
written, and so has every daemon error shown through the same panel. It measures itself now, in
cells rather than characters.

*Not done:* putting several stuck checkouts away is serial and each one costs about four seconds of
retry ladder, so a project with eight of them held open by an editor sits for half a minute before
its row goes. It is on a blocking thread and nothing on screen stalls, but nothing says "still
working" either. Related and unchanged: the daemon registers its own working directory on every
start, so forgetting the folder the app was launched from brings it back the next time a daemon is
started from there.

**M2.3 — Subscribe & delta stream** *(small; depends on M2.2)*
*Built at M3.5, over an in-memory world rather than M2.2's store. See M3.5 in 03-tui.md.*
`Subscribe` → one `Snapshot` then `EntityUpserted` / `EntityRemoved` forever, on
a `tokio::sync::broadcast` with a single per-connection writer task (nebula's
`server.rs` shape — a lone writer so PTY forwards and RPC replies never
interleave mid-frame).
*Works at the end:* two `wf watch` processes side by side; `wf add` in a third
shows up in both within a frame.

**M2.4 — Git discovery & worktree reconcile.** ✔ **DONE 2026-09-23** *(depends: M2.2; the
shell-out wrapper and create/remove came with M4.3)*
Shell-out wrapper, `list_worktrees` parsing, the mtime-gated 2 s reconcile loop,
worktree create/delete.

**Works, as built:** `git worktree add` in another window shows up in the tree within two seconds,
marked as none of our business to remove; `git worktree remove` takes the row away, and so does
deleting the directory with no git involved at all.

Decisions made while building:

- **Gated twice, not once.** The plan's mtime gate catches `git worktree add` and `remove`, which
  both write under `.git`. It does not catch `rm -rf`, where nothing tells git anything — so a
  row whose directory is missing is the second trigger, at one `stat` per row. Without both, asking
  git is a process spawn per project per two seconds forever, on a machine also running agents.
- **A checkout git lists but nobody can find is gone.** Git keeps listing a hand-deleted worktree
  until someone prunes, which can be days; the directory being absent is the more honest answer and
  the one the person who deleted it expects.
- **Never the project's own repository.** A project registered on a subdirectory — `crates/wf-tui`
  of this repo — would otherwise adopt the repository itself as a checkout under it. Found by a
  test that started showing a `main` row under `wf-tui`.
- **One lock across "change a checkout, then change its row".** Between `git worktree add` and the
  row being inserted there is a moment when git knows about a checkout that has none, and the
  reconcile would adopt it — a second row for one directory, marked not ours, which is then also
  the row that refuses to be put away. Reclaiming has the same gap the other way round.
- **The sweep runs on a blocking thread.** The daemon's runtime is a single thread, and a git fetch
  on it would stop every pane on the screen.
- **What decides that a project is worth re-reading is the repository's own git directory** —
  resolved once per project and remembered, not assumed. *(Corrected 2026-09-25, alongside T10.)*
  It used to be `<project>/.git`, which is right for exactly one of the three shapes a project can
  take. A project registered on a **subdirectory** of a repository has no such path at all, so the
  stamp was `None` for ever; a project registered on a **linked worktree** has a `.git` *file*
  whose mtime does not move when anything happens in the repository. Under both, the gate went
  false on the first pass and stayed false, so reconcile ran **once** and then never again unless a
  row's directory vanished — which means worktree add and remove detection has never worked under
  either shape, not just the rename this was found by. This app cuts linked worktrees for a living
  and registers them as projects, so that is not an exotic case here. A folder that is not in a
  repository at all is remembered as such rather than asked every two seconds, but a `.git`
  appearing beside it is still noticed, so cloning or initialising into a registered folder works.

*~~Not done: a row's name is not updated when a branch is renamed under it~~* — **fixed 2026-09-25
(T10).** The sweep already runs `git worktree list --porcelain` every two seconds and already has
the branch in hand, so the name is read on the pass that reads everything else: no new subprocess,
no new work on the daemon's single thread, and one write only when the name actually changed.

**The decision that needed making was what to show when git reports no name at all,** which is
every rebase, every history rewrite and any detached head: the porcelain writes `detached` instead
of `branch`, and this code has always quietly substituted the short commit id as a stand-in. The
row now goes on showing **the last real name it had** and never the bare code. That is knowingly
less than the whole truth for the minute a rebase takes — the alternative was a row that turns to
hex and back every time an agent rewrites its own history, which is worse to look at and no more
useful. Nothing marks the row as lagging; a second field or a badge to close that gap was
considered and declined, because it advertises a discrepancy nobody can act on.

The one structural change is that a `Cut` now records **whether it was given a name**, rather than
leaving the caller to guess from the shape of the string. A branch legitimately called `deadbeef`
renames the row like any other.

*Not done:* a project registered *on* a linked worktree adopts the main checkout as a row —
harmless, since it is genuinely another checkout and nothing we did not cut can be removed.

**M2.5 — Session registry & PTY plane.** ✔ **DONE 2026-09-24** *(the bulk at M3.5; the tail here)*
*Thinly built at M3.5: sessions, `Attach` / `Detach` / `Input` / `Resize`, sending screens rather
than a ring replay (L1 D3). Scrollback is not replayed either: since M3.6 a client asks for it by
line number (`Request::History`), and only while scrolled back. See M3.5 and M3.6 in 03-tui.md.*
`sessions: HashMap<SessionId, Arc<PtyHandle>>`, the spawn gate, `Attach` /
`Detach` / `Input` / `Resize`, ring replay with `from_seq`, the forward task,
`session_installs` rebinding, spawn-failure rollback.

**Works, as built:** a session that has ended can be started again from the jump list, whatever
kind it is. An agent picks its conversation up where it left off — that half landed with M4 — and
anything else runs the same program in the same place a second time. Either way it arrives as a row
of its own and the client that asked has its pane moved to it. Pressing it twice, or two clients
pressing at once, starts one session and not two.

Decisions made while building:

- **No rebinding, and none wanted.** The plan's `session_installs` swaps a new PTY under an
  attached client's existing session, and Layer 4 had already declined that at M4 for the resume
  path: a row whose screen quietly becomes a different process's is worse than an honest second
  row, and the old row's last screen is usually the reason anyone is looking at it. So starting
  again always makes a row, and "the pane rebinds instead of freezing" is delivered by the
  `Started` event the asking client already follows. Nothing is left frozen, because nothing is
  swapped.
- **One verb over both kinds of session** (`restart.rs`). The client sends "start this again" and
  the daemon decides what that means from what it knows about the row. A client that had to know
  whether a session is an agent would be a client with an opinion about Layer 4.
- **Starting again spends what it starts from — on success.** The agent path moves the
  conversation to the new row, as it already did; the plain path gives up the session's recipe.
  Both halves matter: without the second, a row started again could be started again for ever;
  without spending the recipe on the agent path too, an agent's old argv would still be lying there
  and the second ask would start a **fresh** conversation under a row that looks resumed. A review
  caught the third half: the first cut spent it *before* the spawn, so a launch that failed for any
  passing reason left a row that could never be started again. Nothing is spent until something has
  taken its place.
- **The spawn gate is one mutex around one function**, held across "has it ended?" and the spawn
  both — nebula holds it in three places for three flows, and the window between the check and the
  spawn is the whole of the bug either way.
- **Spawn-failure rollback was already there** (M4, `start_session_with`): the row is minted first
  because an agent's hook URL carries its own id, and it is taken away again, with the token and
  the settings file, when the launch fails.
- **The client's wording follows the daemon.** The jump list used to offer "pick this session up
  again" and ask whether to carry on where it left off, which describes resuming a conversation.
  The daemon now does this for plain shells too, so both read "start this session again"; what that
  means is the daemon's business, and the client offering the verb without the meaning is the seam
  working.

*Not done:* nobody has watched either half by hand — both are covered by tests only (**T17**).

*Afterwards:* the wire message was still called `Resume`, which was the right name when only agents
could be. It is `StartAgain` as of 2026-09-24, along with the harness action id behind the jump
list. The rename was weighed rather than assumed: it touched six lines, no other client speaks this
wire, and the fingerprint it changes is one the app handles by replacing the daemon itself — which
it would do for any edit to the wire. Leaving a name that misdescribes what the code does in one
case out of ten was the more expensive of the two.

**M2.6 — Lifecycle hardening.** ✔ **DONE 2026-09-24**
*The pipe's access list was built at M3.5, where the overview asked for it, and clean shutdown
killing every PTY came with M2.1's `Shutdown`.*
Idle-session reaping keyed on attach counts, clean shutdown killing every PTY,
graceful kill with a timeout before force, the Windows pipe DACL (D1 item 1) —
**this is where the tokio-FFI vs `interprocess`-helper call gets made, with the
code in front of you** — and the measurement of D6's spawn cost.

**Works, as built:** a daemon left running overnight with nothing attached holds no more than it
needs to. Finished sessions nobody has looked at for half an hour give back their screens, their
scrollback and the pseudoconsole behind them, and are still there to be read or picked up again.
Nothing that is still running is touched. A client that connects checks who answered before it says
anything, so another account cannot take our name and be talked to.

Decisions made while building:

- **Reaping is letting go, not removing** (`reap.rs`). The plan and nebula both take the session
  away; this keeps the row, what it exited with and — for an agent — the conversation, and frees
  what nobody can read any more. That is where the cost actually is: on Windows a live
  pseudoconsole is a console host process, not just memory. A client attaching to a session that
  has been let go is not refused, which matters more than it sounds: the app attaches to whatever
  the cursor is on, so refusing would put an error in front of anyone arrowing past an old row. It
  gets an empty screen and the border that already says the session has exited. The child's handle
  and the job's go too, so what a daemon holds does not climb with the number of sessions that have
  ended.
- **A session that has been let go takes no more output** *(added 2026-09-24 after a CI failure on
  Windows; **finished 2026-09-25 after the same CI failure again**)*. The reader thread keeps
  draining after a session is let go, deliberately — closing a pseudoconsole can wait on output
  nobody is reading — but it was still feeding what it drained into the screen, so the blank screen
  handed to whoever attached next sprouted half a line of a session that was supposed to have been
  let go of.

  **The first fix diagnosed the race correctly and then put the check one line outside the lock
  that would have made it true.** `output` asked "am I still holding a terminal?" *before* taking
  the screen lock, and `let_go` blanked the screen *before* clearing the terminal — so a chunk
  drained a moment earlier could pass the question, be preempted, and land in the blank screen that
  had already replaced the one it was meant for. It narrowed the window from always to sometimes
  and the same test failed again a day later. The question is asked under the lock that answers it
  now, and the two halves of letting go happen under that one lock, so there are exactly two
  orderings and no third.

  **The second fix was worse than the bug and review caught it, which is the part worth keeping.**
  Holding the screen lock across letting go meant holding it across *closing the pseudoconsole* —
  and that close waits for the console host to drain, while the only thread that drains it has to
  take the same lock first. Reviewed and measured: with the reader stalled, the close did not
  return in a hundred seconds. Worse, the screen lock is taken on the daemon's own thread, so the
  first client to attach to that session would have wedged every other session, every pane, the
  accept loop and the sweep. **The same hazard the bullet below already records for the sessions
  map, rediscovered one lock over.** The terminal is taken out under the lock and closed outside
  it, which keeps the atomicity and moves the only blocking call out of the critical section.

  **Two things about this that are worth a future afternoon knowing.** First, **only CI can catch
  it coming back**: with the fix reverted, the test passed 40 times in a row locally. Second, the
  reason is not subtlety but coupling — the console host backpressures the child, so a child cannot
  exit until the reader has drained nearly everything, and this test waits for the exit before it
  lets go. Any local reproduction of anything on this path has to break that coupling first. Two
  independent reviews reproduced the failure deterministically only by slowing *letting go* rather
  than the reader, which is faithful to Windows for exactly that reason.
- **The sweep never holds the map of sessions while it works**, and never runs on the daemon's own
  thread. Both were wrong in the first cut and a review caught them: closing a pseudoconsole waits
  for a console host to drain and exit, so a sweep that held the lock stopped every other session's
  input, output and attach for as long as it took, on the one thread that answers anybody. Sessions
  are chosen under the lock and let go outside it, on a blocking thread.
- **A client counts as a reader from the moment it attaches**, not from the moment its screen task
  starts running. Between the two is a window in which a sweep could let go of a session somebody
  is in the act of opening.
- **Only finished sessions are reaped**, which is a straight reversal of the plan. Reaping keyed on
  attach counts alone would end an agent left working unattended, and unattended work is what this
  app is *for*. So "idle" here means finished and unread, never merely unwatched.
- **The "worktree in view" exemption is dropped**, as the plan said to drop it. What is in view is
  the client's business and the answer would be wrong for the second client anyway.
- **`WORKFLOW_IDLE_SECS`** sets the half hour, so the test for this takes a second.
- **Graceful kill landed with L1 M1.2**, where the escalation belongs: the interrupt, a moment, a
  hangup, the axe — and then the job object or the process group emptied regardless, because a
  polite exit does not take an agent's workers with it. See M1.2 in 01-foundation.md.
- **The client checks who is answering (T5).** The access list says who may open *our* pipe, and is
  no help at all when the pipe is not ours: names are machine-wide and first come, first served,
  and the app now starts a daemon by itself, so nobody is watching who replied. `GetNamedPipeServerProcessId`
  names the server process, its token names the account, and anything but this user's is refused —
  as is a server whose process we may not even open, because "cannot tell" is not a yes. The unix
  side needs none of this: the socket is inside a directory only this user can enter, which `bind`
  checks rather than assumes.
- **The `interprocess`-as-SDDL-helper question the plan reserved for here is closed**: the FFI is
  one file, it was written at M3.5, and the work here extended it without difficulty. A helper
  crate would have bought nothing and added a dependency whose own security-descriptor path has an
  open failing test.
- **D6's spawn-cost measurement is moot**, and that is worth saying rather than quietly dropping.
  The number it wanted was the cost of spawning a process per hook event, on the assumption that
  hooks shell out to a CLI of ours. They do not: Claude Code posts hook payloads over HTTP to a
  loopback listener (L4 D1, verified live at M4.1), so there is no spawn per hook to measure. What
  D6 was really protecting against — a second IPC surface with its own auth — was answered a
  different way, by a token per agent on a port bound to loopback.

*Not done:* nobody has actually left it running overnight (**T17**). The rules are tested, and so
is the sweep on its own timer — what has not happened is a person coming back in the morning to
look at what the daemon is holding.

*Made easier 2026-09-24:* `scripts/soak.ps1` takes a sample a minute through the night and reads it
back in the morning. It exists because a single glance cannot tell a daemon that let go of
everything from one that never held anything, or from one that climbed all night and fell over at
four — the morning looks the same in all three cases. What it counts is the daemon's own footprint,
**the console hosts under it** (on Windows a live pseudoconsole is a process, which is where the
cost this milestone is about actually sits), the agent CLIs under it, and how far the log has got.
Only the daemon's own descendants: counting every console host on the machine counts the terminal
you are reading this in, and reports twenty-three of them on a machine holding none of ours. The
sitting is still owed.

**~~`daemon.rs` was fifteen lines from the limit~~ — split 2026-09-30 (T28).** Not a milestone,
but a Layer 2 file and the place to record what the cut was. The 500-non-test-line rule is good —
it forced the three-way split of `agent.rs` on 2026-09-25 — and its one bad habit is firing at the
moment somebody is adding a comment to explain something subtle. So the headroom was made while
nothing was being added.

`daemon.rs` is `daemon/mod.rs` + `daemon/world.rs`, **cut where the question changes rather than
where the line count was**: `mod.rs` is the daemon itself — what it holds, the locks that say in
which order it may be touched, the knobs a test turns, starting a session under it — and
`world.rs` is the rows and the stream of changes to them, making one, changing one, taking one
away, writing out the half that survives the process. Those are the two halves the old module
header already named in its first paragraph; it just had them in one file. 485 → 316 + 204, with
`agent/reporting.rs` going 186 → 223.

**The ticket named the wrong price, and that is the part worth keeping.** It proposed widening
`deltas` to `pub(crate)` so that `exited`, once moved to `agent/reporting.rs`, could still send.
That was declined. `deltas` is a broadcast sender, so `pub(crate)` hands the whole crate
`subscribe()` as well as `send()` — and the invariant this module is built on is that a subscriber
takes its snapshot and joins the broadcast **under the world lock**, which is the only reason a
client can neither miss a change nor see one twice. Nothing enforces that but the field being
private. There is a `pub(crate) fn announce(&self, event: Event)` instead: a door for the one verb
that is safe, with the reason written on it and on the field.

Two smaller things learned:

- **A submodule sees its parent's private fields**, so `daemon.rs` → `daemon/` needed no
  visibility change at all. Only the move *out* of the module cost anything.
- **Moving `exited` does not make headroom** — it is 29 lines, and 485 → 456 is the thing the
  ticket was complaining about with a different number. The move is still right, for coherence:
  `exited` and `progress` are two arms of one match on what a session reported, and they were
  living in different files. That argument is on the function now.

---

**M2.7 — Agent seam.** ✔ **DONE 2026-09-23, by Layer 4; recorded 2026-09-24**
*(small; depends on M2.5, **hands off to Layer 4**)*
`SpawnSpec` supplied by a `Harness` trait, `wf _report` one-shot ingress, opaque
`status` on the session row, env stamping on spawned PTYs.

**Works, as built:** Layer 4 registers a harness, launches through it, and pushes status changes
that reach every subscribed client. The word "claude" appears nowhere in this crate. What the seam
turned out to be, once Layer 4 was real (M4.0—M4.5 in 04-agents.md):

- **A `Harness` is data, not a trait object here.** `wf-agent` owns it; the daemon holds one by
  value and asks it for an argv. The plan's `SpawnSpec`-from-a-trait is the same idea with a vtable
  nobody needed.
- **`wf _report` was never built.** D6 assumed hooks would shell out to a CLI of ours; Claude Code
  posts them over HTTP instead, so the ingress is a loopback listener with a token per agent rather
  than a one-shot subcommand. See the D6 note below.
- **The status on the row is a string the daemon never looks inside**, as the plan asked. Both ends
  take the spellings from one place (`wf_core::status`) so that agreeing is not a coincidence.
- **Env stamping stayed unused.** An agent is told where to report through the settings file it is
  launched with, not through its environment, which is one less thing inherited by everything it
  starts.

---

**M2.8 — Moving a project's folder.** ✔ **DONE 2026-10-27** *(not in the original plan; asked for
by the machine cleanup, which needs to move projects without the app losing them)*

**What it is for.** Josh can move a project to a new folder while the app keeps running. The
project turns up at its new place in the list, with its past conversations and memory still there,
and any checkouts linked to it still work. If something is running in it, or something is already
at the new place, the app refuses and says so. If anything goes wrong part way, the app puts it all
back. The cleanup asks for this from outside the app, so tidying the machine never costs a project
its history and never means closing the app on other sessions.

**Why it had to be the daemon's.** A project's path is written down in four places, and only one of
them is ours: the row (which the daemon holds in memory and rewrites on every change, so an edit to
`state.json` while it runs is lost), git's links at both ends of every linked checkout, and the
CLI's conversation directory under every account, named after the folder. Moved in Explorer, the
row points at nothing, a checkout says it is not a repository, and the history is listed nowhere.

**Works now:** `Request::MoveProject { project, to }`, answered with `Event::Moved` (`moving.rs`).
In order:

1. Refuse before touching anything: a running session or a conversation open in another window,
   a destination that exists, a folder inside a larger repository, a new conversation-directory
   name already taken, or the app's own running copy inside the folder.
2. One rename of the folder. Something outside the app with a file open is the usual reason it
   fails, and Windows reports that here, before anything else has changed.
3. `git worktree repair` from the new place: naming every linked checkout's new path when the
   project is the repository, or with no arguments when it is itself a linked checkout.
4. The conversation directories, under `projects` and `session-archive`, in every account's config
   directory (`wf_agent::rehome`). Subfolders' directories go too, but only once a transcript
   confirms they were started under the folder: a slug is lossy, and `C--code-app-` is also the
   start of `C--code-app-old`.
5. The rows, last, in one pass under the world lock.

A failure at 3 or 4 puts the folder back and mends git's links from where it started.

**`wf-daemon move <folder> <to>`** (`asking.rs`) is the way a script asks: a client of the daemon
already serving, like `relay`, answering in its exit code — 0 moved, 1 refused (reason on stderr),
2 usage, 3 not a project here, 4 no daemon or a different build.

**Decisions taken while building it:**

- **No menu entry in the app yet.** The cleanup only needs the request; a key for it can come
  later.
- **The trust record is not carried over.** The CLI keeps "this folder is trusted" by path in a
  file it owns, and the app writes there only for checkouts it cut itself (L4's trust note). The
  first conversation in a moved folder asks once.
- **The accounts file is not written.** It belongs to the `claude-account` skill, and this crate
  reads it and never writes it. A project whose account came from a binding on its old folder has
  that account *chosen* instead (`pinned`), which survives the file saying something else about the
  new folder. Updating the binding is the cleanup's job.
- **Finished sessions of ours are dropped after a move.** Their recipe would start them again in a
  folder that is not there; their transcripts come back as saved conversations on the scan that
  follows.

---

**M2.9 — A record of working time.** ✔ **DONE 2026-10-28** *(not in the original plan; Josh
asked for it, to see where his time goes and to have real per-project numbers for titan before he
decides what to log)*

**What it is for.** Workflow keeps a quiet record of when each project is live: someone typing in
one of its sessions, an agent working in it, or a session waiting on its person for a short while
(five minutes, fifteen for a top-priority project). Each project is credited every minute it was
live, so three projects running at once all count that hour; the totals beside them say how long
anything was going at all. A project can be marked as being worked on in another app. The record is
a reference, never a timesheet: no export, no rounding, no editing.

**Chosen over the alternatives** on the ideas page (2026-10-28): a running stopwatch was cheaper
but keeps only totals, and both a transcript reader and a global hook were dropped by Josh.

**Works now:**

- **Top priority (`1`).** `Project.priority`, `Request::SetPriority`, written down like `later`.
  The project's name is drawn in a colour of its own (`Role::Priority`, pink, kept on the
  selection bar) with a star after it.
- **The record** (`diary/`, `timekeeping.rs`). Facts, never totals: one JSON line per thing that
  happened, appended to `time/YYYY-MM.jsonl` under the instance directory. A session's status
  moving is `busy` / `wait` / `off` (taken in `set_status`, the one place every transition
  passes, and in `remove`; an unread finish being read is not one, or a pane going past would
  start a second grace); typing into one or sending it a prompt is `typed`, at most one per
  session per 30 s; the pane landing on one and moving off it is `looked` / `left`; a daemon starting is `start`; and while anything is live a
  `beat` once a minute. Each fact carries who it was about at that moment — project name, folder,
  account, branch, the ticket read out of the branch (`TT-671` from `tt-671-export`), and the
  priority mark — so moving or forgetting a project rewrites nothing. A project's own folder's
  branch is taken from the reconcile git already runs every two seconds.
- **The arithmetic** (`diary/tally.rs`), pure, run whenever totals are asked for, so the rules can
  change and every past day be read again. Live is: working; waiting on its person for less than
  the grace (5 min, 15 for top priority); typed into less than the grace ago; looked at for 30 s
  or more, less than the grace ago; marked as in another app. Two sessions in one project count once; two projects at once both count. Nothing
  is counted across a gap of more than 150 s between facts (a sleep, or no daemon), which is what
  the heartbeat is for — and why "is anything live" for deciding whether to beat is asked with
  the gap ignored, since the beat is the evidence. A stalled row's `wait` is dated from when its
  screen last moved, not from when the silence was noticed.
- **Going past is not looking (2026-11-02).** The pane follows the cursor, and attaching used to
  be `typed`, so walking the list past three waiting rows gave each five minutes: Sunday 1
  November logged an hour of titan with no titan session doing anything. Attaching is now
  `looked`, and only a look of 30 s or more counts, as the grace from when it began. Days before
  this keep their inflated `typed` facts: a look and a keystroke were written the same way, so
  they cannot be told apart.
- **A minute has one label (2026-11-04).** A project marked as in another app while its own
  sessions were also live produced two spans over the same minutes, one of each kind. The project
  total was already a union and counted them once, but the day's list showed both and the
  "in another app" line read as time on top: 4 November showed mendix-agentic's 2h10 in Studio
  Pro twice. Its sessions' stretches are now cut where the mark begins and resume where it ends
  (`minus` in `tally`), so the spans of a day add up to the project's time. Another project
  running meanwhile still counts in full.
- **On the wire.** `Request::Time { from, to }` → `Event::Time(TimeReport)`; `Event::Today` to
  everyone once a minute. A report is `Span`s — start, end, project, folder, account, ticket, and
  whether it was in another app — cut to the range asked. The last nine days are answered from
  memory; anything older is read from the files.
- **Working in another app (`e`).** `Project.elsewhere` is when the mark went on (0 when off),
  `Request::SetElsewhere`; the record gets `away` / `back`. The row shows `elsewhere 0:42`,
  counted against the minute the daemon last sent, so it moves once a minute and a frame never
  asks the time. **Not kept across a restart** — it is zeroed when the store is read, because a
  daemon that was not running cannot vouch for anyone having worked. It also comes off by itself:
  after a sleep (a minute that took longer than the 150 s gap, dated at the last minute before
  it), or after 15 minutes with nobody touching the keyboard or mouse anywhere on the machine
  (`GetLastInputInfo`, dated at the last touch). Unix has no portable idle time, so there only
  sleep or a keypress ends it.
- **Seeing it.** Today's line sits on the sessions panel's bottom border — `today 3h40 · titan
  2h55 · personal 45m`, or just the day's total when the panel is narrow — drawn from the
  `Today` the daemon sends each minute (this machine's only). `c` opens *your time*: a day's
  totals (busy, project time, then each account's busy and summed time, its projects, their
  tickets and their time in another app), then the day as it happened, stretch by stretch with
  real minutes. Tab swaps to the week (Monday to Sunday, totals only); left and right step a day
  or a week. Each step asks the daemon again (`Action::ShowTime`, the same unbindable shape as
  `Select`) and the answer replaces the panel, the archived list's pattern. The sums are pure and
  tested in `wf-tui/src/model/time.rs`.
- `wf_core::clock`: local midnight, the Monday a week starts on, and dates, from this machine's
  offset at that moment (`localtime_r`; `SystemTimeToTzSpecificLocalTime` on Windows).

**M2.10 — Agents as projects.** ✔ **DONE 2026-11-09** *(not in the original plan; Josh asked for
it, to open Pennyworth's agents — Hanz, Consuela, Doris — from the list instead of typing
`claude --agent hanz` in a terminal)*

**What it is for.** A folder that defines agents can be added once per agent, beside its ordinary
project. Hanz is then a project of his own, under his own name: everything started in it is a
conversation with Hanz, picking an old one up brings Hanz back with it, and its list holds every
conversation had as Hanz — started in the app or in a terminal. Conversations with no agent stay
with the folder's ordinary project. Each agent's time is counted as its own.

**Works now:**

- **Adding one.** The add form (`a`) has a second, optional field for the agent. The daemon checks
  it against the folder's `.claude/agents/*.md` (the `name:` in each file's front matter, else
  the file name; `wf_agent::agents`) and refuses one the folder does not define, naming the ones
  it does. `Project.agent` holds it (empty for an ordinary project); `Request::AddProject` gained
  `agent`. The project is called after the agent, a word at a time with a capital (`doris-titan`
  is *Doris Titan*). **The gate said the app would *offer* the folder's agents; it checks them
  instead.** A list to pick from would mean the client reading a folder that may be on another
  machine, and the refusal names every agent the folder has, so a wrong name costs one retry.
- **One folder, several projects.** A project is its folder *and* its agent now: `project_as`
  finds one by both, `project_at` (the daemon's own start-up registration, the moving tool's
  lookup) still means the ordinary one, and adding the same agent twice is refused like adding the
  same folder twice.
- **Launching as the agent.** `Harness.agent_flag` (`--agent`) and `Plan.agent`, filled from the
  project on a start and on a resume. **Said on the resume too, because the CLI does not carry
  it**: checked against 2.1.321 (another session's probe, 2026-11-09), `--resume <id>` without
  `--agent` reopens the conversation as plain Claude even though the transcript records the agent.
- **Whose conversation it is.** The CLI writes `{"type":"agent-setting","agentSetting":"hanz"}`
  as a transcript's first line (and again later); a resume without `--agent` adds none.
  `conversations::agent_of` reads the last one, only from a line that *is* one — a transcript
  quoting another's is not that agent — and `Found.agent` carries it. The scan filters each
  project's list to its own agent before anything else sees it, so to every other project on the
  folder the conversation is not on disk at all. The archived list (`u`) is filtered the same way.
  The `agent-name` lines are the session's title, not its agent.
- **No checkouts under an agent.** The reconcile does not adopt a folder's checkouts into an
  agent's project: they belong to the ordinary one, and listing them under every agent is the same
  directories under several projects.
- **Moving a shared folder is refused** while any other project uses it, naming them: moving them
  all from one row would move projects nobody picked, and moving one would strand the rest. An
  agent's project that is moved alone keeps the agent's name.
- **Time.** `Who.agent` and `Span.agent`: the record keys a project by folder *and* agent, the
  "in another app" mark included, and the time panel groups the same way. Facts written before
  this have no agent and read as the folder's ordinary project, which is what they were.

---

## Seams

### Consumed from Layer 1 (PTY)

Layer 2's assumption, stated thin. If Layer 1 delivers this, Layer 2 compiles.

```rust
pub struct SpawnSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,   // added to inherited env
    pub cols: u16,
    pub rows: u16,
}

pub enum PtyEvent {
    Output { seq: u64, data: Bytes },     // seq = byte offset of first byte
    Exited { code: Option<i32> },
}

pub trait PtyBackend: Send + Sync {
    fn spawn(&self, spec: SpawnSpec) -> Result<Arc<dyn PtyHandle>>;
}

pub trait PtyHandle: Send + Sync {
    fn write(&self, data: &[u8]) -> Result<()>;
    fn resize(&self, cols: u16, rows: u16) -> Result<()>;
    fn kill(&self) -> Result<()>;                              // graceful, then force
    fn pid(&self) -> Option<u32>;
    fn subscribe(&self) -> broadcast::Receiver<PtyEvent>;
    fn snapshot(&self, from: Option<u64>) -> (u64, Bytes);     // ring replay; base_seq + bytes
}
```

**Deliberately NOT in this seam:** the screen model. Layer 2 forwards opaque
bytes and never parses them — nebula does the same and it is right, because it
lets the TUI own the vt100 parser and keeps the daemon cheap. The consequence to
acknowledge: the daemon cannot answer "what is on screen". If Layer 4 needs that
(window titles, OSC 9;4 progress), Layer 1 should expose those as **additional
typed taps** on `PtyHandle` — e.g. a `TitleChanged` / `Progress` variant on
`PtyEvent` — and Layer 2 will relay them. It must not become "Layer 2 parses
escape codes".

**One thing Layer 2 needs `kill()` to actually mean:** *the whole subtree*.
Agent CLIs are node processes that fan out into workers, shells and MCP servers;
killing only the direct child leaks them. Unix does this with a process group;
Windows has no equivalent and needs a **Job Object** with
`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` around each spawned PTY. That is Layer 1's
implementation, but Layer 2 is what leaks if it isn't there, so it belongs in
the contract: `kill()` terminates the subtree, or it isn't done.

Also not in the seam: process-tree walking, memory metrics, anything that needs
`ps`. Nebula's `metrics.rs` shells out to `ps -axo` and is unix-only dead weight
on day one.

### Exposed upward to Layer 3 (TUI)

One connection, two planes multiplexed on it. Snapshot-then-deltas, RPC by
`req_id`.

```rust
enum ClientRequest {
    Hello { build: Fingerprint },
    Subscribe,

    // control plane (RPC — answered by Ack/Error with matching req_id)
    AddProject    { req_id: u64, path: PathBuf },
    RemoveProject { req_id: u64, id: ProjectId },
    CreateWorktree{ req_id: u64, project: ProjectId, branch: String, base: Option<String> },
    DeleteWorktree{ req_id: u64, id: WorktreeId, force: bool },
    CreateSession { req_id: u64, worktree: WorktreeId, name: String, harness: HarnessId },
    RenameSession { req_id: u64, id: SessionId, name: String },
    DeleteSession { req_id: u64, id: SessionId },
    RestartSession{ req_id: u64, id: SessionId },

    // pty plane
    Attach  { session: SessionId, from_seq: Option<u64>, cols: u16, rows: u16 },
    Detach  { session: SessionId },
    Input   { session: SessionId, data: Vec<u8> },   // serde_bytes
    Resize  { session: SessionId, cols: u16, rows: u16 },

    Shutdown,
}

enum ServerEvent {
    HelloOk { build: Fingerprint, daemon_pid: u32 },
    Incompatible { daemon_build: Fingerprint },

    Snapshot { projects: Vec<Project>, worktrees: Vec<Worktree>, sessions: Vec<Session> },
    Ack   { req_id: u64, created: Option<EntityId> },
    Error { req_id: Option<u64>, message: String },

    EntityUpserted { entity: Entity },
    EntityRemoved  { id: EntityId },

    Scrollback    { session: SessionId, base_seq: u64, data: Vec<u8> },  // reset parser
    Output        { session: SessionId, seq: u64, data: Vec<u8> },
    SessionExited { session: SessionId, exit_code: Option<i32> },
}
```

**Deliberately NOT in the seam:**

- **UI state.** Nebula has `SaveUiState { json }` storing a TUI blob in the
  daemon's database. The TUI owns its own file. The daemon does not.
- **Anything layout, colour, key-binding or selection.**
- **Workspaces.** One flat project list until Josh asks otherwise (see below).
- **Per-connection scoping.** Nebula scopes each connection to a workspace and
  has three paragraphs of comments explaining why that isn't broadcast. With no
  workspaces there is nothing to scope, and every connection sees one world.

### Exposed to Layer 4 (agent integration)

Layer 2 knows nothing about Claude, Codex, hooks, or what "needs feedback"
means. Two narrow holes:

```rust
// 1. Layer 4 decides what to run; Layer 2 runs it and owns the process.
pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;
    fn spawn_spec(&self, ctx: &SessionContext) -> Result<SpawnSpec>;
    fn resume_spec(&self, ctx: &SessionContext, resume: &str) -> Result<SpawnSpec>;
    fn env_for(&self, ctx: &SessionContext) -> Vec<(OsString, OsString)>;
}

// 2. Layer 4 pushes facts in; Layer 2 persists + broadcasts them.
pub trait StatusSink {
    fn report(&self, session: SessionId, update: StatusUpdate);
}
pub struct StatusUpdate {
    pub status: Option<SessionStatus>,   // small closed enum, agent-agnostic
    pub resume_token: Option<String>,    // opaque; Layer 2 stores, never reads
    pub cwd: Option<PathBuf>,
}
```

`SessionStatus` is the one shared vocabulary: `Fresh | Running | Waiting |
Finished | Exited | Orphaned`. Layer 2 stores the current value, stamps
`changed_at`, and broadcasts. It does **not** own a state machine.

**Deliberately NOT in the seam:** nebula's `status.rs` is 1,673 production lines
of state machine — subagent origin tracking, a `MAX_TRACKED_SUBAGENTS` cap, a
30-minute `SUBAGENT_QUIET_GRACE`, a 5-second `LATE_PROMPT_NOTIFICATION_GRACE`
tuned against "Claude Code 2.1.267". Every one of those constants is a fact
about a specific vendor's CLI. None of it belongs in the daemon. It belongs in
Layer 4, behind `StatusSink`, where it can be rewritten when Anthropic ships
2.2 without touching the process supervisor.

Ingress for Layer 4 is `wf _report` over the same transport (D6) — Layer 2
provides the CLI verb and routes the frame to `StatusSink`; Layer 4 owns
everything that produces it.

---

## Cross-platform risks

**IPC — the big one.**

- *Named pipe accept is not `accept()`.* The Win32 model is one server object
  per connection. Tokio's own `NamedPipeServer` docs are explicit: "Construct
  the next server to be connected before sending the one we already have of onto
  a task… Otherwise the client might error with `io::ErrorKind::NotFound`."
  Get the ordering wrong and you get an intermittent, load-dependent,
  Windows-only connect failure. The client side also needs a bounded retry for
  `ERROR_PIPE_BUSY`. This is the single most likely source of
  flaky-on-Windows-only bugs. Write the accept loop once, carefully, and test it
  with N concurrent connects in CI.
- *Default DACL grants Everyone read.* Verified, see D1. Until an explicit SDDL
  lands, every local process can read every agent's terminal output. Mandatory
  Integrity Control does not cover this — its default label blocks low-integrity
  *writes*, not reads. Needs `windows-sys` and an SDDL string; do not ship M2.6
  without it.
- *macOS cannot chmod a unix socket — the directory is the boundary.* This is
  the unix half of the same problem and I'd missed it. `fchmod` on a UDS is
  unsupported on macOS (it's a Linux/FreeBSD/OpenBSD feature; `interprocess`
  removed its racy umask fallback in 2.3.0 rather than keep it). So on macOS the
  **0700 parent directory is the entire access-control story** — exactly
  nebula's model, and now for a documented reason rather than convention. Create
  the directory before the socket, verify its mode on every start, and never put
  the socket anywhere world-writable.
- *Linux abstract-namespace sockets have no permissions at all.* Covered in D1.
  Use a filesystem path under the 0700 dir.
- *Machine-global namespace.* Covered in D1 — the name needs a per-user
  discriminator or two accounts collide and tests fight the real daemon.
- *No `SO_PEERCRED`.* Nebula asks the kernel for the listening process's PID to
  write a better error message. Windows has `GetNamedPipeClientProcessId` for
  the server direction, but the client-asks-about-server direction has no clean
  equivalent. Don't build anything that depends on peer PID; the handshake
  carries `daemon_pid` already.

**Paths.**

- `directories::ProjectDirs::state_dir()` and `runtime_dir()` are `None` on both
  Windows and macOS — must have a fallback or logs land nowhere.
- Use `data_local_dir()` (`%LOCALAPPDATA%`), not `data_dir()` (`%APPDATA%`,
  roaming). Getting this wrong means a corporate roaming profile tries to sync
  the daemon's state file between machines.
- Never read `$HOME` (nebula's `env::home_dir` does; it's empty on Windows).
- Case-insensitive but case-preserving filesystem: two `AddProject` calls for
  `C:\Dev\Repo` and `C:\dev\repo` must not create two projects. Canonicalize
  before comparing — and note `fs::canonicalize` on Windows returns `\\?\`
  verbatim paths, which are ugly in the UI and break naive string joins. Strip
  the prefix for display, keep it for comparison, and pick one convention at
  M2.2 rather than discovering it at M2.4.
- Path separators in git output: `git worktree list --porcelain` prints forward
  slashes on Windows. Normalize on the way in.
- `.gitattributes` already pins LF in this repo — good, keep it.

**File locking & atomic writes.**

- `fs::rename` does replace an existing file on Windows — std maps to
  `MoveFileExW` with a `SetFileInformationByHandle`/`FileRenameInfoEx` path, and
  the std docs state that on Windows 10 1607+ "the behavior is the same as
  Unix". **But** it can fail with `ACCESS_DENIED` when another process has the
  target open — antivirus and the search indexer both do this transiently.
  Needs a short bounded retry. This is a real, intermittent, maddening Windows
  failure and it is worth handling at M2.2 rather than as a bug report.
- No `flock` on Windows. Covered by D4: the pipe's `first_pipe_instance` is the
  lock there. If a pidfile is ever needed anyway, do it properly:
  `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE)` then
  `WaitForSingleObject(h, 0) == WAIT_TIMEOUT` for liveness — **never**
  `GetExitCodeProcess`, because a process that genuinely exits with 259 is
  indistinguishable from `STILL_ACTIVE` and MS explicitly warns about the
  resulting infinite loop. Better still: a PID cannot be recycled while anyone
  holds an open `HANDLE` to the process, so a supervisor that keeps the handle
  needs no disambiguation at all.
- Rust's std **cannot set a Windows file ACL** (`fs::Permissions` there is the
  read-only attribute and nothing more). Anything we write that needs to be
  "0600" on Windows costs ~100 lines of `advapi32`. Another reason the transport
  carries no secret.

**Process lifetime.**

- `DETACHED_PROCESS`, or the daemon either dies with the terminal or flashes a
  console window on every spawn. See D4 for why `CREATE_NO_WINDOW` alongside it
  is cargo-cult (it's documented as ignored) and why
  `CREATE_BREAKAWAY_FROM_JOB` needs a retry-without-it fallback.
- Windows has no process groups in the POSIX sense. Killing "the agent CLI and
  everything it spawned" — which matters, since node-based agent CLIs fan out
  into workers and MCP servers — requires a **Job Object** with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, not a signal. This is arguably Layer 1's
  problem (it owns `kill()`), but Layer 2 is the one that will leak processes if
  it isn't solved, so flag it at the seam now.
- No SIGTERM: the "polite shutdown then force" pattern has no Windows analogue
  for a console-less child. The real mechanism is the IPC `Shutdown` request for
  the daemon, and the Job Object for children.

**Toolchain.** No Rust and no MSVC compiler on this machine today (M2.0). Taking
the `msvc` Rust host means installing VS Build Tools; taking the `gnu` host
avoids that but is the less-tested target for Windows-specific crates. Pick
`msvc` — it is what CI's `windows-latest` runners use, and matching CI to the
dev box is worth more than the install.

---

## What nebula does here that we should consider NOT doing

`nebula-daemon/src` is **20,142 lines** (tests included), and its protocol has
**43 `ClientRequest` variants** and 15 `ServerEvent` variants. Roughly half of
that is features, not mechanism.

**Cut outright:**

- **The prewarm pool.** `PrewarmAgent`, `PrewarmWorktreeSessions`,
  `PrewarmEntry`, adoption-by-(worktree,kind), model/effort spec matching,
  `PREWARM_MAX_AGE`, `PREWARM_RECYCLE_AGE`, `PREWARM_STAGGER`, a hook buffer
  that replays events recorded before the row existed, a cancellable sweep
  task. Several hundred lines and most of the concurrency hazards in the file,
  all to hide agent-CLI boot latency. Cut it. If boot latency hurts later,
  solve it once with a single spare, not a pool with a lifecycle.
- **Workspaces.** A grouping layer above projects: 5 request types, a schema
  migration, a table rebuild (migration 14), per-connection scoping, and the
  subtlety that switching in one client must not move another. Earn it.
- **Cloud sessions.** `cloud_session_id`, `SendCloudMessage`,
  `MAX_CLOUD_PROMPT_BYTES`, `CloudScanner`, a pane that is an information panel
  instead of a terminal. A vendor feature masquerading as a session type.
- **PR/issue sessions.** `CreatePrAgent`, `pr_scope.rs` (519 lines), `pr_seen`
  read-markers, fork-ref fetching. That is a GitHub client living in a process
  supervisor.
- **cwd-based re-homing.** `reparent_agent_by_cwd`, `last_cwd`, `pending_moves`,
  `EnterWorktree`, `MoveAgent`, `complete_pending_move`, plus the rule that a
  relocation waits for the turn to end and the old cwd must be seen and ignored
  in the meantime. Genuinely clever. Also ~400 lines of state to make a row move
  by itself, which is surprising when it misfires.
- **The auto-title machinery.** `AutoRenameAgent`, `auto_title_pending`,
  `session_title.rs` (501 lines) reading Claude's transcript files off disk to
  sync `/rename`, plus an instruction injected into the model's context on every
  prompt. Four channels to name a row.
- **`GetMetrics` / `metrics.rs`.** Shells out to `ps -axo` and walks the process
  tree. Unix-only; would need a full rewrite for Windows; shows a number.
- **`SaveUiState`.** TUI state in the daemon's database.
- **~~The axum hook server.~~ The axum *dependency*, and the token-in-every-environment with it.** There is a loopback listener, because Claude Code's hooks post over HTTP (overturned at M4.1; see D6), but it is one file of ours rather than a web framework, and its token goes in a settings file per agent rather than into the environment of everything an agent starts. See D6.
- **Links, run terminals, recent prompts, `FilesOpened`.** Each is a small,
  reasonable feature. Collectively they are why `ClientRequest` has 43 variants
  and `PROTOCOL_VERSION` is 40. The sketch in the Seams section has 15.

**Keep — these earn their place:**

- **`sessions: HashMap<_, Arc<PtySession>>` behind a `spawn_gate` mutex.** Two
  racing attaches to a dead session will otherwise fork two CLIs and orphan one.
  A real bug, cheaply prevented.
- **`session_installs` broadcast → forward-task rebinding.** When a restart
  swaps a new PTY under the same session ref, an attached client's forward task
  would go silent forever and the pane would look frozen. Subtle, and the fix is
  ~30 lines.
- **Snapshot-then-deltas with a single per-connection writer task.** Correct
  shape; the single writer is what stops RPC replies interleaving mid-frame with
  PTY output.
- **Boot sweep of `alive` rows.** Non-negotiable correctness.
- **mtime-gated worktree reconcile.** Cheap, and external `git worktree add`
  showing up without a restart is genuinely valuable.
- **Idle-session reaping keyed on attach counts.** Bounds what walked-away-from
  sessions cost. Keep, simplified — drop the "worktree in view" exemption.
- **Rolling back the persisted row when a spawn fails.**
  (`rollback_agent_on_spawn_error` — one function, prevents ghost rows.)
- **Env-overridable loop periods with a floor.** `env_period_ms` exists so e2e
  tests don't sleep for 15 seconds. Copy it verbatim; it is what makes the
  Windows CI matrix affordable.

---

## Open questions for Josh

1. **Scrollback across a daemon restart** — nebula's answer is "gone, panes are
   blank, sessions go `disconnected`". Is that acceptable? A yes keeps D3 as
   written; a no adds a per-session on-disk ring and a milestone.

2. **How early does the Windows pipe DACL land?** **Answered: at M3.5, not here** — the transport
   was being written and half a day then beat remembering later. M2.6 closed the other half of it
   (T5: who is *answering* on the name), 2026-09-24. Not a question of whether —
   it's verified that a default-DACL pipe is readable by Everyone, which means
   every byte of agent terminal output. The question is M2.1 (half a day of
   `windows-sys` and SDDL before anything else works) or M2.6 (ship the plumbing
   first, close the hole before it matters). My default is M2.6 with a `TODO` in
   the transport module; say if a single-user dev box makes that obviously fine,
   or if it should be done up front.

3. **Remote sessions, ever?** Nebula has `nebula ssh` and `nebula tunnel`. If
   "drive a daemon on another machine" is on the horizon at all, the transport
   seam needs a third variant (TCP+TLS or stdio-over-ssh) and should be designed
   for now rather than retrofitted. If it's a firm no, D1 gets simpler.

4. **Does the worktree layer earn its place, or is it just "a session has a
   directory"?** Nebula models projects → worktrees → sessions, and a lot of the
   registry's complexity is keeping the worktree rows in sync with git. If
   worktrees are really the point of the tool, keep it. If a session is just a
   cwd plus a branch, the entity tree collapses to two levels and M2.4 halves.

5. **Should the daemon outlive logoff / reboot?** A yes means a Windows service
   or a Startup entry, which is its own milestone. Nebula's answer is no — it
   dies with the session and auto-respawns on next use — and I've assumed that.

---

## Appendix — what was verified vs assumed

Every claim below was read from a primary source on 2026-09-21 (docs.rs,
learn.microsoft.com, the crates.io API, rustsec.org, or the crate's own source),
not recalled. Crate dates come from the crates.io API, which disagreed with
GitHub Releases pages more than once.

**Transport**

- tokio 1.53.1. `ServerOptions` has `first_pipe_instance`,
  `reject_remote_clients` (defaulting to **true**, stricter than Win32) and
  `unsafe create_with_security_attributes_raw`. There is **no**
  `ServerOptions::security_attributes` and no server-side `security_qos_flags`;
  `write_dac` / `write_owner` only request access rights on the returned handle,
  they do not set a DACL at creation.
- `NamedPipeServer` docs: construct the next instance before handing the current
  one to a task, "otherwise the client might error with
  `io::ErrorKind::NotFound`". Clients retry `ERROR_PIPE_BUSY` with sleep+retry —
  tokio never mentions `WaitNamedPipe`.
- CVE-2023-22466 / GHSA-7rrj-xr53-82p7: `pipe_mode()` after
  `reject_remote_clients()` used to silently reset it. Long fixed; the ordering
  habit is free.
- MS *Named Pipe Security and Access Rights*: a NULL security descriptor grants
  full control to LocalSystem, administrators and creator owner, and **read
  access to Everyone and the anonymous account**. `FILE_GENERIC_WRITE` implies
  `FILE_CREATE_PIPE_INSTANCE`. MS recommends the **logon SID** to exclude other
  terminal-services sessions.
- `FILE_FLAG_FIRST_PIPE_INSTANCE`: a second create fails with
  `ERROR_ACCESS_DENIED`; instances are deleted when the last handle closes,
  including on process death. Unix pathname sockets are **not** self-cleaning
  (`unix(7)`).
- `interprocess` 2.4.4 (2026-09-03), 14.7M downloads, 598 stars, **"passive"
  maintenance badge**, single maintainer, 11-month gap through 2025. It **does**
  expose a safe SDDL path (`SecurityDescriptor::deserialize` plus
  `os::windows::local_socket::ListenerOptionsExt::security_descriptor`) and
  `client_process_id` / `impersonate_client` — **this corrects an earlier draft
  of this document, which claimed it could not set a Windows security
  descriptor.** Open issue **#95 is a failing security-descriptor test**
  (Apr 2026).
- `interprocess`'s Unix `mode()` is unsupported on **macOS** (the umask fallback
  was removed in 2.3.0); `GenericNamespaced` maps to Linux's abstract namespace,
  where `unix(7)` says "socket permissions have no meaning".
- AF_UNIX on Windows is a dead end for tokio: issue **#2201** open since 2020
  with "we don't currently have any plans"; mio PR **#1667** closed unmerged;
  std PR **#147335** closed unmerged. `uds_windows` 1.2.1 is blocking-only;
  Azure's `tokio-uds-windows` was never published and its repo is archived.
- Loopback TCP: the only documented Windows loopback restriction is for
  UWP/AppContainer. Peer PID is a non-atomic scan on Windows
  (`GetExtendedTcpTable`), blocked by `PTRACE_MODE_READ_FSCREDS` on Linux, and
  an all-processes `libproc` walk on macOS. Rust's std cannot set a Windows file
  ACL.
- `tokio::signal::windows` provides `ctrl_c`, `ctrl_break`, `ctrl_close`,
  `ctrl_logoff`, `ctrl_shutdown` under the `signal` feature.

**Wire format**

- `rmp_serde::to_vec` "uses compact representation, structs are serialized as
  arrays"; `to_vec_named` serializes "as a map". **Enum variants are encoded by
  name, not index** — read from rmp-serde's source; its own documentation says
  the opposite, which upstream issue #327 acknowledges as a doc bug.
- `bincode` is unmaintained — **RUSTSEC-2025-0141**, no patched version.
  `ciborium` 0.2.2 has had no release since Jan 2024.
- postcard's own spec puts forwards/backwards compatibility "outside of the
  scope".
- `#[serde(other)]` is "only allowed on a unit variant inside of an internally
  tagged or adjacently tagged enum" — so no catch-all on default
  externally-tagged enums.

**Storage & paths**

- `rusqlite` 0.40.2 bundles SQLite 3.53.2 via `cc` with pregenerated bindings
  (no bindgen/Clang), MSVC + GNU in CI. **This weakened one of my own arguments
  and is recorded rather than dropped:** the C build is not a real obstacle,
  because the MSVC toolchain comes with the Rust host we're taking anyway. D3's
  case against SQLite rests on migration churn alone.
- `redb` 4.3.0 (2026-09-15), **4 open issues**, pure Rust, stable file format,
  `windows-latest` in CI, locking via std `File::try_lock` → `LockFileEx`.
- `sled`: no stable release since 2021, 1.0 never shipped; its own README still
  says to use SQLite if reliability matters. `fjall`: "a single database may not
  be loaded in parallel from separate processes", and no Windows support
  statement anywhere.
- `directories` 6.0.0 (Jan 2025), **GitHub repo archived**, moved to Codeberg.
  `data_dir()` = `%APPDATA%` roaming, `data_local_dir()` = `%LOCALAPPDATA%`;
  `state_dir()` / `runtime_dir()` are `None` on Windows **and** macOS; on macOS
  `config_dir() == data_dir()`.
- `std::fs::rename` on Windows 10 1607+ behaves as on Unix.

**Process & git**

- `DETACHED_PROCESS` alone gives both no-window and survive-terminal-close;
  `CREATE_NO_WINDOW` is documented as **ignored** alongside it.
  `CREATE_BREAKAWAY_FROM_JOB` is conditional on the enclosing job allowing it.
  No usable cross-platform detach crate exists; `daemonize` is Unix-only.
- MS warns against `GetExitCodeProcess` for liveness (the `STILL_ACTIVE` / 259
  ambiguity). A held process `HANDLE` prevents PID reuse.
- `gix` 0.87.1 lists worktrees but cannot create them — crate-status unchecked,
  issue #2596 closed, PR #2601 closed unmerged, PR #2977 open WIP. `gix` on
  Windows is effectively pure Rust (`zlib-rs`, no `libz-sys`).
- `git2` 0.21.0 **does** have full worktree CRUD via `Repository::worktree()` —
  **this corrects an earlier draft** that called libgit2's support thin. It
  costs a `cc` build of libgit2 plus unconditional `libz-sys`.
- This machine: git 2.53.0 present; **no Rust toolchain and no MSVC compiler
  installed**.

**Asserted but NOT verified — check before relying on:**

- Whether a *different standard user* can open a **write** handle to a
  default-DACL pipe. Everyone-gets-read is documented; write denial is inferred
  from the access-rights table.
- Whether Windows Terminal / VS Code actually place children in kill-on-close
  Job objects — no primary source either way. Test with `IsProcessInJob`.
- That a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is the right
  subtree-kill mechanism (Layer 1's problem, flagged at the seam).
- ~~Process-spawn cost per hook event on Windows (D6).~~ **Moot (2026-09-24).** The number was the
  cost of a spawn per hook, on the assumption that hooks shell out to a CLI of ours. They post over
  HTTP to a loopback listener instead (L4 D1, verified live at M4.1), so there is no spawn to
  measure. What D6 was protecting against — a second IPC surface with its own auth — was answered
  by a token per agent rather than by avoiding the port.
- Neither `gix` nor `git2` was actually compiled on Windows; toolchain claims
  are read off `Cargo.toml` / `build.rs` / READMEs.
- Microsoft documents no default ACLs for `C:\Users\<user>`. The "other standard
  users cannot read `%LOCALAPPDATA%`" finding is one empirical `icacls` run on
  this box and may differ on domain-joined or roaming-profile machines.
