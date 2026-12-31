//! Bodies of requests that aren't parts, while they arrive. Whoever signed one has signed its body too,
//! so nobody has proved anything before it's here.
use std::{net::IpAddr, ops::Deref, time::Duration};

use axum::body::{BodyDataStream, HttpBody as _};
use bound_domain::{DropId, EntryHash};
use futures_util::StreamExt as _;
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::{Instant, timeout_at},
};

use crate::gate::{Crowd, Place, client};

/// Most bodies are smaller than this, also a batch of 100 prekeys. More takes one of the few large places,
/// but only once that much has arrived, so a few who say that they'll send a lot don't keep others out.
pub const SMALL_BODY: usize = 160 * 1024;
/// The same for logs. Most have a few devices.
pub const SMALL_LOG: usize = 64 * 1024;
/// How much more room is made at once for a body that didn't say how long it is.
const STEP: usize = 1024 * 1024;
/// How long a body may stand still.
const IDLE: Duration = Duration::from_secs(20);
/// How long a body may take, plus what it needs at these speeds, in bytes per second. The second is for
/// what's beyond a small one.
const LONGEST: Duration = Duration::from_secs(30);
const SLOWEST_SMALL: u64 = 1024;
const SLOWEST_LARGE: u64 = 8 * 1024;
/// How many places one client may take at once.
const MAX_EACH: usize = 4;
const MAX_LARGE_EACH: usize = 2;

/// Whom a body says it's from.
#[derive(Clone, Copy)]
pub enum Source {
    /// A device of an identity that's here.
    Owner(EntryHash),
    /// Somebody with the key of a drop that's here.
    Visitor(DropId),
    /// Log entries for an identity that's here. Anyone may bring them.
    Log(EntryHash),
    /// Anyone else, such as a new identity.
    Anyone,
}

/// Why there's no body.
#[derive(Debug, PartialEq, Eq)]
pub enum NotRead {
    /// There's no place now.
    Busy,
    /// It stopped coming.
    Stalled,
    /// It's longer than this request may be.
    TooLong,
}

/// Places for one sort of source.
struct Places {
    /// The most bytes in a small one.
    small_bytes: usize,
    small: Semaphore,
    most_small: usize,
    large: Semaphore,
    most_large: usize,
    each_client: Crowd<(bool, String)>,
    /// By identity or drop. Its ID isn't a proof, so this is more than one client can take.
    each_name: Crowd<(bool, [u8; 32])>,
}

/// A body that arrived. It keeps its places until it's dropped, as it takes up memory until then.
#[derive(Default)]
pub struct Arrived<'a> {
    bytes: Vec<u8>,
    _small: Option<Taken<'a>>,
    _large: Option<Taken<'a>>,
}

impl Deref for Arrived<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

/// A place that's taken.
type Taken<'a> = (SemaphorePermit<'a>, Place<'a, (bool, String)>, Option<Place<'a, (bool, [u8; 32])>>);

impl Places {
    fn new(small_bytes: usize, small: usize, large: usize) -> Self {
        let (each_client, each_name) = (Crowd::default(), Crowd::default());
        Self { small_bytes, small: Semaphore::new(small), most_small: small, large: Semaphore::new(large), most_large: large, each_client, each_name }
    }

    fn enter(&self, is_large: bool, ip: IpAddr, name: Option<[u8; 32]>) -> Option<Taken<'_>> {
        let (all, each, of_name) = match is_large {
            false => (&self.small, MAX_EACH, self.most_small / 4),
            true => (&self.large, MAX_LARGE_EACH, self.most_large * 3 / 4),
        };
        let place = self.each_client.enter((is_large, client(ip)), each)?;
        let named = match name {
            Some(name) => Some(self.each_name.enter((is_large, name), of_name)?),
            None => None,
        };
        Some((all.try_acquire().ok()?, place, named))
    }
}

/// Places for all bodies. Each sort of source has its own, so that none can keep out another. The
/// large ones need at most about 135 MB of memory together, and the small ones 40 MB.
pub struct Bodies {
    owners: Places,
    visitors: Places,
    logs: Places,
    others: Places,
}

impl Default for Bodies {
    fn default() -> Self {
        Self {
            owners: Places::new(SMALL_BODY, 96, 4),
            visitors: Places::new(SMALL_BODY, 64, 4),
            logs: Places::new(SMALL_LOG, 96, 4),
            others: Places::new(SMALL_LOG, 96, 3),
        }
    }
}

