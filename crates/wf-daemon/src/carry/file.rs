//! One file or folder, sent to another machine because somebody asked.
//!
//! Where it lands, when nobody says: the same place in the same project, if
//! the other machine has that project, and the Downloads folder otherwise. A
//! private file goes like any other, because here it was asked for by name; but
//! the person is asked wherever they would be for a secret ([`super::secret`]).

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use wf_agent::trust::home_dir;
use wf_core::proto::Project;

use super::ends::projects;
use super::paths::{is_open_to_boxes, is_private, joined, under};
use super::stream::{self, Writer};
use super::{fail, say, Reply, Scratch};

#[derive(Serialize, Deserialize)]
pub struct FileOut {
    pub path: String,
}

/// What is being sent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct About {
    pub name: String,
    pub folder: bool,
    /// The project it is in, and where in it.
    pub project: Option<(InProject, String)>,
    /// Links, which are not followed: what they point at is somewhere else.
    pub skipped: Vec<String>,
    /// The first file in it that is private by its name.
    #[serde(default)]
    pub private: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct InProject {
    pub name: String,
    pub home: String,
}

#[derive(Serialize, Deserialize)]
pub struct FileIn {
    pub about: About,
    pub to: Option<String>,
    pub replace: bool,
    pub from_a_box: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Landed {
    pub path: String,
    pub files: usize,
}

/// One file in the stream: its place in the folder, or empty for a lone file.
#[derive(Serialize, Deserialize)]
struct One {
    rel: String,
    exec: bool,
}

fn home() -> io::Result<PathBuf> {
    home_dir().ok_or_else(|| io::Error::other("there is no home directory"))
}

/// A path a person gave, on the machine it is about.
pub(super) fn meant(path: &str, home: &Path) -> PathBuf {
    let path = path.trim();
    let rest = path
        .strip_prefix('~')
        .map(|r| r.trim_start_matches(['/', '\\']));
    match rest {
        Some("") => home.to_path_buf(),
        Some(rest) => home.join(rest),
        None => home.join(path),
    }
}

pub fn out(asked: &FileOut, out: &mut impl Write) -> io::Result<()> {
    let packed = home().and_then(|home| pack(&meant(&asked.path, &home), &projects()));
    match packed {
        Err(e) => say::<()>(out, Err(e)),
        Ok((about, files)) => {
            say(&mut *out, Ok(about))?;
            let mut out = Writer::new(out);
            for (rel, path) in files {
                let exec = stream::is_executable(&path);
                out.file(One { rel, exec }, &path)?;
            }
            out.end()
        }
    }
}

type Files = Vec<(String, PathBuf)>;

fn pack(path: &Path, projects: &[Project]) -> io::Result<(About, Files)> {
    let path = crate::projects::tidy(path)
        .map_err(|_| io::Error::other(format!("there is nothing at {}", path.display())))?;
    let Some(name) = path.file_name() else {
        return fail("that is a whole drive");
    };
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let folder = path.is_dir();
    if folder {
        gather(&path, "", &mut files, &mut skipped)?;
    } else {
        files.push((String::new(), path.clone()));
    }
    let private = files
        .iter()
        .map(|(_, path)| path.display().to_string())
        .find(|path| is_private(path));
    let project = innermost(&path, projects);
    let about = About {
        name: name.to_string_lossy().into_owned(),
        folder,
        project,
        skipped,
        private,
    };
    Ok((about, files))
}

/// The innermost project a path is in, and where in it.
pub(super) fn innermost(path: &Path, projects: &[Project]) -> Option<(InProject, String)> {
    projects
        .iter()
        .filter(|p| p.agent.is_empty())
        .filter_map(|p| {
            let rel = under(Path::new(&p.path), path)?;
            let (name, home) = (p.name.clone(), p.home.clone());
            (!rel.is_empty()).then_some((InProject { name, home }, rel))
        })
        .min_by_key(|(_, rel)| rel.len())
}

/// This machine's copy of a project.
pub(super) fn same_here<'a>(project: &InProject, projects: &'a [Project]) -> Option<&'a Project> {
    projects.iter().find(|p| {
        p.agent.is_empty()
            && p.home == project.home
            && p.name.eq_ignore_ascii_case(&project.name)
            && Path::new(&p.path).is_dir()
    })
}

fn gather(dir: &Path, rel: &str, files: &mut Files, skipped: &mut Vec<String>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            gather(&entry.path(), &rel, files, skipped)?;
        } else if kind.is_file() {
            files.push((rel, entry.path()));
        } else {
            skipped.push(rel);
        }
    }
    Ok(())
}

pub fn take_in(asked: &FileIn, from: &mut impl Read) -> Reply<Landed> {
    let done = home().and_then(|home| {
        let scratch = Scratch::new("in")?;
        put(asked, from, &scratch.0, &home, &projects())
    });
    done.unwrap_or_else(|e| Reply::Failed(e.to_string()))
}

