//! Finds other devices on the network, and carries bytes to and from them.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel},
    thread,
    time::Duration,
};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo, TxtProperties, TxtProperty};

use crate::{
    bluetooth::{Stream, Writer},
    failure::{Done, Failure},
    hellos::Tags,
};

/// What a device advertises itself as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    /// The owner's devices, and people.
    Bound,
    /// Adding a device or a person.
    Pairing,
}

impl Service {
    fn domain(self) -> &'static str {
        match self {
            Self::Bound => "_bound._tcp.local.",
            Self::Pairing => "_bound-pair._tcp.local.",
        }
    }
}

pub enum Event<C> {
    /// The owner wants something, or a job is done.
    Own(C),
    /// A device advertises this name here, with these tags for people. Also when the tags changed.
    Found(Service, String, Vec<SocketAddr>, Tags),
    /// It doesn't any more.
    Gone(Service, String),
    Accepted(Service, TcpStream),
    /// How connecting to a name went.
    Connected(Service, String, Option<TcpStream>),
    Received(u64, Vec<u8>),
    /// The network has taken everything that was sent before.
    Drained(u64),
    Closed(u64),
}

enum Order {
    Send(Vec<u8>),
    SayWhenDrained,
    Close,
}

/// The end of a connection that's written to, which may take a while.
trait Writing: Send + 'static {
    /// Returns `false` if the connection is gone.
    fn write(&mut self, bytes: &[u8]) -> bool;
    /// Closes the connection once the other device has everything.
    fn finish(self);
}

impl Writing for TcpStream {
    fn write(&mut self, bytes: &[u8]) -> bool {
        self.write_all(bytes).is_ok()
    }

    fn finish(self) {
        let _ = self.shutdown(Shutdown::Write);
        thread::sleep(Duration::from_secs(1));
        let _ = self.shutdown(Shutdown::Both);
    }
}

impl Writing for Writer {
    fn write(&mut self, bytes: &[u8]) -> bool {
        Writer::write(self, bytes)
    }

    fn finish(self) {
        Writer::finish(self);
    }
}

pub struct Net<C> {
    /// Only once something has to be found.
    daemon: Option<ServiceDaemon>,
    events: SyncSender<Event<C>>,
    pub arriving: Receiver<Event<C>>,
    writers: BTreeMap<u64, Sender<Order>>,
    last: u64,
}

/// Where another device on the same network can reach this one. Not over a VPN, or anything else with only two ends.
pub fn attached_networks() -> Vec<IpAddr> {
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    let usable = all.iter().filter(|one| one.is_oper_up() && !one.is_p2p() && !one.is_loopback() && !one.is_link_local());
    let mut addresses: Vec<_> = usable.map(|one| one.ip()).collect();
    // A QR code has room for two.
    addresses.sort_by_key(IpAddr::is_ipv6);
    addresses
}

/// Whether there's any network that another device could be on. Two PCs on one cable are enough.
pub fn has_network() -> bool {
    if_addrs::get_if_addrs().unwrap_or_default().iter().any(|one| one.is_oper_up() && !one.is_p2p() && !one.is_loopback())
}

/// The first part of a service's full name.
fn name(full: &str) -> String {
    full.split('.').next().unwrap_or_default().to_owned()
}

/// The tags are the entries `0` to `3` of the TXT record.
fn record(tags: &Tags) -> Vec<TxtProperty> {
    tags.iter().enumerate().map(|(key, tags)| TxtProperty::from((key, tags))).collect()
}

fn tags(record: &TxtProperties) -> Tags {
    (0..4).filter_map(|key| record.get_property_val(&key.to_string())?.map(Into::into)).collect()
}

