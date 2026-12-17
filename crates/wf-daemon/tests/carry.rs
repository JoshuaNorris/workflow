//! Moving a session (M3.29), between two folders that stand for two machines:
//! each has its own home, its own Claude folder and its own copy of a project,
//! and real git does the work. Everything but ssh.

use std::path::{Path, PathBuf};
use std::process::Command;

use wf_agent::conversations::dir_for;
use wf_daemon::carry::{dest::Dest, ends::TakenIn, source::Source};

const ID: &str = "0b1c2d3e-0000-4000-8000-000000000001";

struct Two {
    root: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

impl Two {
    /// Two machines with the same project on both, cloned from one place.
    fn new(test: &str) -> Two {
        let root = std::env::temp_dir().join(format!("wf-carry-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let two = Two {
            root: wf_daemon::projects::tidy(&root).unwrap(),
        };
        let seed = two.root.join("seed");
        write(&seed.join("a.txt"), "a\n");
        write(&seed.join("b.txt"), "b\n");
        write(&seed.join("gone.txt"), "gone\n");
        write(&seed.join(".gitignore"), "local/\n");
        git(&seed, &["init", "-q", "-b", "main"]);
        git(&seed, &["add", "-A"]);
        git(&seed, &["commit", "-q", "-m", "first"]);
        for machine in ["one", "two"] {
            std::fs::create_dir_all(two.root.join(machine)).unwrap();
            let to = two.app(machine);
            git(&two.root, &["clone", "-q", "seed", &to.to_string_lossy()]);
            git(&to, &["config", "core.autocrlf", "false"]);
        }
        two
    }

    fn app(&self, machine: &str) -> PathBuf {
        self.root.join(machine).join("app")
    }

    fn source(&self, machine: &str) -> Source {
        Source {
            home: self.root.join(machine),
            config: self.root.join(machine).join(".claude"),
            folder: self.app(machine),
            id: ID.into(),
        }
    }

    fn transcript(&self, machine: &str) -> PathBuf {
        let config = self.root.join(machine).join(".claude");
        dir_for(&config, &self.app(machine).to_string_lossy()).join(format!("{ID}.jsonl"))
    }

    /// A conversation on `one` that edited these files and said this.
    fn talk(&self, edited: &[PathBuf], said: &str) {
        let mut lines = vec![serde_json::json!({
            "type": "user", "cwd": self.app("one"), "timestamp": "2026-01-01T00:00:00.000Z",
            "message": {"content": said}
        })
        .to_string()];
        for path in edited {
            lines.push(
                serde_json::json!({
                    "type": "assistant", "cwd": self.app("one"), "message": {"content": [
                        {"type": "tool_use", "name": "Edit", "input": {"file_path": path}}
                    ]}
                })
                .to_string(),
            );
        }
        write(&self.transcript("one"), &(lines.join("\n") + "\n"));
    }

    fn go(&self, from: &str, to: &str) -> std::io::Result<TakenIn> {
        let source = self.source(from);
        let dest = Dest {
            home: self.root.join(to),
            config: self.root.join(to).join(".claude"),
            folder: self.app(to),
        };
        let scratch = |name: &str| {
            let dir = self.root.join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        let checkouts = source.checkouts()?;
        let have = dest.have(&checkouts)?;
        let mut bytes = Vec::new();
        source.pack(&checkouts, &have, &scratch("out"), || Ok(&mut bytes))?;
        dest.take_in(&bytes[..], &scratch("in"))
    }

    fn status(&self, machine: &str) -> String {
        git(&self.app(machine), &["status", "--porcelain", "-uall"])
    }
}

impl Drop for Two {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_conversation_and_every_kind_of_work_arrive_and_the_first_machine_is_untouched() {
    let two = Two::new("all");
    let (one, there) = (two.app("one"), two.app("two"));
    git(&one, &["checkout", "-q", "-b", "feature"]);
    write(&one.join("a.txt"), "a committed\n");
    git(&one, &["commit", "-q", "-am", "never pushed"]);
    write(&one.join("b.txt"), "b unsaved\n");
    write(&one.join("new/file with space.txt"), "new\n");
    write(&one.join("staged.txt"), "staged\n");
    git(&one, &["add", "staged.txt"]);
    std::fs::remove_file(one.join("gone.txt")).unwrap();
    write(&one.join(".env"), "PASSWORD=x\n");
    write(&one.join("local/notes.md"), "ignored by git, edited here\n");
    let outside = two.root.join("one/Documents/report.md");
    write(&outside, "outside\n");
    let memory = two.transcript("one").with_file_name("memory").join("m.md");
    write(&memory, "remember\n");
    let beside = two
        .transcript("one")
        .with_extension("")
        .join("tool-results/r.txt");
    two.talk(
        &[
            one.join("local/notes.md"),
            outside,
            memory,
            one.join(".env"),
        ],
        "hello",
    );
    write(&beside, "printed\n");
    let before = two.status("one");

    let taken = two.go("one", "two").expect("it moves");

    assert_eq!(git(&there, &["branch", "--show-current"]), "feature");
    assert_eq!(git(&there, &["log", "-1", "--format=%s"]), "never pushed");
    assert_eq!(read(&there.join("a.txt")), "a committed\n");
    assert_eq!(read(&there.join("b.txt")), "b unsaved\n");
    assert_eq!(read(&there.join("new/file with space.txt")), "new\n");
    assert_eq!(read(&there.join("staged.txt")), "staged\n");
    assert!(!there.join("gone.txt").exists());
    assert_eq!(
        read(&there.join("local/notes.md")),
        "ignored by git, edited here\n"
    );
    let theirs = two.transcript("two");
    assert_eq!(read(&theirs), read(&two.transcript("one")));
    assert_eq!(
        read(&theirs.with_extension("").join("tool-results/r.txt")),
        "printed\n"
    );
    assert_eq!(
        read(&theirs.with_file_name("memory").join("m.md")),
        "remember\n"
    );

    assert!(!there.join(".env").exists(), "a private file never goes");
    assert!(taken.left.iter().any(|l| l.contains(".env")), "{taken:?}");
    assert_eq!(two.status("one"), before, "the first machine is as it was");
    for machine in ["one", "two"] {
        let refs = git(&two.app(machine), &["for-each-ref", "refs/workflow"]);
        assert_eq!(refs, "", "nothing left behind on {machine}");
    }

    // Asked for again, it is all there already and nothing is in the way.
    two.go("one", "two").expect("a second time changes nothing");
    assert_eq!(read(&there.join("b.txt")), "b unsaved\n");
}

#[test]
fn different_unsaved_work_there_stops_it_before_anything_changes() {
    let two = Two::new("clash");
    let (one, there) = (two.app("one"), two.app("two"));
    write(&one.join("a.txt"), "mine\n");
    write(&one.join("b.txt"), "mine too\n");
    two.talk(&[], "hello");
    write(&there.join("a.txt"), "theirs\n");

    let why = two.go("one", "two").unwrap_err().to_string();
    assert!(why.contains("a.txt") && !why.contains("b.txt"), "{why}");
    assert_eq!(read(&there.join("a.txt")), "theirs\n");
    assert_eq!(read(&there.join("b.txt")), "b\n");
    assert!(!two.transcript("two").exists());

    // Unsaved work there that this move does not touch is nobody's problem.
    write(&there.join("a.txt"), "a\n");
    write(&there.join("other.txt"), "theirs\n");
    two.go("one", "two").expect("it moves");
    assert_eq!(read(&there.join("a.txt")), "mine\n");
    assert_eq!(read(&there.join("other.txt")), "theirs\n");
}

#[test]
fn a_copy_with_newer_commits_keeps_them_and_one_that_parted_ways_stops_it() {
    let two = Two::new("ahead");
    let (one, there) = (two.app("one"), two.app("two"));
    write(&there.join("a.txt"), "newer there\n");
    git(&there, &["commit", "-q", "-am", "newer"]);
    write(&one.join("b.txt"), "unsaved\n");
    two.talk(&[], "hello");
    two.go("one", "two").expect("it moves");
    assert_eq!(read(&there.join("a.txt")), "newer there\n");
    assert_eq!(read(&there.join("b.txt")), "unsaved\n");

    git(&one, &["commit", "-q", "-am", "its own"]);
    let why = two.go("one", "two").unwrap_err().to_string();
    assert!(why.contains("commits on each machine"), "{why}");
    assert_eq!(git(&there, &["log", "-1", "--format=%s"]), "newer");

    // Unsaved work on a file that newer commits there changed is not guessed at.
    git(&one, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&there, &["checkout", "-q", "b.txt"]);
    write(&one.join("a.txt"), "changed here as well\n");
    let why = two.go("one", "two").unwrap_err().to_string();
    assert!(why.contains("a.txt was changed by newer commits"), "{why}");
}

#[test]
fn a_session_can_come_back_with_more_said() {
    let two = Two::new("back");
    two.talk(&[], "hello");
    two.go("one", "two").expect("there");
    let more = read(&two.transcript("two")) + "{\"type\":\"user\",\"message\":{}}\n";
    write(&two.transcript("two"), &more);
    write(&two.app("two").join("b.txt"), "done there\n");
    two.go("two", "one").expect("and back");
    assert_eq!(read(&two.transcript("one")), more);
    assert_eq!(read(&two.app("one").join("b.txt")), "done there\n");
}

/// How a Mendix project is kept: a plain folder with the checkouts inside it.
#[test]
fn a_folder_of_checkouts_brings_the_ones_the_session_worked_in() {
    let two = Two::new("folder");
    for machine in ["one", "two"] {
        let app = two.app(machine);
        let aside = two.root.join(machine).join("aside");
        std::fs::rename(&app, &aside).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        std::fs::rename(&aside, app.join("main")).unwrap();
        git(
            &app.join("main"),
            &["worktree", "add", "-q", "../other", "-b", "other"],
        );
    }
    let (one, there) = (two.app("one"), two.app("two"));
    // A linked checkout only the first machine has, with a commit of its own.
    git(
        &one.join("main"),
        &["worktree", "add", "-q", "../task", "-b", "task"],
    );
    write(&one.join("task/a.txt"), "task\n");
    git(&one.join("task"), &["commit", "-q", "-am", "task"]);
    write(&one.join("task/b.txt"), "unsaved task\n");
    write(&one.join("main/a.txt"), "main\n");
    write(&one.join("other/a.txt"), "another session's\n");
    write(&one.join("plan.md"), "plan\n");
    two.talk(
        &[
            one.join("task/b.txt"),
            one.join("main/a.txt"),
            one.join("plan.md"),
        ],
        "hello",
    );
    two.go("one", "two").expect("it moves");
    assert_eq!(read(&there.join("main/a.txt")), "main\n");
    assert_eq!(read(&there.join("task/a.txt")), "task\n");
    assert_eq!(read(&there.join("task/b.txt")), "unsaved task\n");
    assert_eq!(
        git(&there.join("task"), &["branch", "--show-current"]),
        "task"
    );
    assert_eq!(
        read(&there.join("other/a.txt")),
        "a\n",
        "not this session's"
    );
    assert_eq!(read(&there.join("plan.md")), "plan\n");
}
