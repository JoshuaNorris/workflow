//! Cutting and reclaiming the checkout a task works in.
//!
//! We drive `git worktree` ourselves rather than letting the harness do it
//! (L4 D6): the directory has to exist *before* the agent launches, because it
//! is the agent's working directory and the row in the tree; it has to outlive
//! any one session; and the path has to be predictable enough for a person to
//! find. `git` as a subprocess rather than a library (L2 D5) — and never
//! through a shell, so nothing here has to think about quoting.
//!
//! **Worktrees are first-class but optional** (the overview, on Josh's answer).
//! A session lives either in a worktree we cut or in the project's own working
//! directory, and the difference is load-bearing exactly once, here: *we may
//! remove what we created, and must never touch what we did not.* That is why
//! ownership is recorded on the row at creation and never inferred from a path
//! afterwards.
//!
//! Windows makes removal the hard half. A running process's current directory
//! **locks that directory**, so an agent still alive inside a worktree defeats
//! `git worktree remove` and `rm -rf` alike; antivirus and editors do the same
//! non-deterministically. So: the caller kills the session first, and this
//! retries, and finishes with a prune either way so a half-removed checkout
//! leaves no stale registration.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

/// A worktree, as this module talks about one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cut {
    pub path: PathBuf,
    /// What to call it: the branch it is on, or a stand-in when it is on none.
    pub branch: String,
    /// Whether `branch` is really a branch. A checkout git reports with
    /// nothing but a commit id gets that id as its stand-in, and a stand-in is
    /// good enough to name a row we have never seen before and not good enough
    /// to replace a name we already have — every rebase and every history
    /// rewrite passes through one on its way somewhere else.
    pub named: bool,
}

/// How many times removal is retried, and how long between. Windows releases a
/// directory lock when the process holding it exits, which it may not have
/// finished doing when we ask.
const RETRIES: usize = 4;
const BACKOFF: Duration = Duration::from_millis(400);

/// Whether `path` is inside a git repository at all.
pub fn is_repo(path: &Path) -> bool {
    git(path, &["rev-parse", "--git-dir"]).is_ok()
}

/// The repository's own top level — a project may have been registered from a
/// subdirectory.
pub fn root(path: &Path) -> io::Result<PathBuf> {
    let out = git(path, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(out.trim()))
}

/// The address the repository's `origin` remote fetches from, as git has it
/// written down, or an error for a repository with no `origin`. See
/// [`crate::home`] for the one spelling the app compares.
///
/// Empty when there is no `origin`, which git says by exiting 1 with nothing
/// on stderr; any other failure (git missing, the folder gone) is an error,
/// so a caller can tell "no home" from "could not ask".
pub fn origin_url(repo: &Path) -> io::Result<String> {
    let args = ["config", "--get", "remote.origin.url"];
    let mut command = Command::new("git");
    command.args(args).current_dir(repo);
    no_window(&mut command);
    let out = command.output()?;
    if out.status.code() == Some(1) && out.stderr.is_empty() {
        return Ok(String::new());
    }
    Ok(finish(out, &args)?.trim().to_string())
}

/// Where the repository's bookkeeping really lives — the directory shared by
/// the main checkout and every worktree cut from it.
///
/// **Not `<path>/.git`.** That is only the answer for a project registered on
/// the repository's own root. A project registered on a subdirectory has no
/// `.git` under it at all, and one registered on a *linked worktree* has a
/// `.git` **file** whose contents and mtime never change again. Both are
/// ordinary shapes here — this app registers the worktrees it cuts — and
/// anything watching `<path>/.git` for changes is watching nothing in either.
///
/// Git answers relative to the directory it was asked in, or absolutely; both
/// are made absolute here. The answer does not move for the life of a
/// repository, so a caller is expected to ask once and remember.
pub fn common_dir(path: &Path) -> io::Result<PathBuf> {
    let out = git(path, &["rev-parse", "--git-common-dir"])?;
    let dir = PathBuf::from(out.trim());
    Ok(if dir.is_absolute() {
        dir
    } else {
        path.join(dir)
    })
}

