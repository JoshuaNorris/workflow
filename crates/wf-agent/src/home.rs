//! Where a project's code lives online, spelled one way (M3.27).
//!
//! Two machines' copies of one project are told apart from two projects by
//! this: the same repository's `origin`, however each machine's git happens to
//! have it written. `https://github.com/Owner/Repo.git`,
//! `git@github.com:Owner/Repo` and `ssh://git@github.com/Owner/Repo/` are one
//! home, `github.com/owner/repo`. Credentials in the address never survive it,
//! because the answer goes on the wire and into files on another machine.

use std::path::Path;

use crate::worktree;

/// The home of the repository at `repo`, empty when it has no `origin`, or
/// `None` when git could not be asked — which is not a reason to forget the
/// home it had.
pub fn of(repo: &Path) -> Option<String> {
    worktree::origin_url(repo).ok().map(|url| spell(&url))
}

/// One spelling for a remote's address: host and path, lower case, with no
/// scheme, user, password, port, `.git` or trailing slash. A local path, which
/// is a remote too, is kept as a path with its slashes turned one way.
pub fn spell(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return String::new();
    }
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        // `user@host:path`, git's short form for ssh — but not `C:\repo`.
        None => match url.split_once(':') {
            Some((host, path)) if host.len() > 1 && !host.contains(['/', '\\']) => {
                format!("{host}/{path}")
            }
            // A folder on disk: nothing in it is a host.
            _ => {
                return url
                    .trim_end_matches(['/', '\\'])
                    .replace('\\', "/")
                    .to_lowercase()
            }
        },
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest.as_str(), ""));
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    let path = path.trim_end_matches('/').to_lowercase();
    let path = path.strip_suffix(".git").unwrap_or(&path);
    let joined = if path.is_empty() {
        host.to_string()
    } else {
        format!("{host}/{path}")
    };
    joined.replace('\\', "/").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ways_of_writing_one_repository_are_one_home() {
        let home = "github.com/joshnorris-titan/mendix-agentic";
        for url in [
            "https://github.com/JoshNorris-Titan/mendix-agentic.git",
            "https://github.com/JoshNorris-Titan/mendix-agentic",
            "https://github.com/JoshNorris-Titan/mendix-agentic/",
            "git@github.com:JoshNorris-Titan/mendix-agentic.git",
            "ssh://git@github.com/JoshNorris-Titan/mendix-agentic",
            "ssh://git@github.com:22/JoshNorris-Titan/mendix-agentic.git",
        ] {
            assert_eq!(spell(url), home, "{url}");
        }
    }

    #[test]
    fn credentials_never_survive() {
        assert_eq!(
            spell("https://josh:ghp_secret@github.com/owner/repo.git"),
            "github.com/owner/repo"
        );
        assert!(!spell("https://token@example.com/x").contains("token"));
    }

    #[test]
    fn nothing_is_no_home_and_a_path_stays_a_path() {
        assert_eq!(
            spell("https://github.com/Owner/Repo.GIT"),
            "github.com/owner/repo"
        );
        assert_eq!(spell(""), "");
        assert_eq!(spell("  "), "");
        assert_eq!(spell(r"C:\repos\thing"), "c:/repos/thing");
    }
}
