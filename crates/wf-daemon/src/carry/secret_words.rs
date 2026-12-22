//! What a session runs, `wf-daemon secret …`: reading its words, and settling
//! which two places they mean. The rest is in [`super::secret`].

use std::io;
use std::path::{Path, PathBuf};

use wf_core::proto::Project;

use super::ends::projects;
use super::entry::Kind;
use super::file::{innermost, meant};
use super::paths::settled;
use super::secret::{carry, home, is_full, text, Ask, Named, Spot, Way, PATIENCE};
use super::{fail, outbox};

const USAGE: &str = "usage: wf-daemon secret send <machine> --in <file> [--name <entry>] \
                     [--to <file there>] [--as <entry there>] [--replace]\n       \
                     wf-daemon secret get <machine> [--in <file there>] [--name <entry there>] \
                     [--to <file here>] [--as <entry here>] [--replace]\n       \
                     wf-daemon secret names <file here>";

pub fn run(args: &[String]) -> u8 {
    if let [verb, file] = args {
        if verb == "names" {
            return names(file);
        }
    }
    let Some(words) = Words::of(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let asked = std::env::current_dir().and_then(|cwd| words.ask(&cwd, &home()?, &projects()));
    let outcome = asked.and_then(|ask| {
        if super::hub::hosts().is_empty() {
            outbox::post(&ask).and_then(|id| outbox::wait(&id))
        } else {
            Ok(Ok(carry(&ask, None, Some(PATIENCE))))
        }
    });
    super::send::tell(outcome)
}

fn names(file: &str) -> u8 {
    let found = home().and_then(|home| {
        let path = std::env::current_dir()?.join(meant_here(file, &home));
        Kind::of(&path)?.names(&text(&path)?)
    });
    match found {
        Ok(names) => {
            for name in names {
                println!("{name}");
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn meant_here(path: &str, home: &Path) -> PathBuf {
    if path.starts_with('~') {
        meant(path, home)
    } else {
        PathBuf::from(path)
    }
}

#[derive(Debug)]
pub(super) struct Words {
    way: Way,
    machine: String,
    from: Option<String>,
    name: Option<String>,
    to: Option<String>,
    called: Option<String>,
    replace: bool,
}

impl Words {
    fn of(args: &[String]) -> Option<Words> {
        let mut args = args.iter();
        let way = match args.next()?.as_str() {
            "send" => Way::Send,
            "get" => Way::Get,
            _ => return None,
        };
        let mut words = Words {
            way,
            machine: String::new(),
            from: None,
            name: None,
            to: None,
            called: None,
            replace: false,
        };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--in" => words.from = Some(args.next()?.clone()),
                "--name" => words.name = Some(args.next()?.clone()),
                "--to" => words.to = Some(args.next()?.clone()),
                "--as" => words.called = Some(args.next()?.clone()),
                "--replace" => words.replace = true,
                flag if flag.starts_with("--") => return None,
                _ if !words.machine.is_empty() => return None,
                machine => words.machine = machine.to_string(),
            }
        }
        let near = match way {
            Way::Send => words.from.is_some(),
            Way::Get => words.from.is_some() || words.to.is_some(),
        };
        let named = words.called.is_none() || words.name.is_some();
        (near && named && !words.machine.is_empty()).then_some(words)
    }

    /// Settle both places. A path here is as the session sees it. One there is
    /// a full path, or else a place in the other machine's copy of the project
    /// this one is in; and when only one is given, the other is the same place
    /// in that project.
    pub(super) fn ask(self, cwd: &Path, home: &Path, projects: &[Project]) -> io::Result<Ask> {
        let here = |path: &str| {
            settled(&cwd.join(meant_here(path, home)))
                .ok_or_else(|| io::Error::other(format!("there is no such place as {path}")))
        };
        let mirrored = |path: &Path| {
            innermost(path, projects)
                .map(|(project, rel)| Named::InProject(project, rel))
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "{} is not in a project, so say in full where it is on the other machine",
                        path.display()
                    ))
                })
        };
        let (near, far) = match self.way {
            Way::Send => (&self.from, &self.to),
            Way::Get => (&self.to, &self.from),
        };
        let far_file = match (far, near) {
            (Some(far), _) if is_full(far) => Named::At(far.clone()),
            (Some(path), _) | (None, Some(path)) => mirrored(&here(path)?)?,
            (None, None) => return fail("say which file"),
        };
        let near_file = match (near, far) {
            (Some(path), _) => here(path)?,
            (None, Some(far)) if !is_full(far) => here(far)?,
            _ => return fail("say with --to where it goes on this machine"),
        };
        let near_file = Named::At(near_file.display().to_string());
        let (have, want) = match self.way {
            Way::Send => (near_file, far_file),
            Way::Get => (far_file, near_file),
        };
        let spot = |file, name| Spot { file, name };
        Ok(Ask {
            way: self.way,
            machine: self.machine,
            have: spot(have, self.name.clone()),
            want: spot(want, self.called.or(self.name)),
            replace: self.replace,
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::file::InProject;
    use super::*;
    use wf_core::proto::EntityId;

    pub fn project(path: &Path) -> Project {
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

    pub fn words(text: &str) -> Option<Words> {
        let args: Vec<String> = text.split(' ').map(String::from).collect();
        Words::of(&args)
    }

    #[test]
    fn a_place_is_the_same_one_in_the_project_unless_said() {
        let a = std::env::temp_dir().join(format!("wf-words-{}", std::process::id()));
        std::fs::create_dir_all(a.join("App/web")).unwrap();
        let a = crate::projects::tidy(&a).unwrap();
        let ask = |text: &str| {
            let here = [project(&a.join("App"))];
            words(text).unwrap().ask(&a.join("App/web"), &a, &here)
        };
        let in_app = |rel: &str| {
            let (name, home) = ("App".to_string(), String::new());
            Named::InProject(InProject { name, home }, rel.into())
        };
        let get = ask("get desktop --to .env --name KEY --as MINE").unwrap();
        assert_eq!(get.have.file, in_app("web/.env"));
        assert_eq!(get.want.name.as_deref(), Some("MINE"));
        let get = ask("get desktop --in ../x.env").unwrap();
        assert_eq!(get.have.file, in_app("x.env"));
        assert!(matches!(&get.want.file, Named::At(p) if p.ends_with("x.env")));
        assert!(
            ask("get desktop --in ~/x.env").is_err(),
            "nowhere to put it"
        );
        assert!(ask("send desktop --in ~/x.env").is_err(), "in no project");
        for bad in [
            "send box",
            "send --in x",
            "get box",
            "send a b --in x",
            "send a --in x --as B",
            "take a --in x",
        ] {
            assert!(words(bad).is_none(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&a);
    }
}