/// Where a worktree for `branch` goes: a **sibling** of the repository, never
/// inside it. A nested worktree pollutes the parent's status and its ignore
/// rules, and every tool that walks the tree finds it twice.
pub fn path_for(repo: &Path, branch: &str) -> PathBuf {
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_string());
    let parent = repo.parent().unwrap_or(repo);
    parent
        .join(format!("{name}-worktrees"))
        .join(dir_name(branch))
}

/// A branch name as a directory name.
///
/// Slashes become dashes, and everything a filesystem dislikes goes with them.
/// Lower-cased on purpose: Windows filesystems are case-insensitive, so
/// `Feat/X` and `feat/x` would otherwise be two branches fighting over one
/// directory — better that they collide loudly at creation than silently on
/// disk. Kept short, because `<repo>-worktrees/<branch>/node_modules/...`
/// reaches `MAX_PATH` faster than anyone expects.
pub fn dir_name(branch: &str) -> String {
    let mut name: String = branch
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '-' | '_' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            _ => '-',
        })
        .collect();
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    let name = name.trim_matches('-').to_string();
    let short: String = name.chars().take(40).collect();
    if short.is_empty() {
        "task".to_string()
    } else {
        short.trim_matches('-').to_string()
    }
}

/// Cut a worktree for `branch`, from the fetched `origin/HEAD` rather than from
/// whatever the root checkout happens to be sitting on.
///
/// The base matters more than it looks: root checkouts are routinely behind or
/// on some other branch, and a branch cut from one and tracking `origin/main`
/// aims its first push at main. `--no-track` for the same reason.
pub fn create(repo: &Path, branch: &str) -> io::Result<Cut> {
    let repo = root(repo)?;
    let path = free_path(&repo, branch);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Best effort: offline is a normal state and not a reason to refuse a
    // worktree. The base falls back to the local HEAD.
    let _ = git(&repo, &["fetch", "--quiet", "origin"]);
    let base = base_ref(&repo);
    let path_text = path.to_string_lossy().into_owned();

    let cut = git(
        &repo,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            branch,
            &path_text,
            &base,
        ],
    );
    if cut.is_err() {
        // The branch already exists: check it out instead of failing. This is
        // the "I made this branch yesterday" case, and it is common.
        git(&repo, &["worktree", "add", &path_text, branch])?;
    }
    Ok(Cut {
        path,
        branch: branch.to_string(),
        named: true,
    })
}

/// Every worktree git knows about, **the main checkout first** — git documents
/// that order, and the daemon relies on it to tell whether a project is the
/// repository itself or one of its checkouts.
///
/// This is also how a worktree cut by hand is adopted: the daemon lists them
/// every couple of seconds and gives each new one a row, marked as none of our
/// business to remove.
///
/// **A checkout with no branch is still a checkout.** The first version of this
/// only emitted one on a `branch` line, and porcelain writes `detached` instead
/// of `branch` for a worktree whose HEAD is not on one — which is what `git
/// rebase`, `git bisect` and `git checkout <sha>` all leave behind, i.e. normal
/// agent work. The row then vanished from the list, the reconcile concluded the
/// checkout was gone, and it killed the agent mid-rebase and forgot that the
/// checkout was ours. So a record ends at the next `worktree` line, not at a
/// `branch` line, and something without one is named after its HEAD.
pub fn list(repo: &Path) -> io::Result<Vec<Cut>> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut found = Vec::new();
    let mut record = Record::default();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("worktree ") {
            record.take(&mut found);
            record.path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = line.strip_prefix("branch ") {
            record.branch = Some(rest.trim().trim_start_matches("refs/heads/").to_string());
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            record.head = Some(rest.trim().chars().take(8).collect());
        } else if line.trim() == "bare" {
            // A bare repository is in the list and is not somewhere anything can
            // run: no working directory, nothing to check out into.
            record.bare = true;
        }
    }
    record.take(&mut found);
    Ok(found)
}

