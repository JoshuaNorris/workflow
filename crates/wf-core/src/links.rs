//! One project in several places (M3.27): which projects on different
//! machines are copies of one.
//!
//! Two ways in. **Automatically**, when two machines' projects share where
//! their code lives online and are the same assistant in it, so the usual case
//! needs nothing done. **By hand**, for a project whose folder is not a
//! repository at all, which is how a StudioBox keeps a Mendix app. Either way
//! the copies can be told apart again, and that is written down too, so an
//! automatic link that was undone stays undone.
//!
//! Here rather than in the app since M3.28, because two things now have to
//! agree on it: the app, which lists a linked project once, and this machine's
//! daemon, which counts a linked project's time once whichever machine it was
//! spent on. [`group`] is the one place the rule is written.
//!
//! What is written down names each copy by its machine, its folder and its
//! assistant, never by id: ids are a daemon's own counting.
//!
//! A group never holds two copies from one machine.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One copy, as the links file names it. `machine` is a host's name from the
/// hosts file, or empty for this machine.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Place {
    pub machine: String,
    pub path: String,
    #[serde(default)]
    pub agent: String,
}

/// Everything a person decided about which copies are one project, kept on
/// this machine in `links.json` beside the hosts file.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Links {
    /// Copies somebody said are one project.
    #[serde(default)]
    pub joined: Vec<(Place, Place)>,
    /// Copies somebody said are not, whatever their homes say.
    #[serde(default)]
    pub apart: Vec<(Place, Place)>,
    /// The machine a new task in a linked project last ran on, by the copy the
    /// entry is listed as.
    #[serde(default)]
    pub last: Vec<(Place, String)>,
}

impl Links {
    pub fn has(pairs: &[(Place, Place)], a: &Place, b: &Place) -> bool {
        pairs
            .iter()
            .any(|(x, y)| (x == a && y == b) || (x == b && y == a))
    }

    pub fn drop_pair(pairs: &mut Vec<(Place, Place)>, a: &Place, b: &Place) {
        pairs.retain(|(x, y)| !((x == a && y == b) || (x == b && y == a)));
    }

    /// Say these two groups of copies are one project, whichever copy of each
    /// is first. A project with no other copy is a group of one. Refused
    /// (false), and nothing changed, when both have a copy on one machine.
    ///
    /// Joining two groups undoes every "told apart" between them, not only the
    /// first pair's, so nothing of an old split lingers in the file.
    pub fn join(&mut self, a: &[Place], b: &[Place]) -> bool {
        let (Some(first), Some(second)) = (a.first(), b.first()) else {
            return false;
        };
        if a.iter().any(|x| b.iter().any(|y| x.machine == y.machine)) {
            return false;
        }
        for x in a {
            for y in b {
                Links::drop_pair(&mut self.apart, x, y);
            }
        }
        if !Links::has(&self.joined, first, second) {
            self.joined.push((first.clone(), second.clone()));
        }
        true
    }

    /// A copy's folder moved: call it by its new place wherever it is named.
    /// Whether it was.
    pub fn moved(&mut self, was: &Place, now: &Place) -> bool {
        let pairs = self.joined.iter_mut().chain(&mut self.apart);
        let named = pairs
            .flat_map(|(a, b)| [a, b])
            .chain(self.last.iter_mut().map(|(place, _)| place))
            .filter(|place| *place == was);
        let mut any = false;
        for place in named {
            place.clone_from(now);
            any = true;
        }
        any
    }

    /// Tell a group's copies apart, every one from every other, and keep them
    /// apart even where their homes match.
    pub fn split(&mut self, group: &[Place]) {
        for (i, a) in group.iter().enumerate() {
            for b in &group[i + 1..] {
                Links::drop_pair(&mut self.joined, a, b);
                if !Links::has(&self.apart, a, b) {
                    self.apart.push((a.clone(), b.clone()));
                }
            }
        }
        self.last.retain(|(c, _)| !group.contains(c));
    }
}

/// A project as [`group`] needs to see it: where it is, and where its code
/// lives online (empty for none).
#[derive(Clone, Debug)]
pub struct Copy {
    pub place: Place,
    pub home: String,
}

