//! The daemon binary, built for a test rather than hoped for — shared by the
//! tests that need the real executable (`launch.rs`, and `remote.rs`, which
//! runs it as the relay a host on another machine is reached through).

use std::path::{Path, PathBuf};
use std::process::Command;

/// The file name of the daemon on this platform.
pub const DAEMON: &str = if cfg!(windows) {
    "wf-daemon.exe"
} else {
    "wf-daemon"
};

/// The daemon this test runs against, built now rather than found.
///
/// There is no `CARGO_BIN_EXE_wf-daemon` to ask for — cargo sets that only for
/// binaries of the *same* package — so the build is asked for directly, with
/// the cargo that is running this test and in the profile this test binary
/// itself came out of.
///
/// **Cargo is asked where it put it, rather than guessed at.** A guessed path
/// is how a stale binary gets used, and a stale binary is the whole of T23: a
/// cross-compiled run (`--target`) builds for the host and leaves the binary
/// somewhere else entirely, so guessing would pick up whatever cross-built
/// leftovers happened to be sitting in this directory and quietly test those.
pub fn build_daemon() -> PathBuf {
    let dir = profile_dir();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "build",
            "-p",
            "wf-daemon",
            "--profile",
            &profile_of(&dir),
            "--message-format=json-render-diagnostics",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo can be run from a test cargo itself started");
    assert!(
        out.status.success(),
        "`cargo build -p wf-daemon` failed; this test cannot run without it:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let daemon = built_executable(&String::from_utf8_lossy(&out.stdout), DAEMON)
        .expect("cargo says where it put the binary it just built");
    assert!(
        daemon.starts_with(&dir),
        "cargo built the daemon at {}, but this test runs out of {}.\n\
         That is a cross-compiled run (`--target`): the daemon was built for the \
         host, and anything sitting in this directory is exactly the stale binary \
         T23 exists to stop being used.",
        daemon.display(),
        dir.display()
    );
    daemon
}

/// The last executable named `name` in cargo's JSON messages.
///
/// Scanned by hand rather than parsed: it is one string with one escape rule to
/// honour — a Windows path is mostly backslashes — and taking on a JSON parser
/// for it would be the larger thing to justify. `name` is checked because build
/// scripts are artifacts with executables too.
pub fn built_executable(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .split("\"executable\":\"")
        .skip(1)
        .filter_map(json_string)
        .map(PathBuf::from)
        .filter(|path| path.file_name().is_some_and(|f| f == name))
        .last()
}

/// A JSON string body, from just after its opening quote to just before its
/// closing one, with its escapes undone.
pub fn json_string(from: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = from.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            _ => out.push(c),
        }
    }
    None
}

/// `target/<profile>/`, from wherever under it cargo put this test.
///
/// Two layouts: up to cargo 1.99 a test is `target/<profile>/deps/<test>`;
/// from 1.100 it is `target/<profile>/build/<package>/<hash>/out/<test>`. The
/// second took this helper's old answer, "two folders up", to the hash, and
/// cargo was asked to build in a profile named after it. So the folder above
/// `deps`, or else above the nearest `build`, whichever this test is in.
fn profile_dir() -> PathBuf {
    let me = std::env::current_exe().expect("a test binary has a path");
    profile_dir_of(&me).unwrap_or_else(|| {
        panic!(
            "{} is in neither target/<profile>/deps/ nor target/<profile>/build/",
            me.display()
        )
    })
}

/// [`profile_dir`] for a test binary at `exe`.
pub fn profile_dir_of(exe: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    if parent.file_name().is_some_and(|n| n == "deps") {
        return parent.parent().map(Path::to_path_buf);
    }
    exe.ancestors()
        .find(|dir| dir.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// The `--profile` name for a build directory. `dev` is the one profile whose
/// directory is not called after it; every other profile's is.
pub fn profile_of(dir: &Path) -> String {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if name == "debug" {
        "dev".to_string()
    } else {
        name.into_owned()
    }
}