impl<C: Send + 'static> Net<C> {
    pub fn new() -> Self {
        // A full queue makes the threads that read wait, which slows the other side down.
        let (events, arriving) = sync_channel(64);
        Self { daemon: None, events, arriving, writers: BTreeMap::new(), last: 0 }
    }

    fn daemon(&mut self) -> Done<&ServiceDaemon> {
        if self.daemon.is_none() {
            self.daemon = Some(ServiceDaemon::new()?);
        }
        self.daemon.as_ref().ok_or(Failure::Other("mdns", None))
    }

    pub fn events(&self) -> SyncSender<Event<C>> {
        self.events.clone()
    }

    /// Listens on any free port, and returns it.
    pub fn listen(&self, service: Service) -> Done<u16> {
        let listener = TcpListener::bind("[::]:0").or_else(|_| TcpListener::bind("0.0.0.0:0"))?;
        let port = listener.local_addr()?.port();
        // On Windows, one for IPv6 doesn't take IPv4 as well.
        let also = if cfg!(windows) { TcpListener::bind(("0.0.0.0", port)).ok() } else { None };
        for listener in [Some(listener), also].into_iter().flatten() {
            let events = self.events.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = events.send(Event::Accepted(service, stream));
                }
            });
        }
        Ok(port)
    }

    /// Also gives a name that's there already other tags.
    pub fn advertise(&mut self, service: Service, name: &str, port: u16, tags: &Tags) -> Done {
        // Two PCs mustn't have the same.
        let mut host = [0; 8];
        getrandom::fill(&mut host)?;
        let host = format!("bound-{:016x}.local.", u64::from_le_bytes(host));
        let info = ServiceInfo::new(service.domain(), name, &host, "", port, record(tags))?;
        Ok(self.daemon()?.register(info.enable_addr_auto())?)
    }

    pub fn stop_advertising(&self, service: Service, name: &str) {
        if let Some(daemon) = &self.daemon {
            let _ = daemon.unregister(&format!("{name}.{}", service.domain()));
        }
    }

    pub fn browse(&mut self, service: Service) -> Done {
        let (events, found) = (self.events.clone(), self.daemon()?.browse(service.domain())?);
        thread::spawn(move || {
            while let Ok(event) = found.recv() {
                let event = match event {
                    ServiceEvent::ServiceResolved(info) => {
                        let port = info.get_port();
                        let places = info.get_addresses_v4().into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
                        Event::Found(service, name(info.get_fullname()), places, tags(info.get_properties()))
                    }
                    ServiceEvent::ServiceRemoved(_, full) => Event::Gone(service, name(&full)),
                    _ => continue,
                };
                if events.send(event).is_err() {
                    return;
                }
            }
        });
        Ok(())
    }

    /// Says `Connected` once it knows.
    pub fn connect(&self, service: Service, name: &str, places: &[SocketAddr]) {
        let (events, name, places) = (self.events.clone(), name.to_owned(), places.to_vec());
        thread::spawn(move || {
            let stream = places.iter().find_map(|place| TcpStream::connect_timeout(place, Duration::from_secs(5)).ok());
            let _ = events.send(Event::Connected(service, name, stream));
        });
    }

    pub fn start(&mut self, stream: TcpStream) -> Option<u64> {
        let _ = stream.set_nodelay(true);
        let mut reading = stream.try_clone().ok()?;
        let mut buffer = vec![0; 1 << 18];
        let read = move || match reading.read(&mut buffer) {
            Ok(count @ 1..) => buffer.get(..count).map(Into::into),
            _ => None,
        };
        Some(self.carry(read, stream))
    }

    pub fn start_bluetooth(&mut self, stream: Stream) -> u64 {
        let Stream { mut reader, writer } = stream;
        self.carry(move || reader.read(), writer)
    }

    /// Passes on what's read until there's nothing more, and has the writer do what it's told.
    fn carry(&mut self, mut read: impl FnMut() -> Option<Vec<u8>> + Send + 'static, mut writing: impl Writing) -> u64 {
        self.last += 1;
        let number = self.last;
        let events = self.events.clone();
        thread::spawn(move || {
            while let Some(bytes) = read() {
                if events.send(Event::Received(number, bytes)).is_err() {
                    return;
                }
            }
            let _ = events.send(Event::Closed(number));
        });
        let (orders, queue) = channel();
        let events = self.events.clone();
        thread::spawn(move || {
            while let Ok(order) = queue.recv() {
                match order {
                    Order::Send(bytes) => {
                        if !writing.write(&bytes) {
                            return;
                        }
                    }
                    Order::SayWhenDrained => {
                        let _ = events.send(Event::Drained(number));
                    }
                    Order::Close => return writing.finish(),
                }
            }
        });
        self.writers.insert(number, orders);
        number
    }

    pub fn send(&self, number: u64, bytes: Vec<u8>) {
        self.order(number, Order::Send(bytes));
    }
    pub fn say_when_drained(&self, number: u64) {
        self.order(number, Order::SayWhenDrained);
    }
    pub fn close(&mut self, number: u64) {
        self.order(number, Order::Close);
        self.writers.remove(&number);
    }

    fn order(&self, number: u64, order: Order) {
        if let Some(writer) = self.writers.get(&number) {
            let _ = writer.send(order);
        }
    }

    pub fn stop(&mut self) {
        for number in self.writers.keys().copied().collect::<Vec<_>>() {
            self.close(number);
        }
        if let Some(done) = self.daemon.take().and_then(|daemon| daemon.shutdown().ok()) {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_any_bytes() {
        let all: Tags = vec![vec![0, 255, b'=', 7], b"text".to_vec(), vec![1; 240]];
        let info = ServiceInfo::new(Service::Bound.domain(), "name", "host.local.", "", 1, record(&all));
        assert_eq!(info.map(|info| tags(info.get_properties())), Ok(all));
    }
}
