//! What v0.3 calls differently.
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
pub fn send_to_any(_: &Transfers, _: &Identity, _: FileToSend, _: u64, _: Arc<dyn DeviceSigner>, _: Arc<dyn SealingProgress>) {
    panic!("v0.3 has no such files");
}
