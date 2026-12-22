//! A checkout's work, taken to the same checkout on another machine.
//!
//! **Unsaved work travels as a commit nobody sees.** Everything changed, new
//! or deleted is written as one commit on top of the current one, through a
//! staging area of its own, so the person's checkout and staging area are not
//! touched. Git then carries it with the commits the other machine lacks, in
//! one bundle, and each machine keeps its own line endings. At the other end
//! the files come out of it as unsaved work again and the commit is let go.
//! What was staged and what was not is the one thing that does not survive.
//!
//! **Nothing is overwritten.** [`plan`] works out every step first and returns
//! what is in the way instead: unsaved work there that differs, or commits on
//! both machines that the other lacks. It stops rather than merging, because
//! a merge is a decision. A file already there and the same is not in the
//! way, which is what lets a move that failed half way be asked for again. Nor
//! is an older copy this same session left here and nobody has touched
//! ([`super::behind`]): that is taken out first, and the newer one put in.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::behind::Checked;
use super::git::{list, Git};
use super::paths::{is_private, joined, under};

/// A checkout a conversation worked in.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Checkout {
    /// Where it is under the project's folder; empty for the one the folder
    /// itself is in.
    pub rel: String,
    pub branch: Option<String>,
    pub head: String,
    /// For a linked checkout, where the one it was cut from is.
    pub main: Option<String>,
}

/// A checkout as it was packed.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Sent {
    pub at: Checkout,
    /// The commit its unsaved work travels as.
    pub work: Option<String>,
    /// Whether there is a bundle: there is none when the other machine has
    /// every commit already and nothing was unsaved.
    pub bundled: bool,
}

/// What a bundle's newest commit is called while it is on its way. The others
/// come with it, as its history.
fn name(id: &str, n: usize) -> String {
    format!("refs/workflow/carry/{id}/{n}")
}

/// The checkout at `top`, or the one the project's folder is in, described.
pub fn describe(project: &Path, top: &Path) -> io::Result<Checkout> {
    let git = Git::at(top);
    let rel = under(project, top).unwrap_or_default();
    let called = if rel.is_empty() {
        "the project"
    } else {
        rel.as_str()
    };
    if let Some(what) = git.unfinished() {
        return super::fail(format!(
            "{called} is in the middle of {what}; finish it or call it off first"
        ));
    }
    let Some(head) = git.commit("HEAD") else {
        return super::fail(format!(
            "{called} has no commits yet, so it cannot be moved"
        ));
    };
    let own = git.maybe(&["rev-parse", "--absolute-git-dir"]);
    let common = wf_agent::worktree::common_dir(top).ok();
    let main = match (own, common) {
        (Some(own), Some(common)) if !crate::projects::same_path(&own, &real(&common)) => {
            real(&common)
                .parent()
                .and_then(|main| match under(project, main) {
                    Some(rel) => Some(rel),
                    // The project may be a folder inside the main checkout.
                    None => under(main, project).map(|_| String::new()),
                })
        }
        _ => None,
    };
    Ok(Checkout {
        rel,
        branch: git.branch(),
        head,
        main,
    })
}

