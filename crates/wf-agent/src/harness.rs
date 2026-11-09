//! What a harness is, and how a launch is spelled.
//!
//! Every launch behaviour is **data** — which flag carries the model, whether
//! resume is a flag or a subcommand — so that adding a CLI never needs a new
//! match arm (L4 D5, and the one thing nebula's `harness.rs` gets exactly
//! right). What nebula wraps around that idea is cut: no per-CLI model
//! catalogue (they rot in weeks; let the user type a string and validate
//! nothing), no `ModelSpec`/`EffortSpec`/`ResumeSpec` types for four flags, and
//! no config merging, because Josh answered "Claude Code only" and the overview
//! cut M4.6 with it.
//!
//! **Be honest about the limit:** launching is data; *status* is not. A harness
//! with no hook dialect gets process-level status only. There is one dialect
//! and one harness, and the seam is written so a second is additive.
//!
//! The load-bearing part on this machine is [`resolve`]. `Command::new("claude")`
//! does not work on Windows: the npm install is `claude.cmd` beside an
//! extensionless shell script that `CreateProcess` cannot run, and Windows only
//! ever appends `.exe`. So Layer 4 walks `PATH` itself, respects `PATHEXT`, and
//! hands Layer 1 an absolute path — which is also what keeps a shell out of the
//! launch path entirely.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A CLI we can launch and supervise.
#[derive(Clone, Copy, Debug)]
pub struct Harness {
    pub id: &'static str,
    pub label: &'static str,
    /// Resolved through `PATH` at launch, never handed to a shell.
    pub program: &'static str,
    /// `None` on any of these means the CLI cannot do that thing, and the
    /// matching field of a [`Plan`] is dropped rather than guessed at.
    pub session_id_flag: Option<&'static str>,
    pub settings_flag: Option<&'static str>,
    pub name_flag: Option<&'static str>,
    pub model_flag: Option<&'static str>,
    pub effort_flag: Option<&'static str>,
    pub permission_mode_flag: Option<&'static str>,
    pub resume_flag: Option<&'static str>,
    /// The flag that names one of the agents a folder defines, so the session
    /// is that agent rather than the CLI's plain self. `None` drops a plan's
    /// agent like any other flag this CLI lacks.
    pub agent_flag: Option<&'static str>,
    /// Whether a positional prompt may follow a `--` separator. Without it the
    /// first prompt has to be typed in after the session is up.
    pub positional_prompt: bool,
    /// Whether this CLI stops and asks about a directory it has not seen
    /// before. Data rather than a match arm for the same reason every other
    /// field here is (L4 D5) — and, more pointedly, so that a harness a test
    /// invents never reaches [`crate::trust`] and edits the machine it is
    /// running on.
    pub asks_about_new_directories: bool,
    /// Anything else this CLI always wants, in front of the flags above.
    pub extra_args: &'static [&'static str],
}

/// The only harness v1 has.
pub const CLAUDE_CODE: Harness = Harness {
    id: "claude",
    label: "Claude Code",
    program: "claude",
    session_id_flag: Some("--session-id"),
    settings_flag: Some("--settings"),
    name_flag: Some("--name"),
    model_flag: Some("--model"),
    effort_flag: Some("--effort"),
    permission_mode_flag: Some("--permission-mode"),
    resume_flag: Some("--resume"),
    agent_flag: Some("--agent"),
    positional_prompt: true,
    // Every worktree we cut is a directory it has not seen (T3).
    asks_about_new_directories: true,
    extra_args: &[],
};

/// Permission modes worth naming. [`AUTO`] is what this app launches with
/// (Josh, 2026-10-05, after [`ACCEPT_EDITS`] since 2026-09-24, which itself
/// reversed the answer of the day before): the CLI's own auto mode, where it
/// does more without asking. The status machine handles any of them, and the
/// difference is per launch rather than per build.
///
/// [`BYPASS`] is kept named because it is the other real answer, but note what
/// T3 found: the CLI will not enter it without a person accepting a
/// full-screen disclaimer once per account, and nothing in this app can answer
/// one. A launch that wants it has to have been accepted by hand first.
pub const BYPASS: &str = "bypassPermissions";
pub const ACCEPT_EDITS: &str = "acceptEdits";
pub const AUTO: &str = "auto";