/// One entry of `git worktree list --porcelain`, being read.
#[derive(Default)]
struct Record {
    path: Option<PathBuf>,
    branch: Option<String>,
    head: Option<String>,
    bare: bool,
}

impl Record {
    /// Finish this entry and start the next. A checkout with no name of its own
    /// is called after its HEAD, which is what git itself shows for one — and
    /// it is marked as unnamed, so nothing mistakes a commit id for a name
    /// worth keeping.
    fn take(&mut self, found: &mut Vec<Cut>) {
        let bare = std::mem::take(&mut self.bare);
        let branch = self.branch.take().filter(|b| !b.trim().is_empty());
        let head = self.head.take();
        let Some(path) = self.path.take() else { return };
        if bare {
            return;
        }
        let named = branch.is_some();
        let name = branch.or(head).unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into()
        });
        found.push(Cut {
            path,
            branch: name,
            named,
        });
    }
}

/// Put a worktree away. The caller has already ended anything running in it —
/// on Windows a live process's working directory cannot be removed at all.
///
/// The prune runs whether or not the removal worked: a checkout that is gone
/// from disk but still registered is worse than either state on its own.
pub fn remove(repo: &Path, path: &Path) -> io::Result<()> {
    let path_text = path.to_string_lossy().into_owned();
    let mut last = None;
    for attempt in 0..RETRIES {
        match git(repo, &["worktree", "remove", "--force", &path_text]) {
            Ok(_) => {
                let _ = git(repo, &["worktree", "prune"]);
                return Ok(());
            }
            Err(e) => last = Some(e),
        }
        // Gone from under us by other means: that is a success, not a failure.
        if !path.exists() {
            break;
        }
        std::thread::sleep(BACKOFF * (attempt as u32 + 1));
    }
    let _ = git(repo, &["worktree", "prune"]);
    if path.exists() {
        return Err(last.unwrap_or_else(|| io::Error::other("the worktree is still there")));
    }
    Ok(())
}

/// Tell git where the checkouts are after a folder was moved by hand, from the
/// checkout at `at`.
///
/// Every link between a repository and its linked checkouts is an absolute
/// path written into a file at each end, so moving either end breaks the link.
/// Run in a moved main checkout, naming where each linked one is now, this
/// mends both ends of every link; run in a moved linked checkout with nothing
/// named, it mends that one's own. `git worktree repair` is git's own tool for
/// exactly this, and it changes nothing that is already right.
pub fn repair(at: &Path, checkouts: &[PathBuf]) -> io::Result<()> {
    let named: Vec<String> = checkouts
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["worktree", "repair"];
    args.extend(named.iter().map(String::as_str));
    git(at, &args).map(|_| ())
}

/// `origin/HEAD` if the remote has told us what it is, else this checkout's own
/// HEAD.
fn base_ref(repo: &Path) -> String {
    for candidate in ["origin/HEAD", "origin/main", "origin/master"] {
        if git(repo, &["rev-parse", "--verify", "--quiet", candidate]).is_ok() {
            return candidate.to_string();
        }
    }
    "HEAD".to_string()
}