fn real(path: &Path) -> PathBuf {
    crate::projects::tidy(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The commits this machine has for a checkout, by the ends of every branch.
/// An error says what is missing here.
pub fn tips(project: &Path, at: &Checkout) -> io::Result<Vec<String>> {
    let git = match find(project, at)? {
        There::Checkout(git) | There::Missing { main: git, .. } => git,
    };
    let mut tips: Vec<String> = git
        .run(&["for-each-ref", "--format=%(objectname)"])?
        .lines()
        .map(str::to_string)
        .collect();
    tips.extend(git.commit("HEAD"));
    tips.sort();
    tips.dedup();
    Ok(tips)
}

/// The same checkout on this machine.
enum There {
    Checkout(Git),
    /// A linked one this machine does not have, to be cut from `main`.
    Missing {
        main: Git,
        path: PathBuf,
    },
}

fn find(project: &Path, at: &Checkout) -> io::Result<There> {
    let place = |rel: &str| {
        joined(project, rel)
            .ok_or_else(|| io::Error::other(format!("{rel:?} is not a folder name")))
    };
    let path = place(&at.rel)?;
    if let Some(top) = path.is_dir().then(|| Git::at(&path).top()).flatten() {
        if at.rel.is_empty() || crate::projects::same_path(&top.to_string_lossy(), &real(&path)) {
            return Ok(There::Checkout(Git::at(&top)));
        }
    }
    if let Some(main) = &at.main {
        let top = Git::at(&place(main)?).top();
        let empty = std::fs::read_dir(&path).map_or(true, |mut d| d.next().is_none());
        if let (Some(top), true) = (top, empty) {
            return Ok(There::Missing {
                main: Git::at(&top),
                path,
            });
        }
    }
    super::fail(if at.rel.is_empty() {
        "the project is a git repository there and not here".to_string()
    } else {
        format!("the project has no {} there to move its work into", at.rel)
    })
}

/// One checkout, packed.
pub struct Packed {
    /// The bundle's file, if there is one.
    pub bundle: Option<PathBuf>,
    pub sent: Sent,
    /// The private files left out.
    pub private: Vec<String>,
    /// What its unsaved files held, to know them by when it comes back.
    pub held: Checked,
}

pub fn pack(
    top: &Path,
    at: &Checkout,
    have: &[String],
    id: &str,
    n: usize,
    scratch: &Path,
) -> io::Result<Packed> {
    let git = Git::at(top);
    let mut private = Vec::new();
    let mut paths = Vec::new();
    for file in git.unsaved()? {
        if is_private(&file.path) {
            private.push(file.path);
        } else if !file.added || top.join(&file.path).exists() {
            paths.push(file.path);
        }
    }
    // Before they are packed: one changed in between then counts as touched.
    let held = Checked::of(&git, at.branch.clone(), &paths)?;
    let work = if paths.is_empty() {
        None
    } else {
        let aside = git.with_index(&scratch.join(format!("index-{n}")));
        aside.run(&["read-tree", &at.head])?;
        let add = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];
        aside.feed(&add, &list(&paths))?;
        let tree = aside.run(&["write-tree"])?;
        let message = "Unsaved work, on its way to another machine";
        Some(git.run(&["commit-tree", &tree, "-p", &at.head, "-m", message])?)
    };

    // Only what the other end does not have, judged by what both know of.
    let asked: String = have.iter().map(|h| format!("{h}\n")).collect();
    let known = git.feed(&["cat-file", "--batch-check"], asked.as_bytes())?;
    let not: Vec<String> = String::from_utf8_lossy(&known)
        .lines()
        .filter(|line| !line.ends_with("missing"))
        .filter_map(|line| line.split(' ').next())
        .map(|have| format!("^{have}\n"))
        .collect();
    let packed = |bundle: Option<PathBuf>| Packed {
        sent: Sent {
            at: at.clone(),
            work: work.clone(),
            bundled: bundle.is_some(),
        },
        bundle,
        private,
        held,
    };
    let newest = work.as_deref().unwrap_or(&at.head);
    let asked = format!("{newest}\n{}", not.concat());
    let count = git.feed(&["rev-list", "--count", "--stdin"], asked.as_bytes())?;
    if String::from_utf8_lossy(&count).trim() == "0" {
        return Ok(packed(None));
    }

    let name = name(id, n);
    let file = scratch.join(format!("bundle-{n}"));
    let made = (|| {
        git.run(&["update-ref", &name, newest])?;
        // `--stdin` takes every end on it, the wanted one included.
        let asked = format!("{name}\n{}", not.concat());
        let path = file.to_string_lossy();
        let args = ["bundle", "create", "--quiet", &path, "--stdin"];
        git.feed(&args, asked.as_bytes())
    })();
    forget(&git, id, n);
    made?;
    Ok(packed(Some(file)))
}

/// Let go of the name a bundle travelled under. Best effort: one left
/// behind costs nothing but the space its commit takes.
fn forget(git: &Git, id: &str, n: usize) {
    let _ = git.run(&["update-ref", "-d", &name(id, n)]);
}

/// How a checkout gets to the commit the work is on.
#[derive(Debug, PartialEq, Eq)]
enum Go {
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
    git: Git,
    /// A branch to make or bring forward before switching to it.
    set: Option<(String, String)>,
    go: Go,
    /// Older copies of this session's own work, to take out before anything
    /// else: the ones the current commit has, and the ones it has not.
    older: (Vec<String>, Vec<String>),
    work: Option<String>,
    write: Vec<String>,
    delete: Vec<String>,
    id: String,
    n: usize,
}

/// Work out what to do with a checkout that arrived, changing no file. What
/// is in the way is added to `clashes`, and then the plan must not be used.
///
/// `busy` is whether some other conversation is open in the project here: it
/// would have its files changed under it by a switch of branch. `held` is what
/// this conversation left in the checkout when it went from here, if it did.
pub fn plan(
    project: &Path,
    sent: &Sent,
    bundle: Option<&Path>,
    (id, n): (&str, usize),
    busy: bool,
    held: Option<&Checked>,
    clashes: &mut Vec<String>,
) -> io::Result<Plan> {
    let at = &sent.at;
    let there = find(project, at)?;
    let (git, missing) = match there {
        There::Checkout(git) => (git, None),
        There::Missing { main, path } => (main, Some(path)),
    };
    if let Some(bundle) = bundle {
        let name = name(id, n);
        let spec = format!("+{name}:{name}");
        let bundle = bundle.to_string_lossy();
        git.run(&["fetch", "--quiet", "--no-tags", &bundle, &spec])?;
    }
    let called = if at.rel.is_empty() {
        String::new()
    } else {
        format!("{}: ", at.rel)
    };
    let mut plan = Plan {
        git: git.clone(),
        set: None,
        go: Go::Stay,
        older: Default::default(),
        work: sent.work.clone(),
        write: Vec::new(),
        delete: Vec::new(),
        id: id.to_string(),
        n,
    };
    if let (None, Some(what)) = (&missing, git.unfinished()) {
        clashes.push(format!("{called}it is in the middle of {what} there"));
        return Ok(plan);
    }

    // Where the branch will be: theirs if it has gone on from ours, ours if it
    // has not, and nowhere at all if each has something the other lacks.
    let tip = at
        .branch
        .as_ref()
        .and_then(|b| git.commit(&format!("refs/heads/{b}")));
    let end = match &tip {
        Some(tip) if git.contains(tip, &at.head) => tip.clone(),
        Some(tip) if !git.contains(&at.head, tip) => {
            clashes.push(format!(
                "{called}the branch {} has commits on each machine that the other does not have",
                at.branch.as_deref().unwrap_or_default()
            ));
            return Ok(plan);
        }
        _ => at.head.clone(),
    };
    let now = git.commit("HEAD").unwrap_or_default();
    let on = git.branch();
    plan.go = match (&missing, &at.branch) {
        (Some(path), branch) => Go::Cut {
            path: path.clone(),
            branch: branch.clone(),
            head: end.clone(),
        },
        (None, Some(branch)) if on.as_ref() == Some(branch) => {
            if end == now {
                Go::Stay
            } else {
                Go::Forward(end.clone())
            }
        }
        (None, Some(branch)) => Go::Switch(branch.clone()),
        (None, None) if on.is_none() && now == end => Go::Stay,
        (None, None) => Go::Detach(end.clone()),
    };
    if let (
        Go::Switch(branch)
        | Go::Cut {
            branch: Some(branch),
            ..
        },
        true,
    ) = (&plan.go, tip.as_ref() != Some(&end))
    {
        plan.set = Some((branch.clone(), end.clone()));
    }
    if let (Go::Switch(branch), Some(_))
    | (
        Go::Cut {
            branch: Some(branch),
            ..
        },
        Some(_),
    ) = (&plan.go, &tip)
    {
        let name = format!("refs/heads/{branch}");
        if let Some(path) = git.maybe(&["for-each-ref", "--format=%(worktreepath)", &name]) {
            clashes.push(format!(
                "{called}the branch {branch} is open there in {path}"
            ));
            return Ok(plan);
        }
    }
    if busy && matches!(plan.go, Go::Switch(_) | Go::Detach(_)) {
        clashes.push(format!(
            "{called}it would have to change branch there, and another session is open in that copy"
        ));
        return Ok(plan);
    }

    let unsaved: Vec<String> = if missing.is_some() {
        Vec::new()
    } else {
        git.unsaved()?.into_iter().map(|u| u.path).collect()
    };
    let older = match held {
        Some(held) if missing.is_none() => held.untouched(&git, at.branch.as_ref(), &unsaved)?,
        _ => BTreeSet::new(),
    };
    if !older.is_empty() {
        let has = git.tree(&now)?;
        plan.older = older.iter().cloned().partition(|p| has.contains_key(p));
    }
    let in_the_way = |path: &String| unsaved.contains(path) && !older.contains(path);
    if missing.is_none() && now != end && !unsaved.is_empty() {
        let moved = git.names(&["diff", "--name-only", "-z", "--no-renames", &now, &end])?;
        for path in moved.iter().filter(|p| in_the_way(p)) {
            clashes.push(format!("{called}{path} has unsaved changes there"));
        }
    }
    let Some(work) = &sent.work else {
        return Ok(plan);
    };
    let changed = git.names(&["diff", "--name-only", "-z", "--no-renames", &at.head, work])?;
    let (was, will, want) = (git.tree(&at.head)?, git.tree(&end)?, git.tree(work)?);
    let here = if missing.is_some() {
        Default::default()
    } else {
        git.holds(&changed)?
    };
    let current = if missing.is_some() || now == end {
        None
    } else {
        Some(git.tree(&now)?)
    };
    for path in changed {
        let wanted = want.get(&path);
        if will.get(&path) != was.get(&path) && will.get(&path) != wanted {
            clashes.push(format!("{called}{path} was changed by newer commits there"));
            continue;
        }
        // Unsaved there, or there without git knowing it (an ignored file).
        let known = current.as_ref().unwrap_or(&will).contains_key(&path);
        let ignored = !known && !unsaved.contains(&path) && here.contains_key(&path);
        let own = in_the_way(&path) || ignored;
        if own && here.get(&path) != wanted {
            clashes.push(format!("{called}{path} has different unsaved work there"));
            continue;
        }
        if wanted.is_some() {
            plan.write.push(path);
        } else {
            plan.delete.push(path);
        }
    }
    Ok(plan)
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
