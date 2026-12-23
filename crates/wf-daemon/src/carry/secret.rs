//! `wf-daemon secret …`: a secret put where it is needed on another machine,
//! without anybody being shown it.
//!
//! A secret is one entry of a settings file ([`super::entry`]) or a whole
//! file. What a session gives and is told is only ever its name and its place.
//! What it holds goes from one end to the other through the desktop's memory:
//! never on a command line, in a log, in a note a box leaves, or in a file on
//! the way.
//!
//! **The person says yes, on the desktop's screen** ([`super::consent`]),
//! whenever a session asks for a secret from another machine, and whenever one
//! goes to or from a machine that is not in [`trusted`]'s list. A machine
//! nobody has listed is asked about, so forgetting to is the safe mistake.
//!
//! None of this stops a session that means to read a secret on its own
//! machine. It is there so that none has to.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use wf_agent::trust::home_dir;
use wf_core::proto::Project;

use super::ends::projects;
use super::entry::{Entry, Kind};
use super::file::{meant, same_here, InProject};
use super::git::Git;
use super::hub::Machine;
use super::paths::{is_open_to_boxes, joined, settled};
use super::send::Outcome;
use super::{consent, entry, fail, Reply};
use crate::boxes::Host;

/// Nothing that is a secret is longer.
const LONGEST: u64 = 1 << 20;

/// How long the desktop's own `secret` waits for a yes: less than the longest
/// a session can give a command.
pub const PATIENCE: Duration = Duration::from_secs(9 * 60);

/// Where a secret is kept, said so that either machine can find it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Spot {
    pub(super) file: Named,
    /// The entry, or none for the whole file.
    pub(super) name: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum Named {
    InProject(InProject, String),
    /// A full path, or one under `~`.
    At(String),
}

impl Spot {
    /// For the person, who has to be able to tell what they are agreeing to.
    fn shown(&self) -> io::Result<String> {
        consent::shown(&match &self.file {
            Named::InProject(project, rel) => format!("{rel} in the project {}", project.name),
            Named::At(path) => path.clone(),
        })
    }

    fn called(&self) -> &str {
        self.name.as_deref().unwrap_or("the whole file")
    }

    fn find(&self, home: &Path, projects: &[Project]) -> io::Result<PathBuf> {
        let path = match &self.file {
            Named::At(path) if is_full(path) => meant(path, home),
            Named::At(_) => return fail("that is not a full path"),
            Named::InProject(project, rel) => {
                let Some(here) = same_here(project, projects) else {
                    return fail(format!("it does not have the project {}", project.name));
                };
                joined(Path::new(&here.path), rel)
                    .ok_or_else(|| io::Error::other(format!("{rel} is not a name to use here")))?
            }
        };
        settled(&path).ok_or_else(|| io::Error::other("there is no such place"))
    }

    fn place(&self, path: &Path) -> String {
        match &self.name {
            Some(name) => format!("{} ({name})", path.display()),
            None => path.display().to_string(),
        }
    }
}

/// Which way it goes, as the machine it was asked on sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) enum Way {
    Send,
    Get,
}

/// What a session asked for. It says where, and never what.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Ask {
    pub(super) way: Way,
    /// The other machine.
    pub(super) machine: String,
    pub(super) have: Spot,
    pub(super) want: Spot,
    pub(super) replace: bool,
}

impl Ask {
    /// For the log.
    pub fn said(&self) -> String {
        let way = match self.way {
            Way::Send => "send",
            Way::Get => "get",
        };
        format!("secret {way} {} {}", self.machine, self.have.called())
    }
}

