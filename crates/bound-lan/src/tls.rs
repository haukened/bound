//! TLS 1.3 with the devices' own keys on both sides.
use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use bound_domain::{Signature, VerifyingKey};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, ServerConnection,
    SignatureAlgorithm, SignatureScheme,
    client::{
        AlwaysResolvesClientRawPublicKeys, Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{
        CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, SupportedKxGroup, WebPkiSupportedAlgorithms,
        aws_lc_rs::{cipher_suite::TLS13_AES_256_GCM_SHA384, kx_group::X25519MLKEM768},
        verify_tls13_signature_with_raw_key,
    },
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime},
    server::{
        AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::{CertifiedKey, Signer},
    version::TLS13,
};

use crate::Broken;

const SCHEME: SignatureScheme = SignatureScheme::ML_DSA_65;
/// What comes before an ML-DSA-65 public key in its standard encoding (SubjectPublicKeyInfo).
const KEY_PREFIX: [u8; 22] =
    [0x30, 0x82, 0x07, 0xB2, 0x30, 0x0B, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12, 0x03, 0x82, 0x07, 0xA1, 0x00];

/// This device's signing key, which stays in secure hardware.
pub trait SigningKey: Send + Sync {
    /// The public half.
    fn public(&self) -> VerifyingKey;
    /// Signs with ML-DSA-65, without a context. `None` if the key can't be used now.
    fn sign(&self, message: &[u8]) -> Option<Signature>;
}

/// Both sides must name Bound's protocol, so its connections can't be confused with another's. The one
/// between devices of two people is never taken for one between an owner's.
pub(crate) fn protocol(is_person: bool) -> &'static [u8] {
    if is_person { b"bound-person/2" } else { b"bound/4" }
}

/// There's only one key exchange, so nobody can talk two devices into a weaker one.
fn provider() -> Arc<CryptoProvider> {
    provider_with(&[X25519MLKEM768])
}

/// Names only what Bound uses. With a whole default set, all of it would be part of the app.
fn provider_with(groups: &[&'static dyn SupportedKxGroup]) -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        cipher_suites: vec![TLS13_AES_256_GCM_SHA384],
        kx_groups: groups.to_vec(),
        signature_verification_algorithms: ALGORITHMS,
        secure_random: &System,
        key_provider: &System,
    })
}

const ALGORITHMS: WebPkiSupportedAlgorithms =
    WebPkiSupportedAlgorithms { all: &[webpki::aws_lc_rs::ML_DSA_65], mapping: &[(SCHEME, &[webpki::aws_lc_rs::ML_DSA_65])] };

/// The system's random numbers, and no way to load a key: they stay in secure hardware.
#[derive(Debug)]
struct System;

impl SecureRandom for System {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), GetRandomFailed> {
        getrandom::fill(bytes).map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for System {
    fn load_private_key(&self, _: PrivateKeyDer<'static>) -> Result<Arc<dyn rustls::sign::SigningKey>, Error> {
        Err(Error::General("keys stay in secure hardware".into()))
    }
}

pub(crate) fn connect(key: Arc<dyn SigningKey>, is_person: bool) -> Result<(rustls::Connection, Peer), Broken> {
    connect_with(provider(), key, is_person)
}

fn connect_with(provider: Arc<CryptoProvider>, key: Arc<dyn SigningKey>, is_person: bool) -> Result<(rustls::Connection, Peer), Broken> {
    let peer = Peer::default();
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Broken)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(peer.clone()))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(certified(key))));
    config.alpn_protocols = vec![protocol(is_person).to_vec()];
    // Every connection proves both keys again.
    config.resumption = Resumption::disabled();
    config.enable_sni = false;
    let name = ServerName::try_from("bound.invalid").map_err(|_| Broken)?;
    let connection = ClientConnection::new(Arc::new(config), name).map_err(|_| Broken)?;
    Ok((connection.into(), peer))
}

pub(crate) fn listen(key: Arc<dyn SigningKey>, is_person: bool) -> Result<(rustls::Connection, Peer), Broken> {
    let (peer, provider) = (Peer::default(), provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Broken)?
        .with_client_cert_verifier(Arc::new(peer.clone()))
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(certified(key))));
    config.alpn_protocols = vec![protocol(is_person).to_vec()];
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    let connection = ServerConnection::new(Arc::new(config)).map_err(|_| Broken)?;
    Ok((connection.into(), peer))
}

