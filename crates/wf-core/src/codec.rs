//! Frames on the socket: a `u32` little-endian length, then that many bytes of
//! MessagePack with named fields (L2 D2).
//!
//! Named rather than positional so adding a field is a `#[serde(default)]`
//! rather than a silent misparse; rmp-serde writes enum variants by name either
//! way, so reordering a variant is safe too.
//!
//! **Not cancel-safe.** A read abandoned half way leaves the stream mid-frame.
//! Each end therefore reads on a task of its own and hands whole messages over a
//! channel, rather than reading inside a `select!`.

use std::io;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Larger than any honest frame — a full screen of a 500-column terminal is a
/// few hundred KiB — and small enough that a garbage length is refused before
/// it is allocated.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

pub fn encode<T: Serialize>(msg: &T) -> io::Result<Vec<u8>> {
    let body = rmp_serde::to_vec_named(msg).map_err(io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "message too large for one frame",
        ));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub async fn write<W, T>(w: &mut W, msg: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    w.write_all(&encode(msg)?).await?;
    w.flush().await
}

/// `Ok(None)` when the other end closed cleanly between frames.
pub async fn read<R, T>(r: &mut R) -> io::Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a {len}-byte frame is over the limit"),
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    rmp_serde::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{EntityId, Event, Request};
    use crate::screen::Grid;

    #[tokio::test]
    async fn messages_come_back_as_they_went() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        let sent = vec![
            Request::Hello { fingerprint: 42 },
            Request::Input {
                session: EntityId(3),
                data: b"\x1b[A\r".to_vec(),
            },
        ];
        for msg in &sent {
            write(&mut a, msg).await.unwrap();
        }
        drop(a);
        let mut got = Vec::new();
        while let Some(msg) = read::<_, Request>(&mut b).await.unwrap() {
            got.push(msg);
        }
        assert_eq!(got, sent);
    }

    #[tokio::test]
    async fn a_screen_frame_survives_the_wire() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        let mut grid = Grid::blank(4, 2);
        grid.lines[1].0[2].0 = '字';
        grid.lines[1].0[2].1 = 2;
        grid.lines[1].0[3].1 = 0;
        grid.lines[0].0[0].5 = vec!['\u{301}'];
        let frame = Event::Screen(grid.diff(None, EntityId(1)).unwrap());
        write(&mut a, &frame).await.unwrap();
        assert_eq!(read::<_, Event>(&mut b).await.unwrap(), Some(frame));
    }

    #[tokio::test]
    async fn a_length_over_the_limit_is_refused_before_it_is_read() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        let err = read::<_, Request>(&mut b).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
