//! Many files as one stream, and back.
//!
//! Each file is a header (its length as four bytes, then JSON), the file's
//! bytes, and a checksum of them; a last header says how many there were. The
//! count is the point: ssh guarantees the bytes it delivers, not that it
//! delivered them all, and a stream that stops early must never be taken for
//! a small one.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// A header longer than this is not one.
const HEADER: u32 = 1 << 20;

#[derive(Serialize, Deserialize)]
enum Head<T> {
    File { what: T, len: u64 },
    End { files: u64 },
}

pub struct Writer<W: Write> {
    out: W,
    files: u64,
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Writer<W> {
        Writer { out, files: 0 }
    }

    fn head<T: Serialize>(&mut self, head: &Head<T>) -> io::Result<()> {
        let text = serde_json::to_vec(head).map_err(io::Error::other)?;
        self.out.write_all(&(text.len() as u32).to_le_bytes())?;
        self.out.write_all(&text)
    }

    pub fn bytes<T: Serialize>(&mut self, what: T, bytes: &[u8]) -> io::Result<()> {
        self.put(what, bytes.len() as u64, bytes)
    }

    /// The file at `path`, as long as it is now. One still growing is cut
    /// there; one that shrank while it was read is an error, not padding.
    pub fn file<T: Serialize>(&mut self, what: T, path: &Path) -> io::Result<()> {
        let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
        let file = File::open(path).map_err(named)?;
        let len = file.metadata()?.len();
        self.put(what, len, file).map_err(named)
    }

    fn put<T: Serialize>(&mut self, what: T, len: u64, from: impl Read) -> io::Result<()> {
        self.head(&Head::File { what, len })?;
        let sum = copy(from, &mut self.out, len)?;
        self.out.write_all(&sum.to_le_bytes())?;
        self.files += 1;
        Ok(())
    }

    pub fn end(mut self) -> io::Result<()> {
        let files = self.files;
        self.head(&Head::<()>::End { files })?;
        self.out.flush()
    }
}

/// Read a whole stream into `dir`, one numbered file each, checked. Nothing
/// is returned unless all of it arrived.
pub fn read<T: DeserializeOwned>(mut from: impl Read, dir: &Path) -> io::Result<Vec<(T, PathBuf)>> {
    let mut found = Vec::new();
    loop {
        let mut len = [0; 4];
        from.read_exact(&mut len).map_err(cut_short)?;
        let len = u32::from_le_bytes(len);
        if len > HEADER {
            return Err(io::Error::other("what arrived is not a package of files"));
        }
        let mut text = vec![0; len as usize];
        from.read_exact(&mut text).map_err(cut_short)?;
        match serde_json::from_slice(&text).map_err(io::Error::other)? {
            Head::End { files } if files == found.len() as u64 => return Ok(found),
            Head::End { .. } => return Err(io::Error::other("some of the files did not arrive")),
            Head::File { what, len } => {
                let path = dir.join(found.len().to_string());
                let mut file = File::create(&path)?;
                let sum = copy(&mut from, &mut file, len).map_err(cut_short)?;
                let mut said = [0; 8];
                from.read_exact(&mut said).map_err(cut_short)?;
                if u64::from_le_bytes(said) != sum {
                    return Err(io::Error::other("a file arrived damaged"));
                }
                found.push((what, path));
            }
        }
    }
}

fn cut_short(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::UnexpectedEof {
        io::Error::other("the transfer stopped part way")
    } else {
        e
    }
}

/// Exactly `len` bytes across, and their checksum (FNV-1a).
fn copy(mut from: impl Read, to: &mut impl Write, len: u64) -> io::Result<u64> {
    let mut sum = 0xcbf2_9ce4_8422_2325_u64;
    let mut left = len;
    let mut buffer = vec![0; 64 * 1024];
    while left > 0 {
        let want = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        let got = from.read(&mut buffer[..want])?;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        for byte in &buffer[..got] {
            sum = (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        to.write_all(&buffer[..got])?;
        left -= got as u64;
    }
    Ok(sum)
}

/// Whether two files hold the same bytes.
pub fn same(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let mut left = a.metadata()?.len();
    if left != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    while left > 0 {
        let n = x.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

/// Put `from` at `to`, whole or not at all: written beside it, then renamed.
pub fn place(from: &Path, to: &Path, exec: bool) -> io::Result<()> {
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", to.display()));
    let dir = to
        .parent()
        .ok_or_else(|| io::Error::other(format!("{} is not a file", to.display())))?;
    std::fs::create_dir_all(dir).map_err(named)?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let beside = dir.join(format!(".{name}.{}", std::process::id()));
    let done = std::fs::copy(from, &beside)
        .and_then(|_| set_executable(&beside, exec))
        .and_then(|()| std::fs::rename(&beside, to));
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done.map_err(named)
}

#[cfg(unix)]
fn set_executable(path: &Path, exec: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if exec { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path, _exec: bool) -> io::Result<()> {
    Ok(())
}

/// Whether a file may be run, where the file system says.
#[cfg(unix)]
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o100 != 0)
}

#[cfg(not(unix))]
pub fn is_executable(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out_and_a_stream_cut_anywhere_is_refused() {
        let dir = std::env::temp_dir().join(format!("wf-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = Vec::new();
        let mut w = Writer::new(&mut bytes);
        w.bytes("one", b"hello").unwrap();
        w.bytes("empty", b"").unwrap();
        w.end().unwrap();
        let back: Vec<(String, PathBuf)> = read(&bytes[..], &dir).unwrap();
        assert_eq!(back[0].0, "one");
        assert_eq!(std::fs::read(&back[0].1).unwrap(), b"hello");
        assert_eq!(std::fs::read(&back[1].1).unwrap(), b"");
        for cut in 0..bytes.len() {
            assert!(read::<String>(&bytes[..cut], &dir).is_err(), "cut at {cut}");
        }
        let at = bytes.windows(5).position(|w| w == b"hello").unwrap();
        bytes[at] = b'j';
        assert!(read::<String>(&bytes[..], &dir).is_err(), "damaged");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
