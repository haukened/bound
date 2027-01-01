//! The least that reaches a relay on this same computer, for trying things out and for tests. It has no TLS, so
//! it goes nowhere else.
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Shutdown, TcpStream},
};

use super::{Head, PIECE};

pub struct Carrier;

impl Carrier {
    pub fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub fn open(&self, head: &Head, body: Vec<u8>) -> io::Result<Exchange> {
        let Head { method, place, headers, length, patience } = head;
        let ip = place.host.parse().ok().filter(|ip: &IpAddr| place.is_plain && ip.is_loopback()).ok_or(io::ErrorKind::Unsupported)?;
        let stream = TcpStream::connect_timeout(&(ip, place.port).into(), *patience)?;
        stream.set_read_timeout(Some(*patience))?;
        stream.set_write_timeout(Some(*patience))?;
        // Before 1.1, an answer simply ended with the connection.
        let mut first = format!("{method} {} HTTP/1.0\r\nHost: {}:{}\r\nUser-Agent: Bound\r\n{headers}", place.path, place.host, place.port);
        if *length > 0 || *method != "GET" {
            first += &format!("Content-Length: {length}\r\n");
        }
        Ok(Exchange { stream, first: [first.as_bytes(), b"\r\n", &body].concat(), arrived: vec![], left: None })
    }
}

pub struct Exchange {
    stream: TcpStream,
    /// The head, and the body if it's short.
    first: Vec<u8>,
    /// Of the body, along with the head of the answer.
    arrived: Vec<u8>,
    /// How much of the body is still to come, if that's known. The relay may keep the connection after that.
    left: Option<u64>,
}

/// Each system has its own word for it.
fn in_time<T>(result: io::Result<T>) -> io::Result<T> {
    result.map_err(|error| if error.kind() == io::ErrorKind::WouldBlock { io::ErrorKind::TimedOut.into() } else { error })
}

impl Exchange {
    /// Ends whatever it waits for.
    pub fn wake(&self) -> io::Result<Box<dyn FnOnce() + Send>> {
        let stream = self.stream.try_clone()?;
        Ok(Box::new(move || drop(stream.shutdown(Shutdown::Both))))
    }

    /// Sends the head, and the body it was opened with.
    pub fn send(&mut self) -> io::Result<()> {
        let first = std::mem::take(&mut self.first);
        self.write(first)
    }

    pub fn write(&mut self, piece: Vec<u8>) -> io::Result<()> {
        in_time(self.stream.write_all(&piece))
    }

    /// The status, and how long the body is, if that's known.
    pub fn answer(&mut self) -> io::Result<(u16, Option<u64>)> {
        let mut all = vec![];
        let end = loop {
            if let Some(end) = all.windows(4).position(|end| end == b"\r\n\r\n") {
                break end;
            }
            let more = self.read()?;
            if more.is_empty() || all.len() > PIECE {
                return Err(io::ErrorKind::InvalidData.into());
            }
            all.extend(more);
        };
        self.arrived = all.split_off(end + 4);
        let head = String::from_utf8_lossy(&all);
        let mut lines = head.lines();
        let status = lines.next().and_then(|line| line.split(' ').nth(1)?.parse().ok()).ok_or(io::ErrorKind::InvalidData)?;
        let length = lines.filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
        self.left = length.and_then(|(_, value)| value.trim().parse().ok());
        Ok((status, self.left))
    }

    /// Some of the body. Nothing once that's over.
    pub fn read(&mut self) -> io::Result<Vec<u8>> {
        let mut piece = std::mem::take(&mut self.arrived);
        if piece.is_empty() && self.left != Some(0) {
            piece.resize(PIECE, 0);
            let count = in_time(self.stream.read(&mut piece))?;
            piece.truncate(count);
        }
        self.left = self.left.map(|left| left.saturating_sub(piece.len() as u64));
        Ok(piece)
    }
}
