//! Added to the sources of a release by `run.sh`: does what the lines on its input say. A line with a dot ends
//! what it says to each.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[path = "../tests/common/mod.rs"]
#[allow(dead_code)]
mod common;
#[path = "../tests/peer.rs"]
mod peer;
#[path = "../tests/version.rs"]
mod version;

fn main() {
    let mut peer = peer::Peer::default();
    for line in std::io::stdin().lines() {
        for said in peer.act(&line.unwrap()) {
            println!("{said}");
        }
        println!(".");
    }
}