/// **What this app launches with, said once.** Starting a task and picking one
/// up again are two code paths, and until 2026-09-25 they were two literals:
/// starting asked for [`ACCEPT_EDITS`] and resuming asked for [`BYPASS`], so a
/// resumed session met the full-screen disclaimer T3 is about and stopped
/// there, on a modal nothing in this app can answer. Confirmed by hand.
///
/// So the freedoms are not a per-call-site decision any more. They live on
/// [`Plan`]'s default, which both paths build from, and a launch that wants
/// something else has to say so deliberately rather than by forgetting.
pub const LAUNCH_MODE: &str = AUTO;

/// **The model this app launches with, whatever the project says** (Josh,
/// 2026-10-12). A project's own settings can name a default model; the
/// `--model` flag outranks it, so every session this app starts is on Opus.
/// The alias rather than a dated id, so it follows the newest Opus without a
/// rebuild. Carried on [`Plan`]'s default for the same reason as
/// [`LAUNCH_MODE`]: both launch paths build from there.
pub const LAUNCH_MODEL: &str = "opus";

/// Flags that **skip hooks entirely**, which silently blinds the status dot.
/// Nothing offers them today; the list exists because the day something does,
/// the symptom is a grey row nobody can explain.
pub const BLINDING: &[&str] = &["--bare", "--safe-mode"];

/// What to launch, in the caller's terms rather than in flags.
///
/// Its [`Default`] is not an empty one: it carries [`LAUNCH_MODE`], because
/// the freedoms an agent is launched with are a property of this app rather
/// than of the call site that happens to be spelling the launch.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The UUID we minted. Ours from before the process starts (L4 D3).
    pub session_id: String,
    /// The per-session settings file carrying the hook channel (L4 D4).
    pub settings: Option<PathBuf>,
    /// What the row is called. The CLI is told, so its own title agrees.
    pub name: String,
    /// The first thing to ask it. Empty leaves it at its prompt.
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The freedoms to ask for. Defaulted to [`LAUNCH_MODE`]; `None` launches
    /// without the flag at all, which leaves the CLI on its own default.
    ///
    /// **`Some("")` is the same as `None`** — [`Harness::launch`] drops an
    /// empty value, like every other flag here. Worth knowing because it is
    /// the one way round the single source of truth that leaves no trace: no
    /// flag in the argv, and so nothing on the row either. Nothing does this
    /// today, and a launch that wants the CLI's own default should say `None`
    /// and mean it.
    pub permission_mode: Option<String>,
    /// Continue the session with `session_id` rather than start it.
    pub resume: bool,
    /// The agent to be (`hanz`), or `None` for the CLI's plain self. **Said on
    /// a resume too**: checked against the CLI (2.1.321), picking a
    /// conversation up without it brings back the conversation and not the
    /// agent, even though the transcript records which agent it was.
    pub agent: Option<String>,
}

impl Default for Plan {
    /// Everything empty **except the freedoms and the model**, which are this
    /// app's rather than this call's. Both launch paths build from here, which is what
    /// stops them drifting apart again.
    fn default() -> Plan {
        Plan {
            session_id: String::new(),
            settings: None,
            name: String::new(),
            prompt: String::new(),
            model: Some(LAUNCH_MODEL.to_string()),
            effort: None,
            permission_mode: Some(LAUNCH_MODE.to_string()),
            resume: false,
            agent: None,
        }
    }
}

