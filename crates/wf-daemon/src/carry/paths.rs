//! Where a file goes on another machine, and which files never go.
//!
//! A conversation names files by their full path, so the same path is the best
//! place for one on another machine: the conversation is still right about it.
//! Where that cannot be — another kind of system, a person who has no folder
//! there — the same place under the home directory is next best.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::projects::key;

/// Where a file was, said so that another machine can find its own place for it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub path: String,
    /// Under the project's folder, `/` between the parts.
    pub in_project: Option<String>,
    /// Under the project's memory folder, likewise.
    pub in_memory: Option<String>,
    /// Under the home directory, or under somebody's.
    pub in_home: Option<String>,
    pub windows: bool,
}

impl Origin {
    pub fn of(path: &Path, project: &Path, memory: &Path, home: &Path) -> Origin {
        Origin {
            path: path.display().to_string(),
            in_project: under(project, path),
            in_memory: under(memory, path),
            in_home: under(home, path)
                .or_else(|| profile(path).and_then(|profile| under(&profile, path))),
            windows: cfg!(windows),
        }
    }

    /// Where it goes here, or `None` when there is no safe place for it.
    pub fn land(&self, project: &Path, memory: &Path, home: &Path, id: &str) -> Option<PathBuf> {
        if let Some(rel) = &self.in_project {
            return joined(project, rel);
        }
        if let Some(rel) = &self.in_memory {
            return joined(memory, rel);
        }
        let path = Path::new(&self.path);
        if self.windows == cfg!(windows) && path.is_absolute() {
            let there = match profile(path) {
                Some(profile) => profile.is_dir(),
                None => path.ancestors().last().is_some_and(Path::is_dir),
            };
            if there {
                return Some(path.to_path_buf());
            }
        }
        if let Some(rel) = &self.in_home {
            return joined(home, rel);
        }
        let rel = self.path.replace('\\', "/").replace(':', "");
        joined(&home.join("moved-sessions").join(id), &rel)
    }
}

/// `path` as a place under `dir`, `/` between the parts, or `None` when it is
/// not under it.
pub fn under(dir: &Path, path: &Path) -> Option<String> {
    let dir = key(dir);
    let rest = key(path).strip_prefix(&dir)?.chars().count();
    if dir.is_empty() {
        return None;
    }
    // Cut out of the path as it is spelled, not of the levelled one, so the
    // names keep their case.
    let text = path.to_string_lossy().replace('\\', "/");
    let text: Vec<char> = text.trim_end_matches('/').chars().collect();
    let rel: String = text[text.len().checked_sub(rest)?..].iter().collect();
    if rel.is_empty() {
        return Some(rel);
    }
    rel.strip_prefix('/').map(str::to_string)
}