/// The path for this branch, or the first free variation of it. Two branches
/// whose names differ only in case, or only past 40 characters, would otherwise
/// land on the same directory.
fn free_path(repo: &Path, branch: &str) -> PathBuf {
    let path = path_for(repo, branch);
    if !path.exists() {
        return path;
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let base = dir_name(branch);
    for n in 2..100 {
        let candidate = parent.join(format!("{base}-{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path
}

/// Run git in `cwd`. No shell: an argv, straight to the process.
fn git(cwd: &Path, args: &[&str]) -> io::Result<String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    no_window(&mut command);
    let out = command.output()?;
    finish(out, args)
}

fn finish(out: Output, args: &[&str]) -> io::Result<String> {
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    let why = why.trim();
    Err(io::Error::other(format!(
        "git {} failed: {}",
        args.join(" "),
        if why.is_empty() { "no output" } else { why }
    )))
}

/// A console window flashing on screen for every `git rev-parse` is how a
/// background daemon announces itself on Windows. It should not.
#[cfg(windows)]
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_name_becomes_a_directory_name() {
        assert_eq!(dir_name("feat/new-thing"), "feat-new-thing");
        assert_eq!(dir_name("Feat/X"), "feat-x");
        assert_eq!(dir_name("josh/TT-671_fix"), "josh-tt-671_fix");
    }

    #[test]
    fn two_branches_that_differ_only_in_case_collide_on_purpose() {
        // Windows would have made this one directory either way; better that
        // the collision is visible here than discovered on disk.
        assert_eq!(dir_name("Feat/X"), dir_name("feat/x"));
    }

    #[test]
    fn nothing_awkward_survives_into_a_path() {
        let name = dir_name("wip: \"quote\" <redirect> | pipe \\ slash");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
            "{name}"
        );
        assert!(!name.contains("--"), "{name}");
        assert!(!name.starts_with('-') && !name.ends_with('-'), "{name}");
    }

    #[test]
    fn a_name_with_nothing_usable_in_it_still_has_one() {
        assert_eq!(dir_name("///"), "task");
        assert_eq!(dir_name(""), "task");
    }

    #[test]
    fn a_long_branch_name_is_cut_short() {
        // `<repo>-worktrees/<branch>/node_modules/...` reaches MAX_PATH fast.
        let name = dir_name(&"a".repeat(200));
        assert_eq!(name.len(), 40);
    }

    #[test]
    fn a_worktree_is_a_sibling_of_the_repository_not_a_child() {
        let repo = Path::new("C:/code/workflow");
        let path = path_for(repo, "feat/x");
        assert_eq!(
            path,
            Path::new("C:/code/workflow-worktrees/feat-x").to_path_buf()
        );
        assert!(!path.starts_with(repo), "never inside the repo: {path:?}");
    }

    #[test]
    fn the_repository_this_runs_in_is_one() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(is_repo(here));
        let root = root(here).expect("a top level");
        assert!(root.join("Cargo.toml").is_file(), "{root:?}");
    }

    #[test]
    fn listing_worktrees_finds_at_least_the_checkout_we_are_in() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let found = list(here).expect("git can list its worktrees");
        assert!(!found.is_empty());
        assert!(found.iter().all(|c| c.path.exists()), "{found:?}");
    }

    #[test]
    fn a_checkout_on_a_branch_is_named_after_it() {
        let mut found = Vec::new();
        Record {
            path: Some(PathBuf::from("/code/wt")),
            branch: Some("feat/x".into()),
            head: Some("deadbeef".into()),
            bare: false,
        }
        .take(&mut found);
        assert_eq!(found[0].branch, "feat/x");
        assert!(found[0].named, "a branch is a name worth keeping");
    }

    #[test]
    fn a_checkout_on_no_branch_is_named_but_not_really() {
        // What a rebase, a bisect and `git checkout <sha>` all leave behind.
        // The id is good enough to label a row nobody has seen before, and it
        // must never be written over a name a row already has.
        let mut found = Vec::new();
        Record {
            path: Some(PathBuf::from("/code/wt")),
            branch: None,
            head: Some("deadbeef".into()),
            bare: false,
        }
        .take(&mut found);
        assert_eq!(found[0].branch, "deadbeef");
        assert!(!found[0].named, "a commit id is not a name");
    }

    #[test]
    fn an_empty_branch_line_is_no_name_at_all() {
        let mut found = Vec::new();
        Record {
            path: Some(PathBuf::from("/code/wt")),
            branch: Some("  ".into()),
            head: Some("deadbeef".into()),
            bare: false,
        }
        .take(&mut found);
        assert_eq!(found[0].branch, "deadbeef");
        assert!(!found[0].named);
    }

    #[test]
    fn a_failure_says_which_command_and_why() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let e =
            git(here, &["rev-parse", "--verify", "no-such-ref-anywhere"]).expect_err("no such ref");
        assert!(e.to_string().starts_with("git rev-parse"), "{e}");
    }
}
