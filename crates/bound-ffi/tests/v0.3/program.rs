//! Added to the sources of v0.3 by `v0.2/run.sh`: does what the lines on its input say. A line with a dot ends
//! what it says to each.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[path = "../tests/common/mod.rs"]
#[allow(dead_code)]
mod common;
#[path = "../tests/peer.rs"]
mod peer;

mod version {
    use std::sync::Arc;

    use bound_ffi::*;

    pub fn accepting(identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Arc<NearbyConnection> {
        NearbyConnection::accepting(identity, signer, transfers, None).unwrap()
    }
    pub fn header(request: &RelayRequest) -> &str {
        &request.header
    }
    pub fn show_digits(party: &PairingParty) -> Arc<Pairing> {
        Pairing::show_digits(party).unwrap()
    }
    pub fn typed(party: &PairingParty, digits: &str) -> Arc<Pairing> {
        Pairing::typed(party, digits).unwrap()
    }
}

fn main() {
    let mut peer = peer::Peer::default();
    for line in std::io::stdin().lines() {
        for said in peer.act(&line.unwrap()) {
            println!("{said}");
        }
        println!(".");
    }
}
