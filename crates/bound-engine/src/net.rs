//! Finds other devices on the network, and carries bytes to and from them.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use bound_ffi::AttachedNetwork;
use mdns_sd::{IfKind, IfPredicate, ServiceDaemon, ServiceEvent, ServiceInfo, TxtProperties, TxtProperty};

use crate::{
    bluetooth::{Stream, Writer},
    failure::{Done, Failure},
    hellos::Tags,
    platform::{Platform, System},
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
    /// Says that nothing more comes, and returns once what was written has left.
    fn finish(self);
}

impl Writing for Arc<TcpStream> {
    fn write(&mut self, bytes: &[u8]) -> bool {
        // Each part that's taken gives as long again, so a slow connection goes on.
        bytes.chunks(1 << 14).all(|part| self.as_ref().write_all(part).is_ok())
    }

    fn finish(self) {
        let _ = self.shutdown(Shutdown::Write);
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

/// Ends a connection at once, so that no thread waits for the other device any more.
type CutOff = Arc<dyn Fn() + Send + Sync>;

/// If the other device takes nothing for that long, it's gone.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// What was sent before a connection was closed has that long to arrive.
const LONGEST_END: Duration = Duration::from_secs(5);

struct Open {
    orders: Sender<Order>,
    cut_off: CutOff,
}

/// This device may have no room for another thread, which is no reason to stop.
pub fn on_a_thread(act: impl FnOnce() + Send + 'static) -> Done {
    Ok(thread::Builder::new().spawn(act).map(drop)?)
}

pub struct Net<C> {
    /// Only once something has to be found.
    daemon: Option<ServiceDaemon>,
    events: SyncSender<Event<C>>,
    arriving: Receiver<Event<C>>,
    open: BTreeMap<u64, Open>,
    /// Those that were closed, and when to cut them off.
    closing: Option<Sender<(Instant, CutOff)>>,
    last: u64,
    system: Arc<dyn System>,
    /// Which interfaces are cellular. Nothing on a PC.
    cellular: Option<Arc<dyn Fn() -> Vec<String> + Send + Sync>>,
}

/// The networks that another device could be on. Not a VPN, or anything else with only two ends, and not a cellular one.
fn networks(platform: &Platform) -> impl Iterator<Item = if_addrs::Interface> {
    let cellular = platform.phone.as_ref().map(|phone| (phone.cellular)()).unwrap_or_default();
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    all.into_iter().filter(move |one| one.is_oper_up() && !one.is_p2p() && !one.is_loopback() && !cellular.contains(&one.name))
}

/// Those with an address that another device can use.
fn usable_networks(platform: &Platform) -> impl Iterator<Item = if_addrs::Interface> {
    networks(platform).filter(|one| !one.is_link_local())
}

/// The same with how large they are, to find out which addresses are on them.
pub fn networks_around(platform: &Platform) -> Vec<AttachedNetwork> {
    let prefix = |one: &if_addrs::Interface| match &one.addr {
        if_addrs::IfAddr::V4(address) => address.prefixlen,
        if_addrs::IfAddr::V6(address) => address.prefixlen,
    };
    usable_networks(platform).map(|one| AttachedNetwork { ip: one.ip().to_string(), prefix: prefix(&one) }).collect()
}

/// Where another device on the same network can reach this one.
pub fn attached_networks(platform: &Platform) -> Vec<IpAddr> {
    let mut addresses: Vec<_> = usable_networks(platform).map(|one| one.ip()).collect();
    // A QR code has room for two.
    addresses.sort_by_key(IpAddr::is_ipv6);
    addresses
}

/// Whether there's any network that another device could be on. Two devices on one cable are enough.
pub fn has_network(platform: &Platform) -> bool {
    networks(platform).next().is_some()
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
    pub fn new(platform: &Platform) -> Self {
        // A full queue makes the threads that read wait, which slows the other side down.
        let (events, arriving) = sync_channel(64);
        let (system, cellular) = (platform.system.clone(), platform.phone.as_ref().map(|phone| phone.cellular.clone()));
        Self { daemon: None, events, arriving, open: BTreeMap::new(), closing: None, last: 0, system, cellular }
    }

    fn daemon(&mut self) -> Done<&ServiceDaemon> {
        if self.daemon.is_none() {
            let daemon = ServiceDaemon::new()?;
            if let Some(cellular) = self.cellular.clone() {
                daemon.disable_interface(IfKind::Predicate(IfPredicate::new(move |one| cellular().contains(&one.name))))?;
            }
            self.daemon = Some(daemon);
        }
        self.daemon.as_ref().ok_or(Failure::Other("mdns", None))
    }

    pub fn events(&self) -> SyncSender<Event<C>> {
        self.events.clone()
    }

    /// Waits for what comes next. A connection that ended is closed by then, whatever becomes of the event.
    pub fn next(&mut self, wait: Duration) -> Result<Event<C>, RecvTimeoutError> {
        let event = self.arriving.recv_timeout(wait)?;
        if let Event::Closed(number) = event {
            self.close(number);
        }
        Ok(event)
    }

    /// Listens on any free port, and returns it.
    pub fn listen(&self, service: Service) -> Done<u16> {
        let listener = TcpListener::bind("[::]:0").or_else(|_| TcpListener::bind("0.0.0.0:0"))?;
        let port = listener.local_addr()?.port();
        // On Windows, one for IPv6 doesn't take IPv4 as well.
        let also = if cfg!(windows) { TcpListener::bind(("0.0.0.0", port)).ok() } else { None };
        for listener in [Some(listener), also].into_iter().flatten() {
            let events = self.events.clone();
            on_a_thread(move || {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if events.send(Event::Accepted(service, stream)).is_err() {
                                return;
                            }
                        }
                        // There may be too many open now.
                        Err(_) => thread::sleep(Duration::from_millis(250)),
                    }
                }
            })?;
        }
        Ok(port)
    }

    /// Also gives a name that's there already other tags.
    pub fn advertise(&mut self, service: Service, name: &str, port: u16, tags: &Tags) -> Done {
        // Two devices mustn't have the same.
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
        on_a_thread(move || {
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
        })
    }

    /// Says `Connected` once it knows.
    pub fn connect(&self, service: Service, name: &str, places: &[SocketAddr]) -> Done {
        let (events, name, places) = (self.events.clone(), name.to_owned(), places.to_vec());
        on_a_thread(move || {
            let stream = places.iter().find_map(|place| TcpStream::connect_timeout(place, Duration::from_secs(5)).ok());
            let _ = events.send(Event::Connected(service, name, stream));
        })
    }

    pub fn start(&mut self, stream: TcpStream) -> Done<u64> {
        let _ = stream.set_nodelay(true);
        stream.set_write_timeout(Some(LONGEST_WAIT))?;
        let stream = Arc::new(stream);
        let (reading, weak, system) = (stream.clone(), Arc::downgrade(&stream), self.system.clone());
        let mut buffer = vec![0; 1 << 18];
        let read = move || match reading.as_ref().read(&mut buffer) {
            Ok(count @ 1..) => buffer.get(..count).map(Into::into),
            _ => None,
        };
        self.carry(read, stream, Arc::new(move || weak.upgrade().iter().for_each(|stream| system.cut_off(stream))))
    }

    pub fn start_bluetooth(&mut self, stream: Stream) -> Done<u64> {
        let inbox = stream.inbox();
        let Stream { mut reader, writer } = stream;
        self.carry(move || reader.read(), writer, Arc::new(move || inbox.end()))
    }

    /// Passes on what's read until there's nothing more, and has the writer do what it's told.
    fn carry(&mut self, mut read: impl FnMut() -> Option<Vec<u8>> + Send + 'static, mut writing: impl Writing, cut_off: CutOff) -> Done<u64> {
        self.last += 1;
        let number = self.last;
        let events = self.events.clone();
        on_a_thread(move || {
            while let Some(bytes) = read() {
                if events.send(Event::Received(number, bytes)).is_err() {
                    return;
                }
            }
            let _ = events.send(Event::Closed(number));
        })?;
        let (orders, queue) = channel();
        let (events, give_up) = (self.events.clone(), cut_off.clone());
        let writer = on_a_thread(move || {
            while let Ok(order) = queue.recv() {
                match order {
                    Order::Send(bytes) => {
                        if !writing.write(&bytes) {
                            // The reader may still be waiting.
                            return give_up();
                        }
                    }
                    Order::SayWhenDrained => {
                        let _ = events.send(Event::Drained(number));
                    }
                    Order::Close => return writing.finish(),
                }
            }
        });
        if writer.is_err() {
            cut_off();
        }
        writer?;
        self.open.insert(number, Open { orders, cut_off });
        Ok(number)
    }

    pub fn send(&self, number: u64, bytes: Vec<u8>) {
        self.order(number, Order::Send(bytes));
    }
    pub fn say_when_drained(&self, number: u64) {
        self.order(number, Order::SayWhenDrained);
    }
    /// What was sent before still arrives if the other device takes it soon. Then nothing is left of the connection.
    pub fn close(&mut self, number: u64) {
        self.order(number, Order::Close);
        let Some(Open { cut_off, .. }) = self.open.remove(&number) else { return };
        if self.closing.is_none() {
            let (closing, all) = channel::<(Instant, CutOff)>();
            let started = on_a_thread(move || {
                // The first that was closed is also the first to cut off.
                for (time, cut_off) in all {
                    thread::sleep(time.saturating_duration_since(Instant::now()));
                    cut_off();
                }
            });
            self.closing = started.is_ok().then_some(closing);
        }
        match &self.closing {
            Some(closing) => drop(closing.send((Instant::now() + LONGEST_END, cut_off))),
            None => cut_off(),
        }
    }

    fn order(&self, number: u64, order: Order) {
        if let Some(open) = self.open.get(&number) {
            let _ = open.orders.send(order);
        }
    }

    pub fn close_all(&mut self) {
        for number in self.open.keys().copied().collect::<Vec<_>>() {
            self.close(number);
        }
    }

    pub fn stop(&mut self) {
        self.close_all();
        if let Some(done) = self.daemon.take().and_then(|daemon| daemon.shutdown().ok()) {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A connection, its number, and the other end.
    fn connection(net: &mut Net<()>) -> (u64, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (net.start(listener.accept().unwrap().0).unwrap(), there)
    }

    /// How long until this connection is over.
    fn ended(net: &mut Net<()>, number: u64) -> Duration {
        let begun = Instant::now();
        while !matches!(net.next(Duration::from_secs(20)).unwrap(), Event::Closed(closed) if closed == number) {}
        begun.elapsed()
    }

    #[test]
    fn nothing_is_left_of_a_connection_that_ended() {
        let mut net = Net::<()>::new(&crate::tests::platform());
        let (_, there): (Vec<_>, Vec<_>) = (0..50).map(|_| connection(&mut net)).unzip();
        let writers: Vec<_> = net.open.values().map(|open| open.orders.clone()).collect();
        drop(there);
        let mut left = writers.len();
        while left > 0 {
            left -= usize::from(matches!(net.next(Duration::from_secs(20)).unwrap(), Event::Closed(_)));
        }
        // Nobody closed them here.
        assert!(net.open.is_empty());
        thread::sleep(Duration::from_secs(1));
        // Their threads are gone too.
        assert!(writers.iter().all(|writer| writer.send(Order::SayWhenDrained).is_err()));
    }

    #[test]
    fn a_closed_connection_ends_soon_whatever_the_other_device_does() {
        let mut net = Net::<()>::new(&crate::tests::platform());
        // One takes nothing of a lot, and one never closes its end.
        let ((stuck, _there), (open, _also)) = (connection(&mut net), connection(&mut net));
        net.send(stuck, vec![1; 64 << 20]);
        net.close(stuck);
        let time = ended(&mut net, stuck);
        assert!(time > LONGEST_END / 2 && time < LONGEST_END * 2, "{time:?}");
        net.close(open);
        assert!(ended(&mut net, open) < LONGEST_END * 2);
    }

    #[test]
    fn what_was_sent_before_closing_arrives() {
        let mut net = Net::<()>::new(&crate::tests::platform());
        let (number, mut there) = connection(&mut net);
        let bytes: Vec<_> = (0..3_000_000u32).map(|number| (number / 100) as u8).collect();
        net.send(number, bytes.clone());
        net.close(number);
        let mut all = vec![];
        there.read_to_end(&mut all).unwrap();
        assert!(all == bytes);
    }

    #[test]
    fn a_cellular_network_is_none() {
        let mut platform = crate::tests::platform();
        let here = attached_networks(&platform);
        let all: Vec<_> = if_addrs::get_if_addrs().unwrap().into_iter().map(|one| one.name).collect();
        let (mut phone, _) = crate::tests::phone(true);
        platform.phone = Some(phone.clone());
        assert_eq!(attached_networks(&platform), here, "none of them is cellular");
        phone.cellular = Arc::new(move || all.clone());
        platform.phone = Some(phone);
        assert!(attached_networks(&platform).is_empty() && networks_around(&platform).is_empty() && !has_network(&platform));
    }

    #[test]
    fn tags_are_any_bytes() {
        let all: Tags = vec![vec![0, 255, b'=', 7], b"text".to_vec(), vec![1; 240]];
        let info = ServiceInfo::new(Service::Bound.domain(), "name", "host.local.", "", 1, record(&all));
        assert_eq!(info.map(|info| tags(info.get_properties())), Ok(all));
    }
}