/// The secret itself. Its `Debug` says nothing, so that no message built from
/// one ever can.
#[derive(Serialize, Deserialize)]
enum Sealed {
    Entry { value: String, raw: Option<String> },
    File(Vec<u8>),
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(a secret)")
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PutIn {
    want: Spot,
    sealed: Sealed,
    replace: bool,
    /// A box chose where this goes, on a machine that is not that box.
    from_a_box: bool,
}

// ---- the two ends ----

pub(super) fn home() -> io::Result<PathBuf> {
    home_dir().ok_or_else(|| io::Error::other("there is no home directory"))
}

/// `carry secret-look`: that it is there, before anyone is asked about it.
/// Where it is.
pub fn look(asked: &Spot) -> io::Result<String> {
    let (path, _) = take(asked, &home()?, &projects())?;
    Ok(asked.place(&path))
}

/// `carry secret-out`.
pub fn out(asked: &Spot) -> io::Result<impl Serialize> {
    Ok(take(asked, &home()?, &projects())?.1)
}

/// `carry secret-in`: where it was put.
pub fn take_in(asked: &PutIn) -> Reply<String> {
    home()
        .and_then(|home| put(asked, &home, &projects()))
        .unwrap_or_else(|e| Reply::Failed(e.to_string()))
}

fn take(asked: &Spot, home: &Path, projects: &[Project]) -> io::Result<(PathBuf, Sealed)> {
    let path = asked.find(home, projects)?;
    let sealed = match &asked.name {
        None => Sealed::File(contents(&path)?),
        Some(name) => match Kind::of(&path)?.get(&text(&path)?, name)? {
            Some(Entry { value, raw }) => Sealed::Entry { value, raw },
            None => return fail(format!("there is no {name} in {}", path.display())),
        },
    };
    let empty = match &sealed {
        Sealed::File(bytes) => bytes.is_empty(),
        Sealed::Entry { value, .. } => value.is_empty(),
    };
    if empty {
        return fail(format!("{} is empty", asked.place(&path)));
    }
    Ok((path, sealed))
}

fn put(asked: &PutIn, home: &Path, projects: &[Project]) -> io::Result<Reply<String>> {
    let path = asked.want.find(home, projects)?;
    let place = asked.want.place(&path);
    if path.is_dir() {
        return fail(format!("{} is a folder", path.display()));
    }
    let folders: Vec<PathBuf> = projects.iter().map(|p| PathBuf::from(&p.path)).collect();
    if asked.from_a_box && !open_to_boxes(&path, home, &folders) {
        return fail(format!(
            "{} is not somewhere a box may put a secret: only in a project or the home folder, \
             and not in a settings folder",
            path.display()
        ));
    }
    unshared(&path)?;
    let new = match (&asked.sealed, &asked.want.name) {
        (Sealed::File(bytes), None) => {
            if path.exists() {
                if contents(&path)? == *bytes {
                    return Ok(Reply::Done(place));
                }
                if !asked.replace {
                    return Ok(Reply::Exists(vec![place]));
                }
            }
            bytes.clone()
        }
        (Sealed::Entry { value, raw }, Some(name)) => {
            let kind = Kind::of(&path)?;
            let old = if path.exists() {
                text(&path)?
            } else {
                kind.blank().to_string()
            };
            match kind.get(&old, name)? {
                Some(there) if there.value == *value => return Ok(Reply::Done(place)),
                // An entry left blank for somebody to fill in is not in the way.
                Some(there) if !there.value.is_empty() && !asked.replace => {
                    return Ok(Reply::Exists(vec![place]))
                }
                _ => {}
            }
            let entry = Entry {
                value: value.clone(),
                raw: raw.clone(),
            };
            kind.set(&old, name, &entry)?.into_bytes()
        }
        _ => return fail("a whole file cannot be put in one entry, nor an entry be a whole file"),
    };
    write(&path, &new).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    if contents(&path)? != new {
        return fail(format!("{place} did not read back as it was sent"));
    }
    Ok(Reply::Done(place))
}

/// Where a box may have a secret put on another machine: where it may put a
/// file, and a `.env` file there as well, whose leading dot would otherwise
/// rule it out.
fn open_to_boxes(path: &Path, home: &Path, projects: &[PathBuf]) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    is_open_to_boxes(path, home, projects)
        || (entry::is_env(&name)
            && name != ".envrc"
            && path
                .parent()
                .is_some_and(|dir| is_open_to_boxes(dir, home, projects)))
}

/// Refuse a file that goes wherever the project's code does.
fn unshared(path: &Path) -> io::Result<()> {
    let folder = path.ancestors().skip(1).find(|dir| dir.is_dir());
    let Some(folder) = folder else { return Ok(()) };
    let in_a_repository = folder.ancestors().any(|dir| dir.join(".git").exists());
    if in_a_repository && !Git::at(folder).ignores(path) {
        return fail(format!(
            "{} would be shared with the project's code, because git does not ignore it; add it \
             to .gitignore there first",
            path.display()
        ));
    }
    Ok(())
}

fn contents(path: &Path) -> io::Result<Vec<u8>> {
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
    let about = std::fs::metadata(path).map_err(named)?;
    if !about.is_file() {
        return fail(format!("{} is not a file", path.display()));
    }
    if about.len() > LONGEST {
        return fail(format!("{} is too long to be a secret", path.display()));
    }
    std::fs::read(path).map_err(named)
}

pub(super) fn text(path: &Path) -> io::Result<String> {
    String::from_utf8(contents(path)?)
        .map_err(|_| io::Error::other(format!("{} is not UTF-8 text", path.display())))
}

/// Whole or not at all, and never open to more people than the file it
/// replaces; a new one is the person's alone.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return fail("that is not a file");
    };
    std::fs::create_dir_all(dir)?;
    let name = name.to_string_lossy();
    let beside = dir.join(format!("{name}.{}", wf_agent::rand::uuid()));
    let done = wf_core::dirs::private_file(&beside)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| {
            if path.exists() {
                replace(&beside, path)
            } else {
                std::fs::rename(&beside, path)
            }
        });
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done
}

