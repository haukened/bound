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

pub enum Event {
    /// A device advertises this name here.
    Found(String, Vec<SocketAddr>),
    Accepted(TcpStream),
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

pub struct Net {
    daemon: ServiceDaemon,
    events: SyncSender<Event>,
    pub arriving: Receiver<Event>,
    writers: BTreeMap<u64, Sender<Order>>,
    last: u64,
}

impl Net {
    pub fn new() -> Self {
        // A full queue makes the threads that read wait, which slows the other side down.
        let (events, arriving) = sync_channel(64);
        Self { daemon: ServiceDaemon::new().expect("finding devices starts"), events, arriving, writers: BTreeMap::new(), last: 0 }
    }

    /// Listens on any free port, and says so on the network.
    pub fn listen(&self, service: &str, name: &str) {
        let listener = TcpListener::bind("[::]:0").or_else(|_| TcpListener::bind("0.0.0.0:0")).expect("a port is free");
        // Windows' own sockets for IPv6 don't take IPv4 as well.
        let port = listener.local_addr().expect("it listens").port();
        let also = if cfg!(windows) { TcpListener::bind(("0.0.0.0", port)).ok() } else { None };
        for listener in [Some(listener), also].into_iter().flatten() {
            let events = self.events.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = events.send(Event::Accepted(stream));
                }
            });
        }
        let host = format!("bound-{}.local.", std::process::id());
        let info = ServiceInfo::new(&format!("{service}.local."), name, &host, "", port, None).expect("the name is valid").enable_addr_auto();
        self.daemon.register(info).expect("the name can be advertised");
    }

    pub fn browse(&self, service: &str) {
        let (found, events) = (self.daemon.browse(&format!("{service}.local.")).expect("looking starts"), self.events.clone());
        thread::spawn(move || {
            while let Ok(event) = found.recv() {
                let ServiceEvent::ServiceResolved(info) = event else { continue };
                let name = info.get_fullname().split('.').next().unwrap_or_default().to_owned();
                let port = info.get_port();
                let places = info.get_addresses_v4().into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
                let _ = events.send(Event::Found(name, places));
            }
        });
    }

    pub fn connect(&mut self, places: &[SocketAddr]) -> Option<u64> {
        let stream = places.iter().find_map(|place| TcpStream::connect_timeout(place, Duration::from_secs(3)).ok())?;
        Some(self.start(stream))
    }

    pub fn start(&mut self, stream: TcpStream) -> u64 {
        self.last += 1;
        let number = self.last;
        let _ = stream.set_nodelay(true);
        let (mut reading, mut writing) = (stream.try_clone().expect("a second handle"), stream);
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

    pub fn stop(self) {
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}
