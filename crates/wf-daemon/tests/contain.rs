//! Ending a session ends everything it started (L1 M1.2, D6).
//!
//! The demonstration the milestone asked for, as a test rather than as an
//! afternoon: spawn a child that spawns a grandchild which outlives it, end the
//! session, and watch the grandchild go. It is the same shape on both
//! platforms and it is the whole reason a session is held in a job object on
//! Windows and a process group on unix.
//!
//! The grandchild is deliberately one that survives the polite path — it
//! ignores the interrupt and the hangup, the way a backgrounded process is
//! entitled to — so what this proves is the hold and not the courtesy.
//!
//! The third test is the one that could not be written with the library alone:
//! a real daemon, killed outright, must take its sessions' trees with it. That
//! is the kill-on-close half of the job object, and nothing about it is
//! exercised by a tidy shutdown, which terminates the job by hand.
//!
//! **Four of the tests here are Windows only**, because what they are about
//! is: the handle whose closing ends a process group has no unix equivalent,
//! and neither does the assign-after-spawn window (T16). With two elsewhere
//! that is six in the workspace, and nothing is unix-only — so the suite
//! counts differently per platform. As of 2026-09-25 it is 445 here and 440 on
//! the Ubuntu, and a count quoted without its platform means little.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::timeout;

use wf_daemon::contain::alive;
use wf_daemon::session::Spawn;
use wf_daemon::Daemon;

/// Long enough for the slowest thing any of these waits on, on a runner
/// rather than on a desk: a daemon coming up on a pipe, a shell reaching a
/// prompt, WMI answering, and a process tree dying. Measured at 27.2s of a
/// 30s budget under load, which is not a budget, so it is doubled — the cost
/// of a bigger one is paid only by a test that was going to fail anyway.
const PATIENCE: Duration = Duration::from_secs(60);

/// How long to leave between asking Windows the same question twice.
///
/// Every ask starts a `powershell.exe` with a WMI query behind it, which
/// together cost a good part of a second. Asking again 50ms later — which is
/// what this did when it was written — cannot make the answer come sooner and
/// does put a queue of process starts on a machine that is already the reason
/// the answer is late.
#[cfg(windows)]
const BETWEEN_ASKS: Duration = Duration::from_millis(500);

/// Shorten the grace every stop waits out. The escalation is the same; what
/// changes is that a test which is about containment does not spend most of
/// its time being polite.
fn hurry() {
    std::env::set_var("WORKFLOW_GRACE_MS", "400");
}

/// A file of this test's own, gone before it starts and after it ends.
fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("workflow-{name}-{}.pid", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// What to run to start a grandchild that outlives its parent and writes its
/// own process id to `pidfile`, as a program and its arguments.
fn grandchild_maker(pidfile: &Path) -> (String, Vec<String>) {
    let pid = pidfile.display().to_string();
    if cfg!(windows) {
        // `Start-Process` is a launch of its own rather than a pipeline child,
        // so the grandchild is not tied to this shell's lifetime and does not
        // die with it — which is exactly the leak the job object is for.
        let script = format!(
            "$p = Start-Process -PassThru -WindowStyle Hidden powershell \
             -ArgumentList '-NoProfile','-Command','Start-Sleep 300'; \
             Set-Content -Path '{pid}' -Value $p.Id; Start-Sleep 300"
        );
        (
            "powershell.exe".to_string(),
            vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                script,
            ],
        )
    } else {
        // Asynchronous, so the shell sets the child's interrupt to ignored,
        // and the trap adds the hangup; `exec` keeps both dispositions on the
        // program that replaces the shell. So the grandchild survives
        // everything but the force, which is the leg under test.
        let script =
            format!("sh -c 'trap \"\" HUP INT; echo $$ > {pid}; exec sleep 300' & sleep 300");
        ("/bin/sh".to_string(), vec!["-c".to_string(), script])
    }
}