fn put(
    asked: &FileIn,
    from: &mut impl Read,
    scratch: &Path,
    home: &Path,
    projects: &[Project],
) -> io::Result<Reply<Landed>> {
    let files: Vec<(One, PathBuf)> = stream::read(from, scratch)?;
    let to = lands(asked, home, projects)?;
    let mut place = Vec::new();
    let mut exists = Vec::new();
    let folders: Vec<PathBuf> = projects.iter().map(|p| PathBuf::from(&p.path)).collect();
    for (one, from) in &files {
        let Some(to) = joined(&to, &one.rel) else {
            return fail(format!("{} is not a name that can be used here", one.rel));
        };
        if asked.from_a_box && !is_open_to_boxes(&to, home, &folders) {
            return fail(format!(
                "{} is not somewhere a box may put a file: only in a project or the home \
                 folder, and not in a settings folder",
                to.display()
            ));
        }
        if to.is_dir() {
            return fail(format!("{} is a folder there", to.display()));
        }
        if to.exists() {
            if stream::same(from, &to)? {
                continue;
            }
            exists.push(to.display().to_string());
        }
        place.push((from, to, one.exec));
    }
    if !exists.is_empty() && !asked.replace {
        return Ok(Reply::Exists(exists));
    }
    if asked.about.folder && files.is_empty() {
        std::fs::create_dir_all(&to)?;
    }
    for (from, to, exec) in place {
        stream::place(from, &to, exec)?;
    }
    Ok(Reply::Done(Landed {
        path: to.display().to_string(),
        files: files.len(),
    }))
}

/// Where it goes here.
fn lands(asked: &FileIn, home: &Path, projects: &[Project]) -> io::Result<PathBuf> {
    let name = &asked.about.name;
    let in_folder = |dir: &Path| {
        joined(dir, name)
            .ok_or_else(|| io::Error::other(format!("{name} is not a name that can be used here")))
    };
    if let Some(to) = asked.to.as_deref().filter(|to| !to.trim().is_empty()) {
        let path = meant(to, home);
        let folder = path.is_dir() || to.trim().ends_with(['/', '\\']);
        return if folder { in_folder(&path) } else { Ok(path) };
    }
    let same = asked
        .about
        .project
        .as_ref()
        .and_then(|(project, rel)| joined(Path::new(&same_here(project, projects)?.path), rel));
    match same {
        Some(path) => Ok(path),
        None => in_folder(&home.join("Downloads")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::EntityId;

    fn project(path: &Path) -> Project {
        Project {
            id: EntityId(1),
            name: "App".into(),
            path: path.display().to_string(),
            isolated: false,
            account: String::new(),
            pinned: false,
            later: false,
            archived: false,
            priority: false,
            muted: false,
            elsewhere: 0,
            agent: String::new(),
            home: String::new(),
        }
    }

    #[test]
    fn a_file_goes_to_the_same_project_or_downloads_and_asks_before_replacing() {
        let root = std::env::temp_dir().join(format!("wf-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["a/App/docs", "b/App", "scratch"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let root = crate::projects::tidy(&root).unwrap();
        let (here, there) = (root.join("a"), root.join("b"));
        std::fs::write(here.join("App/docs/x.md"), "one").unwrap();
        std::fs::write(here.join("loose.txt"), "loose").unwrap();

        let send = |path: &str, to: Option<&str>, replace: bool, from_a_box: bool| {
            let (about, files) = pack(&here.join(path), &[project(&here.join("App"))]).unwrap();
            let mut bytes = Vec::new();
            let mut w = Writer::new(&mut bytes);
            for (rel, path) in files {
                w.file(One { rel, exec: false }, &path).unwrap();
            }
            w.end().unwrap();
            let asked = FileIn {
                about,
                to: to.map(str::to_string),
                replace,
                from_a_box,
            };
            let projects = [project(&there.join("App"))];
            put(
                &asked,
                &mut &bytes[..],
                &root.join("scratch"),
                &there,
                &projects,
            )
        };
        let read = |path: &str| std::fs::read_to_string(there.join(path)).unwrap();

        assert!(matches!(
            send("App/docs/x.md", None, false, true),
            Ok(Reply::Done(_))
        ));
        assert_eq!(read("App/docs/x.md"), "one");
        assert!(matches!(
            send("loose.txt", None, false, false),
            Ok(Reply::Done(_))
        ));
        assert_eq!(read("Downloads/loose.txt"), "loose");
        assert!(matches!(
            send("App", Some("~/new/"), false, false),
            Ok(Reply::Done(_))
        ));
        assert_eq!(read("new/App/docs/x.md"), "one");

        std::fs::write(here.join("App/docs/x.md"), "two").unwrap();
        assert!(matches!(
            send("App/docs/x.md", None, false, false),
            Ok(Reply::Exists(_))
        ));
        assert_eq!(read("App/docs/x.md"), "one");
        assert!(matches!(
            send("App/docs/x.md", None, true, false),
            Ok(Reply::Done(_))
        ));
        assert_eq!(read("App/docs/x.md"), "two");

        assert!(send("loose.txt", Some("~/.ssh/authorized_keys"), true, true).is_err());
        assert!(!there.join(".ssh").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
