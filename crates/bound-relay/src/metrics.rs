//! Counts for Prometheus.
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

/// The upper ends of the groups that request times are counted in, in seconds.
const TIMES: [f64; 8] = [0.01, 0.05, 0.25, 1.0, 5.0, 30.0, 60.0, 300.0];

#[derive(Default)]
struct Times {
    /// How many requests took at most this long.
    within: [u64; TIMES.len()],
    count: u64,
    seconds: f64,
}

/// What happened since the start.
#[derive(Default)]
pub struct Counters {
    requests: Mutex<BTreeMap<(String, u16), Times>>,
    security: Mutex<BTreeMap<&'static str, u64>>,
    finished: Mutex<BTreeMap<&'static str, u64>>,
    pushes: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
    parts: AtomicU64,
    received: AtomicU64,
    sent: AtomicU64,
}

fn add<K: Ord>(counts: &Mutex<BTreeMap<K, u64>>, name: K, more: u64) {
    *counts.lock().unwrap_or_else(PoisonError::into_inner).entry(name).or_default() += more;
}

impl Counters {
    /// A request was answered. The route is a pattern, so there are only a few.
    pub fn request(&self, route: &str, status: u16, took: Duration) {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let times = requests.entry((route.into(), status)).or_default();
        let took = took.as_secs_f64();
        times.count += 1;
        times.seconds += took;
        for (count, most) in times.within.iter_mut().zip(TIMES) {
            *count += u64::from(took <= most);
        }
    }

    /// Something that a security tool may act on.
    pub fn security(&self, event: &'static str) {
        add(&self.security, event, 1);
    }

    /// Transfers ended.
    pub fn finished(&self, result: &'static str, count: u64) {
        add(&self.finished, result, count);
    }

    /// A push was sent through this service, refused by it, or didn't get through.
    pub fn push(&self, service: &'static str, result: &'static str) {
        add(&self.pushes, (service, result), 1);
    }

    /// A part was stored.
    pub fn part(&self) {
        self.parts.fetch_add(1, Relaxed);
    }

    /// Bytes of a part came in.
    pub fn received(&self, bytes: usize) {
        self.received.fetch_add(bytes as u64, Relaxed);
    }

    /// Bytes of a part went out.
    pub fn sent(&self, bytes: usize) {
        self.sent.fetch_add(bytes as u64, Relaxed);
    }

    /// Writes all of them in Prometheus's text format.
    pub fn write(&self, out: &mut String) {
        for (name, value) in
            [("bound_parts_received_total", &self.parts), ("bound_received_bytes_total", &self.received), ("bound_sent_bytes_total", &self.sent)]
        {
            metric(out, name, "counter", &[("", value.load(Relaxed))]);
        }
        for (name, label, counts) in
            [("bound_transfers_finished_total", "result", &self.finished), ("bound_security_events_total", "event", &self.security)]
        {
            let _ = writeln!(out, "# TYPE {name} counter");
            for (value, count) in &*counts.lock().unwrap_or_else(PoisonError::into_inner) {
                let _ = writeln!(out, "{name}{{{label}=\"{value}\"}} {count}");
            }
        }
        let _ = writeln!(out, "# TYPE bound_pushes_total counter");
        for ((service, result), count) in &*self.pushes.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = writeln!(out, "bound_pushes_total{{service=\"{service}\",result=\"{result}\"}} {count}");
        }
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(out, "# TYPE bound_requests_total counter");
        for ((route, status), times) in &*requests {
            let _ = writeln!(out, "bound_requests_total{{route=\"{route}\",status=\"{status}\"}} {}", times.count);
        }
        let name = "bound_request_duration_seconds";
        let _ = writeln!(out, "# TYPE {name} histogram");
        for ((route, status), times) in &*requests {
            let labels = format!("route=\"{route}\",status=\"{status}\"");
            for (most, count) in TIMES.iter().zip(times.within) {
                let _ = writeln!(out, "{name}_bucket{{{labels},le=\"{most}\"}} {count}");
            }
            let _ = writeln!(out, "{name}_bucket{{{labels},le=\"+Inf\"}} {}", times.count);
            let _ = writeln!(out, "{name}_sum{{{labels}}} {}\n{name}_count{{{labels}}} {}", times.seconds, times.count);
        }
    }
}

/// Writes one metric with its values, each with labels such as `{state="stored"}` or none.
pub fn metric(out: &mut String, name: &str, kind: &str, values: &[(&str, u64)]) {
    let _ = writeln!(out, "# TYPE {name} {kind}");
    for (labels, value) in values {
        let _ = writeln!(out, "{name}{labels} {value}");
    }
}
