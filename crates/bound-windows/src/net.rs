//! Finds other devices on the network, and carries bytes to and from them.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel},
    thread,
    time::Duration,
};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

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
    /// The owner wants something.
    Asked(C),
    /// A device advertises this name here.
    Found(Service, String, Vec<SocketAddr>),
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

pub struct Net<C> {
    daemon: ServiceDaemon,
    events: SyncSender<Event<C>>,
    pub arriving: Receiver<Event<C>>,
    writers: BTreeMap<u64, Sender<Order>>,
    last: u64,
}

/// The first part of a service's full name.
fn name(full: &str) -> String {
    full.split('.').next().unwrap_or_default().to_owned()
}

impl<C: Send + 'static> Net<C> {
    pub fn new() -> Result<Self, String> {
        // A full queue makes the threads that read wait, which slows the other side down.
        let (events, arriving) = sync_channel(64);
        let daemon = ServiceDaemon::new().map_err(|error| error.to_string())?;
        Ok(Self { daemon, events, arriving, writers: BTreeMap::new(), last: 0 })
    }

    pub fn events(&self) -> SyncSender<Event<C>> {
        self.events.clone()
    }

    /// Listens on any free port, and returns it.
    pub fn listen(&self, service: Service) -> Result<u16, String> {
        let listener = TcpListener::bind("[::]:0").or_else(|_| TcpListener::bind("0.0.0.0:0")).map_err(|error| error.to_string())?;
        let port = listener.local_addr().map_err(|error| error.to_string())?.port();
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

    pub fn advertise(&self, service: Service, name: &str, port: u16) -> Result<(), String> {
        let host = format!("bound-{}.local.", std::process::id());
        let info = ServiceInfo::new(service.domain(), name, &host, "", port, None).map_err(|error| error.to_string())?.enable_addr_auto();
        self.daemon.register(info).map_err(|error| error.to_string())
    }

    pub fn stop_advertising(&self, service: Service, name: &str) {
        let _ = self.daemon.unregister(&format!("{name}.{}", service.domain()));
    }

    pub fn browse(&self, service: Service) -> Result<(), String> {
        let (found, events) = (self.daemon.browse(service.domain()).map_err(|error| error.to_string())?, self.events.clone());
        thread::spawn(move || {
            while let Ok(event) = found.recv() {
                let event = match event {
                    ServiceEvent::ServiceResolved(info) => {
                        let port = info.get_port();
                        let places = info.get_addresses_v4().into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
                        Event::Found(service, name(info.get_fullname()), places)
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
        let (mut reading, mut writing) = (stream.try_clone().ok()?, stream);
        self.last += 1;
        let number = self.last;
        let events = self.events.clone();
        thread::spawn(move || {
            let mut buffer = vec![0; 1 << 18];
            while let Ok(count @ 1..) = reading.read(&mut buffer) {
                if events.send(Event::Received(number, buffer[..count].to_vec())).is_err() {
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
                        if writing.write_all(&bytes).is_err() {
                            return;
                        }
                    }
                    Order::SayWhenDrained => {
                        let _ = events.send(Event::Drained(number));
                    }
                    Order::Close => {
                        let _ = writing.shutdown(Shutdown::Write);
                        thread::sleep(Duration::from_secs(1));
                        let _ = writing.shutdown(Shutdown::Both);
                        return;
                    }
                }
            }
        });
        self.writers.insert(number, orders);
        Some(number)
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
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}