fn starts_a_grandchild(cwd: &Path, pidfile: &Path) -> Spawn {
    let (program, args) = grandchild_maker(pidfile);
    Spawn {
        program: program.into(),
        args,
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// The pid the grandchild wrote down, once it has written it.
async fn grandchild(pidfile: &Path) -> u32 {
    timeout(PATIENCE, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(pidfile) {
                // Windows writes it as UTF-16 or with a trailing newline
                // depending on the shell; either way the digits are the answer.
                let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                if let Ok(pid) = digits.parse::<u32>() {
                    return pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no grandchild pid in {}", pidfile.display()))
}

/// The worker the shim started, once it exists.
///
/// Asked of Windows rather than written down by the worker itself: the shim is
/// `cmd /c powershell …`, and threading a pidfile through two more layers of
/// quoting would make the fixture harder to read than the query. Filtered by
/// name because a `cmd` given a console of its own also gets a `conhost.exe`
/// child, and that one is not what this test is about.
#[cfg(windows)]
async fn worker_under(shim: u32) -> u32 {
    let query = format!(
        "(Get-CimInstance Win32_Process -Filter \
         \"ParentProcessId={shim} AND Name='powershell.exe'\").ProcessId"
    );
    timeout(PATIENCE, async {
        loop {
            // On a blocking thread, because starting a process and waiting on
            // it is one: made on the runtime, it would stop the `timeout`
            // around this from being able to fire while it ran, so a query
            // that hung would take the whole budget and report as patience
            // rather than as a hang.
            let asking = query.clone();
            let asked = tokio::task::spawn_blocking(move || {
                std::process::Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command", &asking])
                    .output()
            })
            .await;
            if let Ok(Ok(answer)) = asked {
                let digits: String = String::from_utf8_lossy(&answer.stdout)
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect();
                if let Ok(pid) = digits.parse::<u32>() {
                    return pid;
                }
            }
            tokio::time::sleep(BETWEEN_ASKS).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("nothing running under {shim}"))
}

async fn until_gone(pid: u32) {
    timeout(PATIENCE, async {
        while alive(pid) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{pid} is still running"));
}

#[tokio::test]
async fn ending_a_session_ends_what_its_child_started() {
    hurry();
    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("grandchild");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let session = daemon
        .start_session(project, "nested", &starts_a_grandchild(&cwd, &pidfile))
        .expect("spawn");

    let grandchild = grandchild(&pidfile).await;
    assert!(alive(grandchild), "the grandchild is running to begin with");

    let held = daemon.session(session).expect("the session");
    tokio::task::spawn_blocking(move || held.stop())
        .await
        .expect("stopping finishes");
    // Nothing to wait for: stopping does not return until the tree is quiet,
    // which is the promise `reclaim` leans on when it removes the directory
    // those processes were sitting in.
    assert!(!alive(grandchild), "the grandchild went with the session");

    // And a session we ended reports no exit code, rather than whatever number
    // the platform attaches to a process it was told to terminate.
    let ended = daemon.session(session).expect("the row's session");
    let code = timeout(PATIENCE, async {
        loop {
            if let Some(code) = ended.exit() {
                return code;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the exit is recorded");
    assert_eq!(code, None, "we ended it; there is no code to report");
    let _ = std::fs::remove_file(&pidfile);
}

/// The same guarantee from the other end: the daemon going away takes every
/// session's whole process tree with it, not just the children it spawned.
#[tokio::test]
async fn a_daemon_stopping_leaves_no_grandchildren_behind() {
    hurry();
    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("orphan");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    daemon
        .start_session(project, "nested", &starts_a_grandchild(&cwd, &pidfile))
        .expect("spawn");

    let grandchild = grandchild(&pidfile).await;
    assert!(alive(grandchild), "the grandchild is running to begin with");

    let stopping = daemon.clone();
    tokio::task::spawn_blocking(move || stopping.shutdown())
        .await
        .expect("shutdown finishes");
    until_gone(grandchild).await;
    let _ = std::fs::remove_file(&pidfile);
}

/// The kill-on-close half, which nothing else here touches.
///
/// A tidy shutdown terminates each job by hand, so it would pass with the flag
/// removed. What the flag is *for* is the untidy case: a daemon that panics or
/// is killed outright loses its handles, the job closes with them, and
/// everything inside dies. Proving that needs a real daemon in a process of
/// its own and a kill it cannot run any code after.
///
/// Windows only, because the guarantee is: unix has no equivalent of a handle
/// whose closing ends a process group, and a daemon killed with `SIGKILL`
/// there really does leave its sessions running.
#[cfg(windows)]
#[tokio::test]
async fn a_daemon_killed_outright_takes_the_trees_with_it() {
    use std::process::{Command, Stdio};

    use wf_core::codec;
    use wf_core::proto::{Entity, Event, Request};
    use wf_core::transport;
    use wf_core::WIRE_FINGERPRINT;

    /// Kills the daemon however this test ends, so a failure does not leave a
    /// stray one holding a pipe name.
    struct Daemonised(std::process::Child);
    impl Drop for Daemonised {
        fn drop(&mut self) {
            let _ = self.0.kill();
        }
    }

    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("outright");
    let instance = format!("contain-kill-{}", std::process::id());
    let data = std::env::temp_dir().join(format!("workflow-{instance}"));
    let name = transport::address(&instance);

    // A real daemon, in a process of its own, holding a shell we can type into.
    let mut daemon = Daemonised(
        Command::new(env!("CARGO_BIN_EXE_wf-daemon"))
            .current_dir(&cwd)
            .env("WORKFLOW_INSTANCE", &instance)
            .env("WORKFLOW_DATA_DIR", &data)
            .env("WORKFLOW_SHELL", "powershell.exe")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon binary"),
    );

    let mut stream = timeout(PATIENCE, async {
        loop {
            if let Ok(stream) = transport::connect(&name).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("it comes up");
    codec::write(
        &mut stream,
        &Request::Hello {
            fingerprint: WIRE_FINGERPRINT,
        },
    )
    .await
    .expect("hello");
    codec::write(&mut stream, &Request::Subscribe)
        .await
        .expect("subscribe");

    let session = timeout(PATIENCE, async {
        loop {
            match codec::read::<_, Event>(&mut stream).await {
                Ok(Some(Event::Snapshot { entities })) => {
                    if let Some(id) = entities.iter().find_map(|e| match e {
                        Entity::Session(s) => Some(s.id),
                        _ => None,
                    }) {
                        return id;
                    }
                }
                Ok(Some(_)) => {}
                _ => panic!("the daemon stopped talking"),
            }
        }
    })
    .await
    .expect("a shell to type into");

    // Typed at its prompt, because the daemon only ever starts one program of
    // its own and this test needs that program to start something else.
    let (_, args) = grandchild_maker(&pidfile);
    let typed = format!("{}\r", args.last().expect("the script"));
    codec::write(
        &mut stream,
        &Request::Input {
            session,
            data: typed.into_bytes(),
        },
    )
    .await
    .expect("input");

    let grandchild = grandchild(&pidfile).await;
    assert!(alive(grandchild), "the grandchild is running to begin with");

    // No shutdown, no notice, nothing it can run code after.
    daemon.0.kill().expect("kill the daemon");
    let _ = daemon.0.wait();
    until_gone(grandchild).await;

    let _ = std::fs::remove_file(&pidfile);
    let _ = std::fs::remove_dir_all(&data);
}

/// A child under a pseudoconsole, with its output drained and its questions
/// answered.
///
/// The daemon's own session does both, and a Windows child that gets neither
/// never reaches the work: it blocks on its startup cursor query, or on a
/// console nobody is reading. The master comes back so the caller can keep it
/// alive; dropping it ends the conversation.
#[cfg(windows)]
fn under_a_pseudoconsole(
    program: &str,
    args: &[String],
    cwd: &Path,
) -> (
    Box<dyn portable_pty::Child + Send + Sync>,
    Box<dyn portable_pty::MasterPty + Send>,
) {
    use std::io::{Read, Write};

    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use wf_screen::Screen;

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("a pseudoconsole");
    let mut cmd = CommandBuilder::new(program);
    cmd.args(args);
    cmd.cwd(cwd);
    let child = pair.slave.spawn_command(cmd).expect("spawn");
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().expect("a reader");
    let mut writer = pair.master.take_writer().expect("a writer");
    std::thread::spawn(move || {
        let mut screen = Screen::new(80, 24);
        let mut buf = vec![0u8; 16 * 1024];
        while let Ok(read) = reader.read(&mut buf) {
            if read == 0 {
                return;
            }
            screen.feed(&buf[..read]);
            let replies = screen.take_replies();
            if !replies.is_empty() {
                let _ = writer.write_all(&replies).and_then(|()| writer.flush());
            }
        }
    });
    (child, pair.master)
}

/// A child that starts something outside the job which **itself** starts
/// something, with the middle still alive.
///
/// The leak that matters is rarely the process our child started: it is a shim
/// — `cmd /c worker` — and the worker underneath it. `cmd /c` waits for what
/// it started, so the middle of this chain is still there to be walked
/// through, which is the only version of the shape a snapshot can still
/// attribute to us.
#[cfg(windows)]
fn starts_a_chain(pidfile: &Path) -> (String, Vec<String>) {
    let pid = pidfile.display().to_string();
    let script = format!(
        "$p = Start-Process -PassThru -WindowStyle Hidden cmd \
         -ArgumentList '/c','powershell -NoProfile -Command Start-Sleep 300'; \
         Set-Content -Path '{pid}' -Value $p.Id; Start-Sleep 300"
    );
    (
        "powershell.exe".to_string(),
        vec![
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            script,
        ],
    )
}

/// **What gets through the assign-after-spawn window is noticed, and so is
/// what it started** (T16).
///
/// The window is microseconds wide and nobody can reproduce it by waiting for
/// it, so this widens it on purpose: the hold is made, the child is spawned,
/// the child starts a shim which starts a worker, and only *then* is the child
/// assigned to the job. That is exactly the shape of the race — everything
/// born before the assign is outside the job, and terminating the job does not
/// touch any of it.
///
/// Three things are under test. The first is the bad news: the escapees really
/// do survive, which is what makes T16 a real ticket rather than a theoretical
/// one. The second is the point of the change — the daemon can ask what got
/// out and name it. The third is that it names the **subtree**: the worker
/// under the shim is the process that will still be holding the worktree open,
/// and looking only one level down would miss it.
///
/// Windows only, because the window is. A unix child is in its process group
/// from the moment it is forked; there is nothing there to get out of.
#[cfg(windows)]
#[tokio::test]
async fn a_process_born_before_the_assign_is_seen_rather_than_lost() {
    use wf_daemon::contain::Hold;

    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("escapee");
    let (program, args) = starts_a_chain(&pidfile);
    let mut hold = Hold::ready();
    let (child, _master) = under_a_pseudoconsole(&program, &args, &cwd);
    // The widened window: everything the real one only has microseconds for.
    let shim = grandchild(&pidfile).await;
    let worker = worker_under(shim).await;
    hold.take(child.as_ref());

    hold.force();
    hold.settled(Duration::from_secs(5));
    assert!(
        alive(shim),
        "the point of the ticket: what was born before the assign outlives the job"
    );
    let left = hold.escaped();
    assert!(
        left.escaped.contains(&shim),
        "the daemon should name what got out: {left:?}"
    );
    assert!(
        left.escaped.contains(&worker),
        "and what that started, which is the process that will still be holding \
         the directory open — one level down would have missed it: {left:?}"
    );
    assert!(
        left.unreadable.is_empty(),
        "nothing here refuses to be asked: {left:?}"
    );
    // Both of ours are named, and that is the whole of the claim. **No count.**
    // A `cmd` given a console of its own picks up a `conhost.exe` child a few
    // hundred milliseconds after it starts — a real process, really running,
    // really outside the job, and rightly reported — so whether this list holds
    // two or three is the shape of a Windows process tree at the moment of the
    // snapshot, not anything the daemon decides. Asserting a length here was a
    // test that failed roughly one run in six and accused nothing.

    // `/T` because the worker under the shim is the point of the test.
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &shim.to_string(), "/T", "/F"])
        .output();
    let _ = std::fs::remove_file(&pidfile);
}

/// The same question asked of a session that was held from the start: nothing
/// got out, so nothing is reported. Without this the check could cry wolf on
/// every session that ever ended and nobody would know.
#[cfg(windows)]
#[tokio::test]
async fn a_session_held_from_the_start_reports_nothing_escaped() {
    use wf_daemon::contain::Hold;

    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("contained");
    let (program, args) = grandchild_maker(&pidfile);
    let mut hold = Hold::ready();
    let (child, _master) = under_a_pseudoconsole(&program, &args, &cwd);
    // The order the daemon uses: the assign first, and the grandchild is born
    // into the job afterwards.
    hold.take(child.as_ref());
    let held = grandchild(&pidfile).await;

    hold.force();
    hold.settled(Duration::from_secs(5));
    until_gone(held).await;
    let left = hold.escaped();
    assert!(
        left.is_empty(),
        "nothing got out, so there is nothing to report: {left:?}"
    );
    let _ = std::fs::remove_file(&pidfile);
}

/// **Archiving leaves the session's apps running** and still ends the rest.
///
/// The session starts two things: a process with a window of its own, which
/// is what an app looks like, and the usual windowless grandchild. Ended the
/// way archiving ends it, the window stays and the grandchild goes.
#[cfg(windows)]
#[tokio::test]
async fn an_archived_session_leaves_its_apps_running() {
    hurry();
    let cwd = std::env::current_dir().expect("a working directory");
    let background = scratch("spare-background");
    let app = scratch("spare-app");
    // The app's script goes in a file of its own: one more layer of quoting
    // inside the session's command would be harder to read than this.
    let form = std::env::temp_dir().join(format!("workflow-spare-{}.ps1", std::process::id()));
    std::fs::write(
        &form,
        format!(
            "Add-Type -AssemblyName System.Windows.Forms\n\
             $f = New-Object System.Windows.Forms.Form\n\
             $f.Text = 'workflow archive test'\n\
             $f.ShowInTaskbar = $false\n\
             $f.StartPosition = 'Manual'\n\
             $f.Location = New-Object System.Drawing.Point(-2000, -2000)\n\
             $f.Add_Shown({{ Set-Content -Path '{}' -Value $PID }})\n\
             [System.Windows.Forms.Application]::Run($f)\n",
            app.display()
        ),
    )
    .expect("the app's script");
    let script = format!(
        "Start-Process -WindowStyle Hidden powershell \
         -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','{form}'; \
         $p = Start-Process -PassThru -WindowStyle Hidden powershell \
         -ArgumentList '-NoProfile','-Command','Start-Sleep 300'; \
         Set-Content -Path '{bg}' -Value $p.Id; Start-Sleep 300",
        form = form.display(),
        bg = background.display(),
    );
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let session = daemon
        .start_session(
            project,
            "archived",
            &Spawn {
                program: "powershell.exe".into(),
                args: vec![
                    "-NoProfile".to_string(),
                    "-NonInteractive".to_string(),
                    "-Command".to_string(),
                    script,
                ],
                cwd: cwd.clone(),
                env: Vec::new(),
                env_remove: Vec::new(),
            },
        )
        .expect("spawn");

    let background_pid = grandchild(&background).await;
    // Written once the window is showing, so it is there to be seen.
    let app_pid = grandchild(&app).await;

    let held = daemon.session(session).expect("the session");
    tokio::task::spawn_blocking(move || {
        held.spare_apps();
        held.stop();
    })
    .await
    .expect("stopping finishes");

    let kept = alive(app_pid);
    until_gone(background_pid).await;
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &app_pid.to_string(), "/T", "/F"])
        .output();
    for file in [&background, &app, &form] {
        let _ = std::fs::remove_file(file);
    }
    assert!(kept, "the app the session opened is still running");
}