/// `rel` under `dir`, or `None` for one that would climb out of it or name
/// something a file system reads as more than a name.
pub fn joined(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = dir.to_path_buf();
    for part in rel.split(['/', '\\']).filter(|p| !p.is_empty()) {
        if part == ".." || part == "." || part.contains([':', '\0']) {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

/// The folder of the person a path belongs to: `C:\Users\x`, `/home/x`.
fn profile(path: &Path) -> Option<PathBuf> {
    let parts: Vec<Component> = path
        .components()
        .filter(|c| !matches!(c, Component::Prefix(_) | Component::RootDir))
        .collect();
    let first = parts.first()?.as_os_str().to_string_lossy().to_lowercase();
    if !matches!(first.as_str(), "users" | "home") || parts.len() < 3 {
        return None;
    }
    path.ancestors().nth(parts.len() - 2).map(Path::to_path_buf)
}

/// Whether a file's name says it holds a password or is one machine's private
/// settings. Those are named to the person, never copied with a session.
pub fn is_private(path: &str) -> bool {
    let path = path.replace('\\', "/").to_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    let env = (name == ".env" || name.starts_with(".env.") || name.ends_with(".env"))
        && !["example", "sample", "template", "dist"]
            .iter()
            .any(|e| name.ends_with(e));
    let ends = [".pem", ".key", ".pfx", ".p12", ".ppk", ".keystore", ".jks"]
        .iter()
        .any(|e| name.ends_with(e));
    let named = matches!(
        name,
        ".npmrc"
            | ".netrc"
            | "_netrc"
            | ".pgpass"
            | "credentials"
            | "credentials.json"
            | ".credentials.json"
            | ".git-credentials"
            | "secrets.json"
            | "settings.local.json"
    );
    let ssh =
        name.starts_with("id_rsa") || name.starts_with("id_ed25519") || path.contains("/.ssh/");
    env || ends || named || ssh
}

/// The path with the part of it that exists resolved, so a link or a short name
/// cannot say one thing and mean another.
pub fn settled(path: &Path) -> Option<PathBuf> {
    let (real, rest) = path.ancestors().find_map(|a| {
        let real = crate::projects::tidy(a).ok()?;
        Some((real, path.strip_prefix(a).ok()?.to_path_buf()))
    })?;
    Some(if rest.as_os_str().is_empty() {
        real
    } else {
        real.join(rest)
    })
}

/// Whether a file sent from a box may land here. A box can ask for anything
/// by name, and some of the machines that can ask are on the open internet:
/// so only in the home directory or a project, and never in a folder that
/// configures something (a leading dot, `AppData`), where a file can be a
/// program that runs by itself.
pub fn is_open_to_boxes(path: &Path, home: &Path, projects: &[PathBuf]) -> bool {
    let Some(full) = settled(path) else {
        return false;
    };
    std::iter::once(home)
        .chain(projects.iter().map(PathBuf::as_path))
        .filter_map(|dir| crate::projects::tidy(dir).ok())
        .filter_map(|dir| under(&dir, &full))
        .any(|rel| {
            rel.split('/').all(|part| {
                !part.starts_with('.')
                    && !part.ends_with(['.', ' '])
                    && !part.contains([':', '~'])
                    && !part.eq_ignore_ascii_case("appdata")
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_files_are_told_by_name() {
        for yes in [
            ".env",
            "web/.env.local",
            "prod.env",
            "a/id_rsa",
            "x.pem",
            ".claude/settings.local.json",
        ] {
            assert!(is_private(yes), "{yes}");
        }
        for no in [
            ".env.example",
            "environment.ts",
            "keyboard.rs",
            "src/key.rs",
            "settings.json",
        ] {
            assert!(!is_private(no), "{no}");
        }
    }

    #[test]
    fn a_place_under_a_folder_keeps_its_spelling_and_cannot_climb_out() {
        let dir = Path::new("/home/josh/App");
        assert_eq!(
            under(dir, Path::new("/home/josh/App/Src/A.rs")).unwrap(),
            "Src/A.rs"
        );
        assert_eq!(under(dir, dir).unwrap(), "");
        assert!(under(dir, Path::new("/home/josh/App-old/a")).is_none());
        assert_eq!(joined(dir, "a/b").unwrap(), dir.join("a").join("b"));
        for bad in ["../x", "a/../../x", "C:/x", "a/b:stream"] {
            assert!(joined(dir, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_file_from_the_other_kind_of_system_lands_under_home() {
        let origin = Origin {
            path: "elsewhere".into(),
            in_project: None,
            in_memory: None,
            in_home: Some("Desktop/notes.md".into()),
            windows: !cfg!(windows),
        };
        let home = std::env::temp_dir();
        let land = |o: &Origin| {
            o.land(Path::new("p"), Path::new("m"), &home, "id")
                .expect("a place")
        };
        assert_eq!(land(&origin), home.join("Desktop").join("notes.md"));
        let loose = Origin {
            path: "C:\\tmp\\x.csv".into(),
            in_home: None,
            ..origin
        };
        let want = home.join("moved-sessions").join("id");
        assert_eq!(land(&loose), want.join("C").join("tmp").join("x.csv"));
    }

    #[test]
    fn a_box_may_not_write_where_things_run_by_themselves() {
        let home = std::env::temp_dir().join(format!("wf-open-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        let open = |p: &str| is_open_to_boxes(&home.join(p), &home, &[]);
        assert!(open("Downloads/a.txt") && open("new/deep/a.txt"));
        for bad in [
            ".ssh/authorized_keys",
            "AppData/x",
            "Downloads/.git/hooks/x",
            "a/../.bashrc",
        ] {
            assert!(!open(bad), "{bad}");
        }
        assert!(!is_open_to_boxes(
            &std::env::temp_dir().join("x"),
            &home,
            &[]
        ));
        let _ = std::fs::remove_dir_all(&home);
    }
}