fn certified(key: Arc<dyn SigningKey>) -> Arc<CertifiedKey> {
    let encoded = [KEY_PREFIX.as_slice(), key.public().as_bytes()].concat();
    Arc::new(CertifiedKey::new(vec![CertificateDer::from(encoded)], Arc::new(HardwareKey(key))))
}

/// Notes the other side's key, once it has proved that it holds it. Whether that key belongs to a
/// device of the owner is for the log to say, not for TLS.
#[derive(Clone, Default)]
pub(crate) struct Peer(Arc<Mutex<Option<VerifyingKey>>>);

impl Peer {
    pub(crate) fn key(&self) -> Option<VerifyingKey> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn read(encoded: &CertificateDer) -> Result<VerifyingKey, Error> {
        let key = encoded.strip_prefix(&KEY_PREFIX).and_then(|key| VerifyingKey::new(key).ok());
        key.ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))
    }

    fn verify(&self, message: &[u8], key: &CertificateDer, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        let public = Self::read(key)?;
        let encoded = SubjectPublicKeyInfoDer::from(key.as_ref());
        let valid = verify_tls13_signature_with_raw_key(message, &encoded, signature, &ALGORITHMS)?;
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(public);
        Ok(valid)
    }
}

impl fmt::Debug for Peer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Peer")
    }
}

/// TLS 1.2 is never offered.
fn too_old() -> Result<HandshakeSignatureValid, Error> {
    Err(Error::General("only TLS 1.3".into()))
}

impl ServerCertVerifier for Peer {
    fn verify_server_cert(
        &self,
        key: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Self::read(key).map(|_| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        too_old()
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verify(message, key, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SCHEME]
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for Peer {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(&self, key: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: UnixTime) -> Result<ClientCertVerified, Error> {
        Self::read(key).map(|_| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        too_old()
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verify(message, key, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SCHEME]
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// Lets TLS ask secure hardware for signatures.
#[derive(Clone)]
struct HardwareKey(Arc<dyn SigningKey>);

impl fmt::Debug for HardwareKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HardwareKey")
    }
}

impl rustls::sign::SigningKey for HardwareKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered.contains(&SCHEME).then(|| Box::new(self.clone()) as _)
    }
    fn algorithm(&self) -> SignatureAlgorithm {
        // TLS 1.3 has no number for it, only for the scheme.
        SignatureAlgorithm::Unknown(0)
    }
}

impl Signer for HardwareKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let signature = self.0.sign(message).ok_or_else(|| Error::General("the signing key can't be used now".into()))?;
        Ok(signature.as_bytes().to_vec())
    }
    fn scheme(&self) -> SignatureScheme {
        SCHEME
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use rustls::NamedGroup;

    use super::*;
    use crate::common::key;

    /// Passes bytes on until both are quiet. Returns whether both sides finished, and with which key exchange.
    fn finish(groups: &[&'static dyn SupportedKxGroup]) -> Option<NamedGroup> {
        let provider = provider_with(groups);
        let mut sides = [connect_with(provider, Arc::new(key(1)), false).unwrap().0, listen(Arc::new(key(2)), false).unwrap().0];
        while let Some(from) = sides.iter().position(|side| side.wants_write()) {
            let mut bytes = Vec::new();
            let [client, server] = &mut sides;
            let (from, to) = if from == 0 { (client, server) } else { (server, client) };
            from.write_tls(&mut bytes).unwrap();
            let mut bytes = bytes.as_slice();
            while !bytes.is_empty() {
                to.read_tls(&mut bytes).unwrap();
                to.process_new_packets().ok()?;
            }
        }
        let [client, server] = &sides;
        assert!(!client.is_handshaking() && !server.is_handshaking());
        client.negotiated_key_exchange_group().map(|group| group.name())
    }

    #[test]
    fn a_side_without_ml_kem_cannot_connect() {
        use rustls::crypto::aws_lc_rs::kx_group::{SECP256R1, X25519};
        assert_eq!(finish(&[X25519MLKEM768]), Some(NamedGroup::X25519MLKEM768));
        assert_eq!(finish(&[X25519, X25519MLKEM768]), Some(NamedGroup::X25519MLKEM768));
        assert_eq!(finish(&[X25519, SECP256R1]), None);
    }
}