/// An argv, resolved: an absolute program, and the arguments for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl Harness {
    /// Build the argv. Fails only when the program cannot be found.
    ///
    /// On the way past it says in the log, **once per process and never as a
    /// failure**, if the CLI on this machine is not the build this app's
    /// findings were read off (T22). Here because this is where the program's
    /// path is already known, and a daemon that launches nothing has nothing
    /// to say; after the first launch it costs one atomic load.
    pub fn launch(&self, plan: &Plan) -> io::Result<Launch> {
        let program = resolve(self.program)?;
        crate::known::say_once(self, &program);
        let mut args: Vec<String> = self.extra_args.iter().map(|a| a.to_string()).collect();

        let mut flag = |name: Option<&str>, value: Option<&str>| {
            if let (Some(name), Some(value)) = (name, value) {
                if !value.is_empty() {
                    args.push(name.to_string());
                    args.push(value.to_string());
                }
            }
        };
        if plan.resume {
            flag(self.resume_flag, Some(&plan.session_id));
        } else {
            flag(self.session_id_flag, Some(&plan.session_id));
        }
        flag(self.settings_flag, plan.settings.as_deref().and_then(text));
        flag(self.name_flag, Some(&plan.name));
        flag(self.model_flag, plan.model.as_deref());
        flag(self.effort_flag, plan.effort.as_deref());
        flag(self.permission_mode_flag, plan.permission_mode.as_deref());
        flag(self.agent_flag, plan.agent.as_deref());

        // After a separator, so a prompt that begins with a dash is a prompt
        // rather than an unknown flag. Checked against the CLI: it takes the
        // separator, and the prompt through it.
        if self.positional_prompt && !plan.prompt.trim().is_empty() {
            args.push("--".to_string());
            args.push(plan.prompt.clone());
        }
        Ok(Launch { program, args })
    }

    /// Whether this CLI is on the machine at all.
    pub fn installed(&self) -> bool {
        resolve(self.program).is_ok()
    }

    /// The freedoms an argv really asks for, read back out of the argv.
    ///
    /// Read back rather than remembered, because the row that shows this
    /// should say what the CLI was told and not what we meant to tell it: a
    /// harness with no permission-mode flag drops the plan's mode on the
    /// floor, and there the honest answer is `None` — nothing to show.
    ///
    /// **Backwards, and only over the flags [`Harness::launch`] wrote.** An
    /// argv is not a map: a session named after a prompt of `--permission-mode`
    /// puts that text in it as a *value*, and a forward search would read the
    /// real flag that follows as the mode. The separator ends the span,
    /// because everything past it is the person's own words. Backwards also
    /// resolves a repeated flag to the last, which is how a CLI reads one.
    ///
    /// One corner is left and is not worth more code: a launch that asks for
    /// no mode at all, under a name that is exactly the flag's spelling,
    /// reports that name's neighbour. Nothing in this app asks for no mode.
    pub fn permission_mode_of(&self, launch: &Launch) -> Option<String> {
        value_of(self.permission_mode_flag?, launch)
    }

    /// The model a launch asked for, read back out of its argv the same way
    /// and for the same reasons as [`Harness::permission_mode_of`]. What a
    /// session's row says until its first reply names the model that wrote it.
    pub fn model_of(&self, launch: &Launch) -> Option<String> {
        value_of(self.model_flag?, launch)
    }
}

/// The value after the last `flag` before the `--` that ends the flags.
fn value_of(flag: &str, launch: &Launch) -> Option<String> {
    let flags = launch
        .args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(launch.args.len());
    let at = launch.args[..flags].iter().rposition(|arg| arg == flag)?;
    launch.args.get(at + 1).filter(|_| at + 1 < flags).cloned()
}

/// A settings path as an argument.
fn text(p: &Path) -> Option<&str> {
    p.to_str()
}

/// How long a resolution is trusted. Minutes, not for ever: nvm moves the shim
/// between node versions, and a path cached at boot outlives the file.
const CACHE: Duration = Duration::from_secs(300);

fn cache() -> &'static Mutex<HashMap<String, (PathBuf, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (PathBuf, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Find `program` on `PATH`, as the operating system would — except that on
/// Windows we do the part `CreateProcess` will not.
pub fn resolve(program: &str) -> io::Result<PathBuf> {
    if program.contains('/') || program.contains('\\') {
        let path = PathBuf::from(program);
        return path
            .is_file()
            .then_some(path)
            .ok_or_else(|| missing(program));
    }
    if let Some((path, at)) = cache().lock().expect("resolve cache").get(program) {
        if at.elapsed() < CACHE {
            return Ok(path.clone());
        }
    }
    let found = search(program).ok_or_else(|| missing(program))?;
    cache()
        .lock()
        .expect("resolve cache")
        .insert(program.to_string(), (found.clone(), Instant::now()));
    Ok(found)
}