#[cfg(windows)]
fn replace(new: &Path, old: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (new, old) = (wide(new), wide(old));
    // Not a rename: this keeps who may read the file that was there.
    // SAFETY: both names end in a zero and outlive the call; the rest may be null.
    let done = unsafe {
        windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
            old.as_ptr(),
            new.as_ptr(),
            null(),
            0,
            null(),
            null(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace(new: &Path, old: &Path) -> io::Result<()> {
    std::fs::set_permissions(new, std::fs::metadata(old)?.permissions())?;
    std::fs::rename(new, old)
}

// ---- the desktop in the middle ----

/// The boxes a secret may be sent to or from because a session was asked to,
/// with no further question: `trusted-with-secrets.json` beside `hosts.json`,
/// a list of their names. Not in `hosts.json` itself, which the app refuses to
/// read when it says something the app does not know.
fn trusted() -> Vec<String> {
    let file = wf_core::dirs::data_dir().join("trusted-with-secrets.json");
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Whether the person has to agree to something private going between these.
pub fn must_ask(from: &Machine, to: &Machine, fetched: bool) -> bool {
    asks(from, to, fetched, &trusted())
}

fn asks(from: &Machine, to: &Machine, fetched: bool, trusted: &[String]) -> bool {
    let known = |machine: &Machine| match machine {
        Machine::Here => true,
        Machine::Box(host) => trusted.contains(&host.name),
    };
    fetched || !known(from) || !known(to)
}

/// Carry one across. `asked_by` is the box whose session asked, when it was
/// not one on this machine; that box is always one of the two ends.
pub fn carry(ask: &Ask, asked_by: Option<&Host>, patience: Option<Duration>) -> Outcome {
    carry_or(ask, asked_by, patience).unwrap_or_else(|e| Outcome::Failed(e.to_string()))
}

fn carry_or(ask: &Ask, asked_by: Option<&Host>, patience: Option<Duration>) -> io::Result<Outcome> {
    let near = asked_by.map_or(Machine::Here, |host| Machine::Box(host.clone()));
    let far = Machine::meant(&ask.machine)?;
    if near.called() == far.called() {
        return fail("that is the machine it was asked on");
    }
    let (from, to) = match ask.way {
        Way::Send => (&near, &far),
        Way::Get => (&far, &near),
    };
    let place: String = from.done("secret-look", &ask.have, None, None)?;
    if must_ask(from, to, ask.way == Way::Get) {
        let mut question = format!(
            "A session on {} asks to {} a secret.\n\nSecret: {}\nFrom: {}, {}\nTo: {}, {}",
            near.called(),
            if ask.way == Way::Get { "get" } else { "send" },
            consent::shown(ask.have.called())?,
            from.called(),
            consent::shown(&place)?,
            to.called(),
            ask.want.shown()?,
        );
        if ask.want.name != ask.have.name {
            question += &format!("\nCalled there: {}", consent::shown(ask.want.called())?);
        }
        if ask.replace {
            question += "\nIt replaces what is there now.";
        }
        question += "\n\nOK sends it. Cancel refuses.";
        if !consent::ask(consent::SECRET, question, patience)? {
            return Ok(Outcome::Refused);
        }
    }
    let put = PutIn {
        want: ask.want.clone(),
        sealed: from.done("secret-out", &ask.have, None, None)?,
        replace: ask.replace,
        from_a_box: asked_by.is_some() && ask.way == Way::Send,
    };
    let machine = to.called().to_string();
    Ok(match to.ask("secret-in", &put, None, None)? {
        Reply::Done(place) => Outcome::Kept { machine, place },
        Reply::Failed(why) => Outcome::Failed(format!("{machine}: {why}")),
        Reply::Exists(paths) => Outcome::Exists { machine, paths },
    })
}

/// Whether a path says where it is by itself, on either kind of system.
pub(super) fn is_full(path: &str) -> bool {
    let drive = path.as_bytes();
    path.starts_with(['~', '/', '\\'])
        || (drive.len() > 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':')
}

#[cfg(test)]
mod tests {
    use super::super::secret_words::tests::{project, words};
    use super::*;

    /// Two folders standing for two machines, each with a copy of one project.
    struct Two(PathBuf);

    impl Two {
        fn new(test: &str) -> Two {
            let root =
                std::env::temp_dir().join(format!("wf-secret-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for dir in ["a/App/web", "b/App/web"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            Two(crate::projects::tidy(&root).unwrap())
        }

        fn write(&self, path: &str, text: &str) {
            std::fs::write(self.0.join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap()
        }

        /// From `a` to `b`, asked for in `a`'s copy of the project.
        fn send(&self, text: &str, from_a_box: bool) -> io::Result<Reply<String>> {
            let (a, b) = (self.0.join("a"), self.0.join("b"));
            let here = [project(&a.join("App"))];
            let ask = words(text).unwrap().ask(&a.join("App/web"), &a, &here)?;
            let (_, sealed) = take(&ask.have, &a, &here)?;
            // As it goes over the wire.
            let sent = serde_json::to_string(&PutIn {
                want: ask.want,
                sealed,
                replace: ask.replace,
                from_a_box,
            })?;
            put(
                &serde_json::from_str(&sent).unwrap(),
                &b,
                &[project(&b.join("App"))],
            )
        }
    }

    impl Drop for Two {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_entry_lands_in_the_same_file_and_asks_before_replacing() {
        let two = Two::new("entry");
        two.write("a/App/web/.env", "OTHER=mine\nKEY=\"s3cret\"\n");
        two.write("b/App/web/.env", "# theirs\nOTHER=theirs\n");
        let send = |more: &str| two.send(&format!("send box --in .env --name KEY{more}"), true);

        assert!(matches!(send(""), Ok(Reply::Done(_))));
        let whole = "# theirs\nOTHER=theirs\nKEY=\"s3cret\"\n";
        assert_eq!(two.read("b/App/web/.env"), whole);
        assert!(matches!(send(""), Ok(Reply::Done(_))), "the same again");
        assert!(matches!(send(" --as OTHER"), Ok(Reply::Exists(_))));
        assert_eq!(two.read("b/App/web/.env"), whole);
        assert!(matches!(send(" --as OTHER --replace"), Ok(Reply::Done(_))));
        assert_eq!(
            two.read("b/App/web/.env"),
            whole.replace("OTHER=theirs", "OTHER=\"s3cret\"")
        );

        let Ok(Reply::Done(place)) = send(" --to conf/app.json --as db/key") else {
            panic!("not sent");
        };
        assert!(place.ends_with("(db/key)") && !place.contains("s3cret"));
        assert_eq!(
            two.read("b/App/web/conf/app.json"),
            "{\"db\": {\"key\": \"s3cret\"}}\n"
        );
        let left = std::fs::read_dir(two.0.join("b/App/web")).unwrap().count();
        assert_eq!(left, 2, "nothing left beside it");
    }

    #[test]
    fn a_whole_file_goes_and_some_places_are_closed() {
        let two = Two::new("whole");
        two.write("a/App/web/x.pem", "-----BEGIN");
        two.write("a/App/web/.env", "KEY=s3cret\nEMPTY=\n");
        assert!(matches!(
            two.send("send box --in x.pem", true),
            Ok(Reply::Done(_))
        ));
        assert_eq!(two.read("b/App/web/x.pem"), "-----BEGIN");
        for bad in [
            "send box --in x.pem --to ~/.ssh/id_rsa",
            "send box --in x.pem --to ~/.bashrc",
            "send box --in .env --name KEY --to ~/App/.git/x.env",
        ] {
            assert!(two.send(bad, true).is_err(), "{bad}");
        }
        assert!(two.send("send box --in .env --name EMPTY", false).is_err());
        assert!(two.send("send box --in .env --name NONE", false).is_err());
        let why = two
            .send("send box --in .env --name KEY --to x.pem", false)
            .unwrap_err();
        assert!(!why.to_string().contains("s3cret"));
    }

    #[test]
    fn nothing_goes_where_git_would_share_it() {
        let two = Two::new("git");
        two.write("a/App/web/.env", "KEY=s3cret\n");
        let app = two.0.join("b/App");
        Git::at(&app).run(&["init", "-q"]).unwrap();
        let send = || two.send("send box --in .env --name KEY", false);
        assert!(send().is_err());
        assert!(!app.join("web/.env").exists());
        two.write("b/App/.gitignore", ".env\n");
        assert!(matches!(send(), Ok(Reply::Done(_))));
        // Ignored, but kept in it all the same.
        Git::at(&app).run(&["add", "-f", "web/.env"]).unwrap();
        two.write("a/App/web/.env", "KEY=another\n");
        assert!(send().is_err());
    }

    #[test]
    fn the_person_is_asked_unless_both_ends_are_listed_and_it_was_not_fetched() {
        let host = |name: &str| {
            Machine::Box(Host {
                name: name.into(),
                ssh: name.into(),
                relay: String::new(),
            })
        };
        let listed = ["one".to_string(), "two".to_string()];
        assert!(!asks(&Machine::Here, &host("one"), false, &listed));
        assert!(!asks(&host("one"), &host("two"), false, &listed));
        assert!(asks(&host("one"), &Machine::Here, true, &listed));
        assert!(asks(&host("one"), &host("work"), false, &listed));
        assert!(asks(&host("work"), &Machine::Here, false, &listed));
        assert!(asks(&Machine::Here, &host("one"), false, &[]));
    }
}
