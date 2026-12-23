//! Other machines whose projects this app lists beside its own (M3.21).
//!
//! **No file, no hosts, and the app is exactly what it was**: `main` builds
//! the one link it always built and none of this is consulted again. With a
//! file, each host is one more connection, opened over ssh to a relay beside
//! that host's own daemon, and the daemon there is never started, stopped or
//! replaced from here.
//!
//! * [`ids`] — the host's number in the top byte of every id it sends, so two
//!   daemons' ids never meet in one list.
//! * [`route`] — which connection a request goes down.
//! * [`remote`] — one connection to one host, kept up over ssh.
//! * [`memory`] — what each host had the last time it answered, kept here so
//!   a host that is down still lists its projects (M3.26).
//!
//! The file is read once, at startup. It is `hosts.json` in the data directory
//! (`WORKFLOW_DATA_DIR`, else `%LOCALAPPDATA%\workflow` on Windows and
//! `~/.local/share/workflow` elsewhere), and it is a list:
//!
//! ```json
//! [{ "name": "merger-box", "ssh": "merger-box", "forward": [3000, 8080] }]
//! ```
//!
//! `name` is what the list calls it and what a folder on it is typed after
//! (`merger-box:/home/josh/thing`); `ssh` is what ssh is told to connect to,
//! usually an alias from `~/.ssh/config`; `forward` is the ports opened on this
//! machine's loopback to the same port on the host's, for as long as the
//! connection is up — or, written `"8008:8080"`, this machine's 8008 to the
//! host's 8080; `relay` is the command run there, and defaults to
//! [`DEFAULT_RELAY`].
//!
//! `ports` is the same as `forward` without the numbering (M3.26): each port
//! listed is opened on this machine at the host's port plus [`PORT_STEP`]
//! times the host's turn among the hosts that use `ports` — 8080 is 18080 for
//! the first such host, 28080 for the second — so several boxes running the
//! same app each get a block of their own without anyone choosing numbers.
//! A port that would land past 65535 is refused, and so is any port this
//! machine would be asked to open twice.

pub mod ids;
pub mod memory;
pub mod remote;
pub mod route;

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub use ids::HostNo;

/// What is run on the host when nothing says otherwise: the daemon binary
/// where the box's setup puts it, asked to relay. A path rather than a bare
/// name, because the shell ssh runs a command in is not a login shell and
/// `~/.local/bin` is usually only on the path of one.
pub const DEFAULT_RELAY: &str = "~/.local/bin/wf-daemon relay";

/// The most hosts a file may name. The top byte of an id carries the host,
/// 0 is this machine, and the top of the range is left for rows that are no
/// host's (the line between the two halves of the list is `u64::MAX`).
pub const MAX_HOSTS: usize = 200;

/// How far apart two hosts' automatic port blocks are. Ten thousand keeps the
/// usual development ports (3000, 8000, 8080) readable on this side — the
/// host's own number with a digit in front — and leaves room for five hosts
/// before a port in the eight-thousands runs out of numbers.
pub const PORT_STEP: u32 = 10_000;

#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub name: String,
    pub ssh: String,
    #[serde(default)]
    pub forward: Vec<Forward>,
    /// Ports forwarded at automatic numbers; see the module's notes. Turned
    /// into `forward` entries by [`parse`], so nothing past it reads this.
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default = "default_relay")]
    pub relay: String,
}

fn default_relay() -> String {
    DEFAULT_RELAY.to_string()
}

/// One port opened on this machine's loopback to a port on the host's. A
/// number is the same port at both ends; `"8008:8080"` is this machine's 8008
/// to the host's 8080, for when the number is already taken here.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(try_from = "PortOrPair")]
pub struct Forward {
    pub local: u16,
    pub remote: u16,
}

