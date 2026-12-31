//! TLS 1.3 with the devices' own keys on both sides.
use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use bound_domain::{PublicKey, Signature};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, ServerConnection,
    SignatureAlgorithm, SignatureScheme,
    client::{
        AlwaysResolvesClientRawPublicKeys, Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{aws_lc_rs, verify_tls13_signature_with_raw_key},
    pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime},
    server::{
        AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::{CertifiedKey, Signer},
    version::TLS13,
};

use crate::Broken;

const SCHEME: SignatureScheme = SignatureScheme::ECDSA_NISTP256_SHA256;
/// Both sides must name Bound's protocol, so its connections can't be confused with another's.
/// The best comes first. Each version has messages that the ones before it would refuse.
pub(crate) const PROTOCOLS: &[&[u8]] = &[b"bound/3", b"bound/2", b"bound/1"];
/// Between devices of two people, so that such a connection is never taken for one of the owner's.
pub(crate) const PERSON_PROTOCOLS: &[&[u8]] = &[b"bound-person/1"];
/// What comes before a P-256 public key in its standard encoding (SubjectPublicKeyInfo).
const KEY_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03,
    0x42, 0x00,
];

/// This device's signing key, which stays in secure hardware.
pub trait SigningKey: Send + Sync {
    /// The public half.
    fn public(&self) -> PublicKey;
    /// Signs with ECDSA and SHA-256. `None` if the key can't be used now.
    fn sign(&self, message: &[u8]) -> Option<Signature>;
}

pub(crate) fn connect(key: Arc<dyn SigningKey>, protocols: &[&[u8]]) -> Result<(rustls::Connection, Peer), Broken> {
    let (peer, provider) = (Peer::default(), Arc::new(aws_lc_rs::default_provider()));
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Broken)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(peer.clone()))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(certified(key))));
    config.alpn_protocols = protocols.iter().map(|protocol| protocol.to_vec()).collect();
    // Every connection proves both keys again.
    config.resumption = Resumption::disabled();
    config.enable_sni = false;
    let name = ServerName::try_from("bound.invalid").map_err(|_| Broken)?;
    let connection = ClientConnection::new(Arc::new(config), name).map_err(|_| Broken)?;
    Ok((connection.into(), peer))
}

pub(crate) fn listen(key: Arc<dyn SigningKey>, protocols: &[&[u8]]) -> Result<(rustls::Connection, Peer), Broken> {
    let (peer, provider) = (Peer::default(), Arc::new(aws_lc_rs::default_provider()));
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Broken)?
        .with_client_cert_verifier(Arc::new(peer.clone()))
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(certified(key))));
    config.alpn_protocols = protocols.iter().map(|protocol| protocol.to_vec()).collect();
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    let connection = ServerConnection::new(Arc::new(config)).map_err(|_| Broken)?;
    Ok((connection.into(), peer))
}

/// The version of Bound's protocol that both sides agreed on, if any: the one for two people or the
/// one for an owner's devices.
pub(crate) fn version(tls: &rustls::Connection, is_person: bool) -> Option<u8> {
    match (tls.alpn_protocol()?, is_person) {
        (b"bound/3", false) => Some(3),
        (b"bound/2", false) => Some(2),
        (b"bound/1", false) | (b"bound-person/1", true) => Some(1),
        _ => None,
    }
}

fn certified(key: Arc<dyn SigningKey>) -> Arc<CertifiedKey> {
    let encoded = [KEY_PREFIX.as_slice(), &key.public().to_uncompressed()].concat();
    Arc::new(CertifiedKey::new(vec![CertificateDer::from(encoded)], Arc::new(HardwareKey(key))))
}

/// Notes the other side's key, once it has proved that it holds it. Whether that key belongs to a
/// device of the owner is for the log to say, not for TLS.
#[derive(Clone, Default)]
pub(crate) struct Peer(Arc<Mutex<Option<PublicKey>>>);

impl Peer {
    pub(crate) fn key(&self) -> Option<PublicKey> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(encoded: &CertificateDer) -> Result<PublicKey, Error> {
        let key = encoded.strip_prefix(&KEY_PREFIX).and_then(|key| key.try_into().ok());
        let key = key.and_then(|key| PublicKey::from_uncompressed(key).ok());
        key.ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))
    }

    fn verify(&self, message: &[u8], key: &CertificateDer, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        let public = Self::read(key)?;
        let algorithms = aws_lc_rs::default_provider().signature_verification_algorithms;
        let encoded = SubjectPublicKeyInfoDer::from(key.as_ref());
        let valid = verify_tls13_signature_with_raw_key(message, &encoded, signature, &algorithms)?;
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
        SignatureAlgorithm::ECDSA
    }
}

impl Signer for HardwareKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let signature = self.0.sign(message).ok_or_else(|| Error::General("the signing key can't be used now".into()))?;
        // TLS wants the DER form.
        let signature = p256::ecdsa::Signature::from_slice(&signature.0).map_err(|_| Error::General("bad signature".into()))?;
        Ok(signature.to_der().as_bytes().to_vec())
    }
    fn scheme(&self) -> SignatureScheme {
        SCHEME
    }
}
