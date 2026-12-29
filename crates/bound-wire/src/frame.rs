//! How messages are told apart on a connection: 1 byte of type, 4 of length, then the body.
use alloc::vec::Vec;

const HEADER: usize = 5;

/// One message on a connection. The body isn't checked yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Says what the body is.
    pub kind: u8,
    /// At most as long as the reader allowed.
    pub body: Vec<u8>,
}

/// The other side announced a message longer than allowed. Close the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong;

/// Writes one message.
///
/// # Panics
/// If the body is 4 GiB or longer, which no message is.
pub fn write_frame(kind: u8, body: &[u8]) -> Vec<u8> {
    #[expect(clippy::expect_used, reason = "every message has a limit far below this")]
    let length = u32::try_from(body.len()).expect("a message under 4 GiB");
    [&[kind], length.to_be_bytes().as_slice(), body].concat()
}

/// Finds messages in the bytes of one connection, however they were split up on the way.
#[derive(Default)]
pub struct FrameReader(Vec<u8>);

impl FrameReader {
    /// Adds bytes that arrived.
    pub fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// Takes out the next whole message. `limit` applies to its body, and is checked before the
    /// body arrives.
    pub fn next(&mut self, limit: usize) -> Result<Option<Frame>, TooLong> {
        let Some((&[kind, a, b, c, d], rest)) = self.0.split_first_chunk::<HEADER>() else { return Ok(None) };
        let length = u32::from_be_bytes([a, b, c, d]) as usize;
        if length > limit {
            return Err(TooLong);
        }
        let Some(body) = rest.get(..length) else { return Ok(None) };
        let frame = Frame { kind, body: body.into() };
        self.0.drain(..HEADER + length);
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn messages_survive_being_split_and_joined() {
        let bytes = [write_frame(1, b"one"), write_frame(2, b""), write_frame(3, &[7; 300])].concat();
        for size in [1, 2, 5, 7, 311, bytes.len()] {
            let mut reader = FrameReader::default();
            let mut found = Vec::new();
            for part in bytes.chunks(size) {
                reader.push(part);
                while let Some(frame) = reader.next(300).unwrap() {
                    found.push((frame.kind, frame.body.len()));
                }
            }
            assert_eq!(found, [(1, 3), (2, 0), (3, 300)]);
        }
    }

    #[test]
    fn a_long_message_is_refused_before_it_arrives() {
        let mut reader = FrameReader::default();
        reader.push(&[1, 0, 0, 1, 45]);
        assert_eq!(reader.next(300), Err(TooLong));
    }
}