/// Which of `copies` are one project, as lists of indexes into it, each in
/// the order given. Only groups of two or more; every other copy is its own.
///
/// Joined pairs first, because a person said so; then matching homes, in the
/// order given. A pair only joins when the two groups it would merge have no
/// machine in common.
pub fn group(copies: &[Copy], links: &Links) -> Vec<Vec<usize>> {
    let n = copies.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let find = |parent: &Vec<usize>, mut i: usize| {
        while parent[i] != i {
            i = parent[i];
        }
        i
    };
    let members = |parent: &Vec<usize>, root: usize| -> Vec<usize> {
        (0..n).filter(|i| find(parent, *i) == root).collect()
    };
    let join = |parent: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (find(parent, a), find(parent, b));
        if ra == rb {
            return;
        }
        let (ma, mb) = (members(parent, ra), members(parent, rb));
        if ma.iter().any(|i| {
            mb.iter()
                .any(|j| copies[*i].place.machine == copies[*j].place.machine)
        }) {
            return;
        }
        parent[rb] = ra;
    };
    let at = |c: &Place| copies.iter().position(|x| x.place == *c);
    for (a, b) in &links.joined {
        if let (Some(i), Some(j)) = (at(a), at(b)) {
            join(&mut parent, i, j);
        }
    }
    // Matching homes: first those in a folder of the same name, so that
    // several projects in one repository (a subfolder, a checkout) find their
    // own copy rather than whichever is first in the list; then any.
    let folder = |c: &Place| {
        c.path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase()
    };
    for same_folder in [true, false] {
        for i in 0..n {
            for j in i + 1..n {
                let (ci, cj) = (&copies[i], &copies[j]);
                if ci.home.is_empty()
                    || ci.home != cj.home
                    || ci.place.agent != cj.place.agent
                    || ci.place.machine == cj.place.machine
                {
                    continue;
                }
                if same_folder && folder(&ci.place) != folder(&cj.place) {
                    continue;
                }
                // Told apart is told apart for the whole of both groups, or a
                // third machine's copy would join them back up.
                let (si, sj) = (
                    members(&parent, find(&parent, i)),
                    members(&parent, find(&parent, j)),
                );
                if si.iter().any(|a| {
                    sj.iter()
                        .any(|b| Links::has(&links.apart, &copies[*a].place, &copies[*b].place))
                }) {
                    continue;
                }
                join(&mut parent, i, j);
            }
        }
    }
    let mut roots: Vec<usize> = Vec::new();
    let mut out: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        let root = find(&parent, i);
        match roots.iter().position(|r| *r == root) {
            Some(k) => out[k].push(i),
            None => {
                roots.push(root);
                out.push(vec![i]);
            }
        }
    }
    out.retain(|g| g.len() > 1);
    out
}

/// Where the links are kept: beside the hosts file, because it names the
/// hosts in it.
pub fn file() -> PathBuf {
    crate::dirs::data_dir().join("links.json")
}

/// The links, or none: a missing file is nobody having linked anything, and
/// one that cannot be read is treated the same, because the automatic links
/// still come back and a hand-made one is one choice to make again.
pub fn load(path: &Path) -> Links {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Write the links down, whole or not at all.
pub fn save(path: &Path, links: &Links) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(links).map_err(std::io::Error::other)?;
    // Named for this process: the app and an agent's server both write it.
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(machine: &str, path: &str, home: &str) -> Copy {
        Copy {
            place: Place {
                machine: machine.into(),
                path: path.into(),
                agent: String::new(),
            },
            home: home.into(),
        }
    }

    #[test]
    fn copies_join_by_home_or_by_hand_and_never_twice_from_one_machine() {
        let copies = [
            copy("", "C:/code/app", "github.com/a/app"),
            copy("box", "/home/josh/app", "github.com/a/app"),
            copy("", "C:/Mendix/TT", ""),
            copy("box", "C:/Mendix/TT", ""),
            copy("", "C:/code/app-2", "github.com/a/app"),
        ];
        let links = Links {
            joined: vec![(copies[2].place.clone(), copies[3].place.clone())],
            ..Links::default()
        };
        assert_eq!(group(&copies, &links), [vec![0, 1], vec![2, 3]]);
    }

    #[test]
    fn copies_told_apart_stay_apart() {
        let copies = [
            copy("", "C:/code/app", "github.com/a/app"),
            copy("box", "/home/josh/app", "github.com/a/app"),
        ];
        let links = Links {
            apart: vec![(copies[0].place.clone(), copies[1].place.clone())],
            ..Links::default()
        };
        assert!(group(&copies, &links).is_empty());
    }

    #[test]
    fn a_split_undoes_a_join_and_a_join_a_split() {
        let copies = [
            copy("", "C:/code/app", "github.com/a/app"),
            copy("box", "/home/josh/app", "github.com/a/app"),
            copy("", "C:/other", ""),
        ];
        let at = |i: usize| vec![copies[i].place.clone()];
        let mut links = Links::default();
        links.split(&[at(0), at(1)].concat());
        assert!(group(&copies, &links).is_empty());
        assert!(links.join(&at(1), &at(0)));
        assert!(links.apart.is_empty());
        assert_eq!(group(&copies, &links), [vec![0, 1]]);
        assert!(links.moved(&copies[0].place, &copies[2].place));
        assert!(!links.moved(&copies[0].place, &copies[2].place));
        assert_eq!(links.joined[0].1, copies[2].place);
        links.moved(&copies[2].place, &copies[0].place);
        // Two on one machine are never one project.
        let before = links.clone();
        assert!(!links.join(&[at(0), at(1)].concat(), &at(2)));
        assert_eq!(links, before);
    }
}