impl Bodies {
    /// Reads a body of at most this many bytes. What's left of it stays in `body`.
    pub async fn read(&self, source: Source, ip: IpAddr, body: &mut BodyDataStream, most: usize) -> Result<Arrived<'_>, NotRead> {
        let (places, name) = match source {
            Source::Owner(identity) => (&self.owners, Some(identity.0)),
            Source::Visitor(drop) => (&self.visitors, Some(drop.0)),
            Source::Log(identity) => (&self.logs, Some(identity.0)),
            Source::Anyone => (&self.others, None),
        };
        let small = Some(places.enter(false, ip, name).ok_or(NotRead::Busy)?);
        let mut large = None;
        // Making exactly the room that's needed, and once, takes the least memory. Room that stays empty
        // takes none.
        let length = body.size_hint().exact().and_then(|length| usize::try_from(length).ok()).unwrap_or(0).min(most);
        let mut all = Vec::with_capacity(length.min(places.small_bytes));
        let mut end = Instant::now() + LONGEST;
        loop {
            let next = timeout_at(end.min(Instant::now() + IDLE), body.next()).await.map_err(|_| NotRead::Stalled)?;
            let Some(bytes) = next else { return Ok(Arrived { bytes: all, _small: small, _large: large }) };
            let bytes = bytes.map_err(|_| NotRead::Stalled)?;
            if all.len() + bytes.len() > most {
                return Err(NotRead::TooLong);
            }
            let is_large = all.len() + bytes.len() > places.small_bytes;
            if is_large && large.is_none() {
                large = Some(places.enter(true, ip, name).ok_or(NotRead::Busy)?);
            }
            end += Duration::from_micros(bytes.len() as u64 * 1_000_000 / if is_large { SLOWEST_LARGE } else { SLOWEST_SMALL });
            if all.capacity() - all.len() < bytes.len() {
                let step = if is_large { STEP } else { places.small_bytes - all.len() };
                all.reserve_exact(bytes.len().max(step).max(length.saturating_sub(all.len())));
            }
            all.extend_from_slice(&bytes);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use axum::body::Body;
    use futures_util::stream;

    use super::*;

    const ONE: Source = Source::Owner(EntryHash([1; 32]));
    const TWO: Source = Source::Owner(EntryHash([2; 32]));

    fn ip(n: u8) -> IpAddr {
        [203, 0, 113, n].into()
    }

    /// A body that comes in pieces of this many bytes, one after each pause.
    fn slow(pieces: usize, bytes: usize, pause: Duration) -> BodyDataStream {
        let pieces = stream::iter(0..pieces).then(move |_| async move {
            tokio::time::sleep(pause).await;
            Ok::<_, std::io::Error>(vec![1; bytes])
        });
        Body::from_stream(pieces).into_data_stream()
    }

    /// A body of which this much comes, and then nothing.
    fn stalled(bytes: usize) -> BodyDataStream {
        let start = stream::iter([Ok::<_, std::io::Error>(vec![1; bytes])]);
        Body::from_stream(start.chain(stream::pending())).into_data_stream()
    }

    #[tokio::test(start_paused = true)]
    async fn slow_bodies_arrive_and_stalled_ones_dont() {
        let bodies = Bodies::default();
        let started = Instant::now();
        let read = async |mut body| bodies.read(ONE, ip(1), &mut body, 1024 * 1024).await.map(|bytes| bytes.len());
        // 1.5 KB each second, and a list at 10 KB each second.
        assert_eq!(read(slow(40, 1536, Duration::from_secs(1))).await, Ok(40 * 1536));
        assert_eq!(read(slow(100, 10_240, Duration::from_secs(1))).await, Ok(1_024_000));
        // It stood still for a while.
        assert_eq!(read(slow(2, 3000, Duration::from_secs(15))).await, Ok(6000));
        assert_eq!(read(slow(2, 1024 * 1024, Duration::ZERO)).await, Err(NotRead::TooLong));
        assert_eq!(started.elapsed().as_secs(), 40 + 100 + 30);

        for (body, seconds) in [(stalled(1), 20), (stalled(500_000), 20), (slow(100, 1, Duration::from_secs(10)), 30)] {
            let started = Instant::now();
            assert_eq!(read(body).await, Err(NotRead::Stalled));
            assert_eq!(started.elapsed().as_secs(), seconds);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_takes_every_place() {
        let bodies = Bodies::default();
        let busy = async |source, from: std::ops::Range<u8>, bytes| {
            let all = from.flat_map(|n| (0..MAX_EACH).map(move |_| n)).map(|n| {
                let bodies = &bodies;
                async move { bodies.read(source, ip(n), &mut stalled(bytes), 1024 * 1024).await }
            });
            futures_util::future::join_all(all).await
        };
        let reads = async |source, n, bytes| {
            tokio::time::sleep(Duration::from_secs(1)).await;
            bodies.read(source, ip(n), &mut slow(1, bytes, Duration::ZERO), 1024 * 1024).await.map(|_| ())
        };
        // One client, with all that it can take. Others go on, also with the same identity.
        for bytes in [1, SMALL_BODY + 1] {
            let (_, same, other) = tokio::join!(busy(ONE, 0..1, bytes), reads(ONE, 0, bytes), reads(ONE, 1, bytes));
            assert_eq!((same, other), (Err(NotRead::Busy), Ok(())));
        }
        // Many clients that name one identity don't stop the others.
        for bytes in [1, SMALL_BODY + 1] {
            let (_, same, other) = tokio::join!(busy(ONE, 0..40, bytes), reads(ONE, 100, bytes), reads(TWO, 100, bytes));
            assert_eq!((same, other), (Err(NotRead::Busy), Ok(())));
        }
        // And strangers stop only strangers.
        let (_, stranger, owner, log) = tokio::join!(
            busy(Source::Anyone, 0..40, 1),
            reads(Source::Anyone, 100, 1),
            reads(ONE, 100, 1),
            reads(Source::Log(EntryHash([1; 32])), 100, 1)
        );
        assert_eq!((stranger, owner, log), (Err(NotRead::Busy), Ok(()), Ok(())));
        assert_eq!(reads(ONE, 0, SMALL_BODY + 1).await, Ok(()), "every place is free again");
    }
}