fn missing(program: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{program} is not on PATH; install it, or put it there"),
    )
}

fn search(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for candidate in candidates(&dir, program) {
            if runnable(&candidate) {
                return Some(through_shim(candidate));
            }
        }
    }
    None
}

/// Follow an npm shim to the program it actually runs.
///
/// **This is the second half of the Windows launcher trap, and it cost a live
/// run to find.** Resolving `claude` to `claude.cmd` is not enough: a batch file
/// cannot be executed directly, so Windows runs it through `cmd.exe /c <command
/// line>` — and `cmd` strips the outer quotes off a line that begins with one
/// and does not end with one, which is every launch that has arguments. The
/// path then breaks at its first space and the session dies instantly with
/// `'C:\Program' is not recognized as an internal or external command`.
///
/// The shim itself says where to go. npm writes a single line naming the real
/// program relative to `%dp0%` — for Claude Code an ordinary `.exe`, which
/// `CreateProcess` runs with no shell, no quoting and no `cmd` in between. That
/// is the launch we want anyway; the shim was never more than a signpost.
#[cfg(windows)]
fn through_shim(path: PathBuf) -> PathBuf {
    let is_batch = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !is_batch {
        return path;
    }
    let Ok(script) = std::fs::read_to_string(&path) else {
        return path;
    };
    let Some(dir) = path.parent() else {
        return path;
    };
    // Every quoted `%dp0%`-relative path in the file, last first: npm puts the
    // program on the last line that names one.
    let pointed_at = script
        .split('"')
        .filter_map(|token| {
            let rest = token
                .strip_prefix("%dp0%")
                .or_else(|| token.strip_prefix("%~dp0"))?;
            let real = dir.join(rest.trim_start_matches(['\\', '/']).replace('\\', "/"));
            // Only something Windows can start on its own. A shim that runs a
            // script through an interpreter needs an argv we are not building
            // here, and the batch file — quoting hazard and all — is still a
            // better answer than a path nothing can execute.
            let startable = real
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"));
            (startable && !is_interpreter(&real) && real.is_file()).then_some(real)
        })
        .next_back();
    pointed_at.unwrap_or(path)
}

/// Whether following a shim to this program would lose the argument that makes
/// it do anything.
///
/// The npm shim for a package with no native binary reads
/// `"%dp0%\node.exe"  "%dp0%\node_modules\<pkg>\cli.js" %*`, and on this machine
/// `node.exe` really does sit beside the shims — so the naive rule "take the
/// last `%dp0%`-relative executable" resolves to the interpreter and drops the
/// script, and the launch becomes `node.exe --session-id …`, which node refuses
/// with nothing anybody can act on. Claude Code ships a real binary today; the
/// shim it ships tomorrow, or the second harness, may not.
#[cfg(windows)]
fn is_interpreter(path: &Path) -> bool {
    const INTERPRETERS: &[&str] = &[
        "node",
        "python",
        "python3",
        "pythonw",
        "deno",
        "bun",
        "ruby",
        "perl",
        "php",
        "pwsh",
        "powershell",
        "wscript",
        "cscript",
    ];
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|stem| INTERPRETERS.contains(&stem.as_str()))
}

#[cfg(not(windows))]
fn through_shim(path: PathBuf) -> PathBuf {
    path
}

/// What to try in one directory, in order.
#[cfg(windows)]
fn candidates(dir: &Path, program: &str) -> Vec<PathBuf> {
    // Only ever with an extension. The extensionless `claude` beside the shim
    // is a shell script, and running it is what fails with "is not recognized
    // as an internal or external command" — the trap this function exists for.
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    pathext
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| dir.join(format!("{program}{}", ext.to_ascii_lowercase())))
        .collect()
}

#[cfg(not(windows))]
fn candidates(dir: &Path, program: &str) -> Vec<PathBuf> {
    vec![dir.join(program)]
}

