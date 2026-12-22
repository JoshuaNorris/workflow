//! Carrying out what [`super::repo::plan`] worked out for one checkout.
//!
//! By now everything has been looked at and nothing is in the way, so this
//! only does it: takes out the older copies the session left here, brings the
//! checkout to the right commit, and puts the unsaved work in.

use std::io;
use std::path::{Path, PathBuf};

use super::git::{list, Git};
use super::repo::forget;

/// How a checkout gets to the commit the work is on.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Go {
    Stay,
    Forward(String),
    /// To this branch, or to this commit with none.
    Switch(String),
    Detach(String),
    /// Cut the linked checkout this machine is missing.
    Cut {
        path: PathBuf,
        branch: Option<String>,
        head: String,
    },
}

/// Everything that will be done to one checkout here.
pub struct Plan {
    pub(super) git: Git,
    /// A branch to make or bring forward before switching to it.
    pub(super) set: Option<(String, String)>,
    pub(super) go: Go,
    /// Older copies of this session's own work, to take out before anything
    /// else: the ones the current commit has, and the ones it has not.
    pub(super) older: (Vec<String>, Vec<String>),
    pub(super) work: Option<String>,
    pub(super) write: Vec<String>,
    pub(super) delete: Vec<String>,
    pub(super) id: String,
    pub(super) n: usize,
}

impl Plan {
    /// Let go of what arrived, for a plan that will not be carried out or has
    /// been.
    pub fn forget(&self) {
        forget(&self.git, &self.id, self.n);
    }

    /// Put the older copies back to the current commit, so git will move on
    /// from it. Newer ones follow, saved or not.
    fn take_out_older(&self) -> io::Result<()> {
        const NAMES: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let (known, new) = &self.older;
        if !known.is_empty() {
            let restore = ["restore", "--source=HEAD", "--staged", "--worktree"];
            self.git
                .feed(&[&restore[..], &NAMES[..]].concat(), &list(known))?;
        }
        if !new.is_empty() {
            let unstage = ["rm", "--cached", "--force", "--quiet", "--ignore-unmatch"];
            self.git
                .feed(&[&unstage[..], &NAMES[..]].concat(), &list(new))?;
            for path in new {
                remove(&self.git.dir().join(path))?;
            }
        }
        Ok(())
    }

    pub fn apply(&self) -> io::Result<()> {
        let mut git = self.git.clone();
        self.take_out_older()?;
        if let Some((branch, to)) = &self.set {
            git.run(&["update-ref", &format!("refs/heads/{branch}"), to])?;
            // So `git push` there goes where it would have gone here.
            let origin = format!("origin/{branch}");
            if git.commit(&format!("refs/remotes/{origin}")).is_some() {
                let _ = git.run(&["branch", "--quiet", "--set-upstream-to", &origin, branch]);
            }
        }
        match &self.go {
            Go::Stay => {}
            Go::Forward(to) => drop(git.run(&["merge", "--ff-only", "--quiet", to])?),
            Go::Switch(branch) => drop(git.run(&["checkout", "--quiet", branch, "--"])?),
            Go::Detach(to) => drop(git.run(&["checkout", "--quiet", "--detach", to])?),
            Go::Cut { path, branch, head } => {
                let at = path.to_string_lossy();
                match branch {
                    Some(branch) => git.run(&["worktree", "add", "--quiet", &at, branch])?,
                    None => git.run(&["worktree", "add", "--quiet", "--detach", &at, head])?,
                };
                git = Git::at(path);
            }
        }
        if let (Some(work), false) = (&self.work, self.write.is_empty()) {
            let source = format!("--source={work}");
            let args = [
                "restore",
                &source,
                "--worktree",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ];
            git.feed(&args, &list(&self.write))?;
        }
        for path in &self.delete {
            remove(&git.dir().join(path))?;
        }
        Ok(())
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