impl From<u16> for Forward {
    fn from(port: u16) -> Self {
        Forward {
            local: port,
            remote: port,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PortOrPair {
    Port(u16),
    Pair(String),
}

impl TryFrom<PortOrPair> for Forward {
    type Error = String;

    fn try_from(value: PortOrPair) -> Result<Self, String> {
        let pair = match value {
            PortOrPair::Port(port) => return Ok(port.into()),
            PortOrPair::Pair(pair) => pair,
        };
        let bad = || format!("{pair:?}: a forward is a port or \"local:remote\"");
        let (local, remote) = pair.split_once(':').ok_or_else(bad)?;
        Ok(Forward {
            local: local.trim().parse().map_err(|_| bad())?,
            remote: remote.trim().parse().map_err(|_| bad())?,
        })
    }
}

impl Host {
    /// The ssh command line that reaches this host's daemon.
    ///
    /// `BatchMode` makes a prompt a failure rather than a hang — nobody is at
    /// a prompt this app could show. `ConnectTimeout` bounds an attempt at a
    /// machine that is not there, and the two `ServerAlive` options are what
    /// notice a connection that went away without saying so (a network
    /// pulled): three unanswered keepalives five seconds apart and ssh gives
    /// up, the link hears its stdout close, and the host reads unreachable.
    pub fn command(&self) -> (String, Vec<String>) {
        let mut args: Vec<String> = [
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=5",
            "-o",
            "ServerAliveCountMax=3",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        for Forward { local, remote } in &self.forward {
            args.push("-L".into());
            args.push(format!("{local}:127.0.0.1:{remote}"));
        }
        args.push(self.ssh.clone());
        args.push(self.relay.clone());
        ("ssh".into(), args)
    }
}

/// Where what a person decided about linked projects is kept (M3.27). The
/// daemon reads it too, so the rule and the file are in `wf_core::links`.
pub fn links_file() -> PathBuf {
    wf_core::links::file()
}

/// The links, or none; see [`wf_core::links::load`].
pub fn load_links(path: &Path) -> crate::model::world::Links {
    wf_core::links::load(path)
}

/// Write the links down, whole or not at all.
pub fn save_links(path: &Path, links: &crate::model::world::Links) -> std::io::Result<()> {
    wf_core::links::save(path, links)
}

/// How often the links file is looked at for somebody else's change.
const LOOK_AT_LINKS: std::time::Duration = std::time::Duration::from_secs(1);

/// Hear of links written by something other than this app: an agent asked to
/// join two projects (M3.31). For as long as the app runs.
pub async fn watch_links(path: PathBuf, tx: tokio::sync::mpsc::Sender<crate::msg::Msg>) {
    // What the file last said, so an unchanged one wakes nobody. Read rather
    // than dated: it is small, and two writes can share a date.
    let mut last = std::fs::read(&path).ok();
    loop {
        tokio::time::sleep(LOOK_AT_LINKS).await;
        let now = std::fs::read(&path).ok();
        // Gone, or not readable this moment, is not a person unlinking it all.
        if now.is_none() || now == last {
            continue;
        }
        last = now;
        // One that does not parse is a file being edited by hand, not a person
        // unlinking everything.
        let links = last
            .as_deref()
            .and_then(|text| serde_json::from_slice(text.trim_ascii_start()).ok());
        let Some(links) = links else { continue };
        if tx.send(crate::msg::Msg::Links(links)).await.is_err() {
            return;
        }
    }
}

/// Where the hosts file is looked for.
pub fn file() -> PathBuf {
    wf_core::dirs::data_dir().join("hosts.json")
}

/// The hosts, or why the file could not be used.
///
/// A missing file is no hosts and no complaint: that is how almost every
/// machine runs. A file that is there and wrong is no hosts **and** a sentence
/// for the person, because a host that silently is not in the list looks like
/// a host that is down.
pub fn load(path: &Path) -> Result<Vec<Host>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    parse(&text).map_err(|why| format!("{} was not used: {why}", path.display()))
}

/// The file's contents, checked.
pub fn parse(text: &str) -> Result<Vec<Host>, String> {
    // A byte-order mark is what PowerShell writes, and not the person's fault.
    let text = text.trim_start_matches('\u{feff}');
    let hosts: Vec<Host> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if hosts.len() > MAX_HOSTS {
        return Err(format!(
            "it names {} hosts; {MAX_HOSTS} is the most",
            hosts.len()
        ));
    }
    for (i, host) in hosts.iter().enumerate() {
        if host.name.trim().is_empty() {
            return Err(format!("host {} has no name", i + 1));
        }
        // The name is what a folder on it is typed after, before a colon.
        if host.name.contains(':') || host.name.chars().any(char::is_whitespace) {
            return Err(format!(
                "{:?}: a name may not hold a colon or a space",
                host.name
            ));
        }
        // A one-letter name would read as a Windows drive: `c:\code`.
        if host.name.chars().count() == 1 {
            return Err(format!(
                "{:?}: a name needs more than one letter",
                host.name
            ));
        }
        // And what its remembered rows are kept under, as a file name.
        if host.name.contains(['/', '\\']) || host.name.starts_with('.') {
            return Err(format!(
                "{:?}: a name may not hold a slash or start with a dot",
                host.name
            ));
        }
        // ssh takes an argument starting with `-` as an option, and this one
        // goes on its command line.
        if host.ssh.trim().is_empty() || host.ssh.starts_with('-') {
            return Err(format!("{:?}: `ssh` must name a host", host.name));
        }
        if host.relay.trim().is_empty() {
            return Err(format!("{:?}: `relay` is empty", host.name));
        }
        if hosts[..i].iter().any(|h| h.name == host.name) {
            return Err(format!("{:?} is named twice", host.name));
        }
    }
    let mut hosts = hosts;
    number_ports(&mut hosts)?;
    Ok(hosts)
}

/// Turn each host's `ports` into forwards at automatic numbers, then check
/// that no port on this machine is asked for twice: two forwards on one local
/// port would leave whichever host connects second without it, and ssh only
/// warns.
fn number_ports(hosts: &mut [Host]) -> Result<(), String> {
    let mut turn = 0;
    for host in hosts.iter_mut().filter(|h| !h.ports.is_empty()) {
        turn += 1;
        for &remote in &host.ports {
            let local = u32::from(remote) + PORT_STEP * turn;
            let local = u16::try_from(local).map_err(|_| {
                format!(
                    "{:?}: port {remote} has no automatic number here ({local} is past 65535); \
                     give it one in `forward`",
                    host.name
                )
            })?;
            host.forward.push(Forward { local, remote });
        }
    }
    let mut taken: Vec<(u16, &str)> = Vec::new();
    for host in hosts.iter() {
        for f in &host.forward {
            if let Some((_, first)) = taken.iter().find(|(port, _)| *port == f.local) {
                return Err(format!(
                    "port {} on this machine is asked for twice ({first} and {})",
                    f.local, host.name
                ));
            }
            taken.push((f.local, &host.name));
        }
    }
    Ok(())
}

/// Where the app's requests go: this machine's link alone, exactly as before
/// there were hosts, when the file names none — and otherwise a [`route::Router`]
/// over it and one link per host, with the hosts named in the model so the
/// list can show them before they answer.
///
/// A file that could not be used is said in a panel, and the app runs as if
/// there were none.
pub fn outbox(
    model: &mut crate::Model,
    local: crate::link::LinkOutbox,
    app: &tokio::sync::mpsc::Sender<crate::Msg>,
) -> Box<dyn crate::link::Outbox> {
    let hosts = match load(&file()) {
        Ok(hosts) => hosts,
        Err(why) => {
            let panel = crate::overlay::Confirm::say("other machines", why);
            model.overlays.push(Box::new(panel));
            Vec::new()
        }
    };
    if hosts.is_empty() {
        return Box::new(local);
    }
    let names: Vec<String> = hosts.iter().map(|h| h.name.clone()).collect();
    model.world.set_hosts(&names);
    model.world.set_links(load_links(&links_file()));
    let kept = memory::dir();
    for (i, name) in names.iter().enumerate() {
        if let Some(rows) = memory::load(&kept, name) {
            model.world.recall_host(ids::host_number(i), rows);
        }
    }
    model.rebuild_tree();
    Box::new(route::Router::new(
        Box::new(local),
        remote::spawn_all(&hosts, app),
    ))
}

/// A path typed as `host:/where`, for a host in `names`: which host, and the
/// path on it. Anything else — including `C:\code`, whose "host" is one
/// letter — is a path on this machine.
pub fn split_path<'a>(names: &[String], typed: &'a str) -> Option<(HostNo, &'a str)> {
    let (name, rest) = typed.split_once(':')?;
    let at = names.iter().position(|n| n == name)?;
    Some((ids::host_number(at), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_s_file_reads_with_the_default_relay() {
        let hosts =
            parse(r#"[{ "name": "merger-box", "ssh": "merger-box", "forward": [3000, 8080] }]"#)
                .unwrap();
        assert_eq!(
            hosts,
            [Host {
                name: "merger-box".into(),
                ssh: "merger-box".into(),
                forward: vec![3000.into(), 8080.into()],
                ports: Vec::new(),
                relay: DEFAULT_RELAY.into(),
            }]
        );
        let (program, args) = hosts[0].command();
        assert_eq!(program, "ssh");
        assert!(args.contains(&"BatchMode=yes".to_string()), "{args:?}");
        assert!(
            args.contains(&"3000:127.0.0.1:3000".to_string()),
            "{args:?}"
        );
        assert_eq!(
            &args[args.len() - 2..],
            ["merger-box".to_string(), DEFAULT_RELAY.to_string()]
        );
    }

    #[test]
    fn a_forward_can_open_a_different_port_here_than_on_the_host() {
        let hosts = parse(
            r#"[{ "name": "merger-box", "ssh": "merger-box", "forward": [3000, "8008:8080"] }]"#,
        )
        .unwrap();
        let (_, args) = hosts[0].command();
        assert!(
            args.contains(&"3000:127.0.0.1:3000".to_string()),
            "{args:?}"
        );
        assert!(
            args.contains(&"8008:127.0.0.1:8080".to_string()),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.starts_with("8080:")), "{args:?}");

        assert!(parse(r#"[{ "name": "box", "ssh": "x", "forward": ["8008"] }]"#).is_err());
        assert!(parse(r#"[{ "name": "box", "ssh": "x", "forward": ["8008:http"] }]"#).is_err());
        assert!(parse(r#"[{ "name": "box", "ssh": "x", "forward": ["99999:80"] }]"#).is_err());
    }

    #[test]
    fn ports_get_a_block_per_host_without_anyone_numbering_them() {
        let hosts = parse(
            r#"[
                { "name": "merger-box", "ssh": "m", "forward": [3000, "8008:8080"] },
                { "name": "studio-box", "ssh": "s", "ports": [8080, 7796, 8000] },
                { "name": "studio-box-2", "ssh": "t", "ports": [8080, 7796] }
            ]"#,
        )
        .unwrap();
        let locals = |i: usize| -> Vec<(u16, u16)> {
            hosts[i]
                .forward
                .iter()
                .map(|f| (f.local, f.remote))
                .collect()
        };
        assert_eq!(
            locals(0),
            [(3000, 3000), (8008, 8080)],
            "written-out ports are kept"
        );
        assert_eq!(locals(1), [(18080, 8080), (17796, 7796), (18000, 8000)]);
        assert_eq!(locals(2), [(28080, 8080), (27796, 7796)]);
        let (_, args) = hosts[2].command();
        assert!(
            args.contains(&"28080:127.0.0.1:8080".to_string()),
            "{args:?}"
        );
    }

    #[test]
    fn a_port_with_no_room_or_asked_for_twice_is_refused() {
        let why = parse(r#"[{ "name": "box", "ssh": "x", "ports": [60000] }]"#).unwrap_err();
        assert!(why.contains("60000") && why.contains("forward"), "{why}");
        let why = parse(
            r#"[
                { "name": "a-box", "ssh": "a", "forward": [18080] },
                { "name": "b-box", "ssh": "b", "ports": [8080] }
            ]"#,
        )
        .unwrap_err();
        assert!(
            why.contains("18080") && why.contains("a-box") && why.contains("b-box"),
            "{why}"
        );
    }

    #[test]
    fn a_missing_file_is_no_hosts_and_no_complaint() {
        let nowhere = std::env::temp_dir().join(format!("wf-no-hosts-{}", std::process::id()));
        assert_eq!(load(&nowhere.join("hosts.json")), Ok(Vec::new()));
    }

    #[test]
    fn a_wrong_file_is_refused_with_a_reason() {
        assert!(parse("{").is_err());
        assert!(parse(r#"[{ "name": "", "ssh": "x" }]"#).is_err());
        assert!(parse(r#"[{ "name": "a:b", "ssh": "x" }]"#).is_err());
        assert!(parse(r#"[{ "name": "c", "ssh": "x" }]"#).is_err());
        assert!(parse(r#"[{ "name": "box", "ssh": "-oProxyCommand=x" }]"#).is_err());
        assert!(
            parse(r#"[{ "name": "box", "ssh": "x" }, { "name": "box", "ssh": "y" }]"#).is_err()
        );
        assert!(parse(r#"[{ "name": "box", "ssh": "x", "typo": 1 }]"#).is_err());
        assert_eq!(parse("\u{feff}[]"), Ok(Vec::new()));
    }

    #[test]
    fn a_path_names_a_host_only_by_a_name_in_the_file() {
        let names = vec!["merger-box".to_string()];
        assert_eq!(
            split_path(&names, "merger-box:/home/josh/app"),
            Some((ids::host_number(0), "/home/josh/app"))
        );
        assert_eq!(split_path(&names, r"C:\code\app"), None);
        assert_eq!(split_path(&names, "other:/x"), None);
        assert_eq!(split_path(&names, "/home/josh"), None);
    }
}