#[cfg(windows)]
fn runnable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(not(windows))]
fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            session_id: "11111111-2222-4333-8444-555555555555".into(),
            settings: Some(PathBuf::from("C:/state/hooks.json")),
            name: "fix the tree".into(),
            prompt: "fix the tree".into(),
            ..Plan::default()
        }
    }

    /// A harness whose program is certainly there, so the spelling can be
    /// tested on a machine with no Claude Code on it.
    fn local() -> Harness {
        let mut harness = CLAUDE_CODE;
        harness.program = if cfg!(windows) { "cmd" } else { "sh" };
        // **And it is not called `claude` either.** A shell is not Claude
        // Code, so nothing is recorded against it and [`crate::known`] leaves
        // it alone — the same reason `asks_about_new_directories` is data: a
        // harness a test invented must never reach out to the machine the
        // test is running on.
        harness.id = "test";
        harness
    }

    fn args(harness: &Harness, plan: &Plan) -> Vec<String> {
        harness.launch(plan).expect("a program that exists").args
    }

    #[test]
    fn the_argv_says_who_we_are_and_where_the_hooks_go() {
        let args = args(&local(), &plan());
        let at = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .map(|i| args[i + 1].clone())
        };
        assert_eq!(
            at("--session-id").as_deref(),
            Some("11111111-2222-4333-8444-555555555555")
        );
        assert_eq!(at("--settings").as_deref(), Some("C:/state/hooks.json"));
        assert_eq!(at("--name").as_deref(), Some("fix the tree"));
        assert_eq!(at("--permission-mode").as_deref(), Some(LAUNCH_MODE));
    }

    /// **Opus, over whatever the project's settings name.** The flag is what
    /// outranks a project default, so a plan nobody edited has to carry it —
    /// starting and resuming alike.
    #[test]
    fn the_model_a_launch_asked_for_is_read_back_out_of_it() {
        let launch = local().launch(&Plan::default()).unwrap();
        assert_eq!(local().model_of(&launch).as_deref(), Some(LAUNCH_MODEL));
    }

    /// **An agent project's sessions are that agent, picked up again too.**
    /// The CLI does not bring the agent back on a resume by itself, so a
    /// resume that dropped the flag would reopen Hanz's conversation as plain
    /// Claude.
    #[test]
    fn an_agent_is_named_on_a_start_and_on_a_resume() {
        for resume in [false, true] {
            let mut plan = plan();
            plan.resume = resume;
            plan.agent = Some("hanz".into());
            let args = args(&local(), &plan);
            let flags = args.iter().position(|a| a == "--").unwrap_or(args.len());
            let at = args[..flags].iter().position(|a| a == "--agent");
            assert_eq!(at.map(|i| args[i + 1].as_str()), Some("hanz"), "{args:?}");
        }
        assert!(!args(&local(), &plan()).iter().any(|a| a == "--agent"));
    }

    #[test]
    fn every_launch_asks_for_opus() {
        assert_eq!(LAUNCH_MODEL, "opus");
        for resume in [false, true] {
            let mut plan = plan();
            plan.resume = resume;
            let args = args(&local(), &plan);
            let at = args.iter().position(|a| a == "--model");
            assert_eq!(
                at.map(|i| args[i + 1].as_str()),
                Some(LAUNCH_MODEL),
                "{args:?}"
            );
        }
    }

    /// **`bypassPermissions` is not a preference, it is a wall.**
    ///
    /// Everything else here is written against [`LAUNCH_MODE`], which makes it
    /// all blind to what `LAUNCH_MODE` *is*: point it at [`BYPASS`] and the
    /// suite stays green while every launch in the app stops dead on a
    /// full-screen disclaimer that nothing here can accept (T3, watched by
    /// hand twice). So one assertion pins the value, and it is this one.
    ///
    /// Changing it is not forbidden — [`ACCEPT_EDITS`] was itself a reversal,
    /// and [`AUTO`] replaced it — but it has to be done on purpose, with the
    /// person who will have to answer that dialog in the room.
    #[test]
    fn the_app_never_launches_with_the_mode_nothing_can_answer() {
        assert_eq!(LAUNCH_MODE, AUTO);
        assert_ne!(LAUNCH_MODE, BYPASS);
    }

    /// **A plan nobody edited still asks for this app's freedoms.** Which is
    /// what stops a second launch path — resume was one, and asked for
    /// `bypassPermissions` until 2026-09-25 — from quietly asking for
    /// something else.
    ///
    /// What it does *not* do is pin the value; that is the test above.
    #[test]
    fn the_freedoms_come_with_the_plan_rather_than_from_the_call_site() {
        assert_eq!(
            Plan::default().permission_mode.as_deref(),
            Some(LAUNCH_MODE)
        );
        assert!(args(&local(), &Plan::default()).contains(&LAUNCH_MODE.to_string()));
    }

    /// A launch can still be told to ask for something else on purpose — the
    /// live cancel probe does, and that is what the seam is for.
    ///
    /// Half of a pair with the test below: this one fails if reading the mode
    /// back always answers `None`, and that one fails if it always answers
    /// something. Neither is coverage on its own.
    #[test]
    fn a_plan_that_says_otherwise_is_obeyed() {
        let mut plan = plan();
        plan.permission_mode = Some(BYPASS.into());
        let launch = local().launch(&plan).expect("a program that exists");
        assert_eq!(local().permission_mode_of(&launch).as_deref(), Some(BYPASS));
    }

    /// What the row shows is read back out of the argv, so a CLI that was
    /// never told has nothing to show rather than what we meant to tell it.
    ///
    /// The other half of the pair above.
    #[test]
    fn a_harness_with_no_such_flag_reports_no_freedoms() {
        let mut harness = local();
        harness.permission_mode_flag = None;
        let launch = harness.launch(&plan()).expect("a program that exists");
        assert_eq!(harness.permission_mode_of(&launch), None);
    }

    /// **A name that is spelled like the flag is still only a name.**
    ///
    /// Reachable today: a session is named after its first prompt, so a prompt
    /// of `--permission-mode` puts that text in the argv twice over — once as
    /// the name's value, once as the real flag. Read forwards, the first hit
    /// is the name's, and the row would show `--permission-mode` as the mode.
    #[test]
    fn a_name_that_looks_like_the_flag_is_not_read_as_one() {
        let mut plan = plan();
        plan.name = "--permission-mode".into();
        let launch = local().launch(&plan).expect("a program that exists");
        assert_eq!(
            local().permission_mode_of(&launch).as_deref(),
            Some(LAUNCH_MODE)
        );
    }

    /// And a repeated flag resolves to the last, which is how every CLI reads
    /// one and the opposite of a forward search.
    #[test]
    fn a_flag_said_twice_means_the_last_one() {
        let mut plan = plan();
        // No prompt, so there is no separator and the second flag is still
        // inside the span `launch` wrote. Past the separator it would not be a
        // flag at all, which is the test below.
        plan.prompt = String::new();
        let mut launch = local().launch(&plan).expect("a program that exists");
        launch.args.push("--permission-mode".into());
        launch.args.push("plan".into());
        assert_eq!(local().permission_mode_of(&launch).as_deref(), Some("plan"));
    }

    /// The prompt is the person's own words and is never read as an argv.
    #[test]
    fn a_prompt_spelled_like_the_flag_is_not_read_as_one() {
        let mut plan = plan();
        plan.prompt = "--permission-mode".into();
        let launch = local().launch(&plan).expect("a program that exists");
        assert_eq!(
            local().permission_mode_of(&launch).as_deref(),
            Some(LAUNCH_MODE)
        );
    }

    #[test]
    fn the_prompt_goes_last_and_behind_a_separator() {
        let args = args(&local(), &plan());
        assert_eq!(&args[args.len() - 2..], ["--", "fix the tree"]);
    }

    #[test]
    fn a_prompt_that_looks_like_a_flag_is_still_a_prompt() {
        let mut plan = plan();
        plan.prompt = "--help me instead".into();
        let args = args(&local(), &plan);
        assert_eq!(args.last().map(String::as_str), Some("--help me instead"));
        assert_eq!(args[args.len() - 2], "--");
    }

    #[test]
    fn nothing_empty_reaches_the_argv() {
        let mut plan = plan();
        plan.prompt = "   ".into();
        plan.settings = None;
        plan.name = String::new();
        let args = args(&local(), &plan);
        assert!(!args.contains(&"--".to_string()), "{args:?}");
        assert!(!args.contains(&"--settings".to_string()), "{args:?}");
        assert!(!args.contains(&"--name".to_string()), "{args:?}");
    }

    #[test]
    fn resuming_uses_the_id_we_minted_rather_than_starting_a_new_one() {
        let mut plan = plan();
        plan.resume = true;
        let args = args(&local(), &plan);
        assert!(args.contains(&"--resume".to_string()), "{args:?}");
        assert!(!args.contains(&"--session-id".to_string()), "{args:?}");
    }

    #[test]
    fn what_a_cli_always_wants_comes_first() {
        let mut harness = local();
        harness.extra_args = &["--always"];
        assert_eq!(args(&harness, &plan())[0], "--always");
    }

    #[test]
    fn a_harness_that_cannot_do_a_thing_simply_does_not_say_it() {
        let mut harness = local();
        harness.name_flag = None;
        harness.positional_prompt = false;
        let args = args(&harness, &plan());
        assert!(!args.contains(&"--name".to_string()), "{args:?}");
        assert!(!args.contains(&"fix the tree".to_string()), "{args:?}");
    }

    #[test]
    fn resolving_finds_something_every_machine_has() {
        let found = resolve(if cfg!(windows) { "cmd" } else { "sh" }).expect("a shell exists");
        assert!(found.is_absolute(), "{found:?}");
        assert!(found.is_file(), "{found:?}");
        if cfg!(windows) {
            let name = found.file_name().unwrap_or_default().to_string_lossy();
            assert!(name.contains('.'), "windows needs an extension: {name}");
        }
    }

    #[test]
    fn a_program_nobody_has_says_so_in_words() {
        let e = resolve("wf-no-such-program-anywhere").expect_err("nothing to find");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(e.to_string().contains("PATH"), "{e}");
    }

    #[cfg(windows)]
    #[test]
    fn a_shim_is_followed_to_the_program_it_runs() {
        // What `claude.cmd` looks like on this machine, in miniature. Following
        // it is what keeps `cmd.exe` — and its quote stripping — out of the
        // launch entirely.
        let dir = std::env::temp_dir().join(format!("wf-shim-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("a temp directory");
        let real = bin.join("thing.exe");
        std::fs::write(&real, b"not really a program").expect("the target");
        let shim = dir.join("thing.cmd");
        std::fs::write(
            &shim,
            r#"@ECHO off
SETLOCAL
CALL :find_dp0
"%dp0%\bin\thing.exe"   %*
"#,
        )
        .expect("the shim");

        assert_eq!(through_shim(shim.clone()), real);

        // A shim pointing at something Windows cannot start on its own is left
        // alone: the batch file is still the better answer.
        let script = dir.join("scripted.cmd");
        std::fs::write(&script, r#""%dp0%\bin\thing.js" %*"#).expect("the shim");
        std::fs::write(bin.join("thing.js"), b"//").expect("the target");
        assert_eq!(through_shim(script.clone()), script);

        // And the shape that nearly caught us: npm's shim for a package with no
        // native binary names the interpreter *and* the script, and node.exe
        // really does sit beside the shims on this machine. Following it to
        // node alone would drop the script and launch `node --session-id …`.
        std::fs::write(bin.join("node.exe"), b"not really node").expect("an interpreter");
        let interpreted = dir.join("interpreted.cmd");
        std::fs::write(
            &interpreted,
            "IF EXIST \"%dp0%\\bin\\node.exe\" (\r\n  SET \"_prog=%dp0%\\bin\\node.exe\"\r\n)\r\n\
             \"%_prog%\"  \"%dp0%\\bin\\thing.js\" %*\r\n",
        )
        .expect("the shim");
        assert_eq!(
            through_shim(interpreted.clone()),
            interpreted,
            "an interpreter is not the program"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_is_taken_as_given() {
        let shell = resolve(if cfg!(windows) { "cmd" } else { "sh" }).expect("a shell");
        let again = resolve(&shell.to_string_lossy()).expect("the same file by path");
        assert_eq!(shell, again);
    }
}
