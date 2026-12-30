//! Sends pushes to Apple: HTTP/2 over TLS, with a token signed by the operator's key.
use std::{sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    http::{HeaderValue, Request, header},
};
use bound_relay_core::{PushAnswer, PushToSend};
use bound_wire::write_header;
use h2::client::SendRequest;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{PrivatePkcs8KeyDer, ServerName, pem::PemObject as _},
};
use serde_json::json;
use tokio::{net::TcpStream, time::Instant};
use tokio_rustls::TlsConnector;

use crate::{config::PushConfig, hex};

/// The only place that a relay ever connects to.
const HOST: &str = "api.push.apple.com";
const PORT: u16 = 443;
/// Apple wants a new token every 20 to 60 minutes.
const TOKEN_SECONDS: u64 = 40 * 60;
/// How long connecting, and then an answer, may take.
const LONGEST_STEP: Duration = Duration::from_secs(15);
/// A connection that stood still for longer may be dead without anyone knowing.
const LONGEST_IDLE: Duration = Duration::from_secs(10 * 60);
/// Longer answers aren't from Apple.
const MAX_ANSWER: usize = 4096;
/// Apple asks to leave it alone for this long after an error of its own, and between tokens.
const AFTER_ITS_ERROR: u64 = 15 * 60;
const BETWEEN_TOKENS: u64 = 20 * 60;
/// The operator has to do something first.
const AFTER_BAD_KEY: u64 = 60 * 60;

/// What came back.
pub struct Reply {
    /// What it means for the push.
    pub answer: PushAnswer,
    /// Apple's word for the problem, or ours if it can't be reached.
    pub reason: Option<String>,
    /// Whether Apple took the key. Nobody knows if it can't be reached.
    pub takes_key: Option<bool>,
}

/// The connection to Apple.
pub struct Apple {
    key: EcdsaKeyPair,
    config: PushConfig,
    /// Whose certificate it must be.
    host: String,
    /// Where it is.
    address: (String, u16),
    tls: TlsConnector,
    random: SystemRandom,
    /// The signed token, and when it was made.
    token: Option<(HeaderValue, u64)>,
    connection: Option<(SendRequest<Bytes>, Instant)>,
}

impl Apple {
    /// Reads the key. It connects only once there's something to send.
    pub fn new(config: &PushConfig) -> Result<Self, String> {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        Self::with(config, HOST, (HOST, PORT), roots)
    }

    /// For tests, with a server that isn't Apple's. Releases don't have this.
    #[cfg(debug_assertions)]
    pub fn elsewhere(config: &PushConfig, host: &str, address: (&str, u16), roots: RootCertStore) -> Result<Self, String> {
        Self::with(config, host, address, roots)
    }

    fn with(config: &PushConfig, host: &str, address: (&str, u16), roots: RootCertStore) -> Result<Self, String> {
        let file = std::fs::read(&config.key_file).map_err(|error| format!("BOUND_APNS_KEY_FILE can't be read: {}", error.kind()))?;
        let random = SystemRandom::new();
        let key = PrivatePkcs8KeyDer::from_pem_slice(&file).ok();
        let key = key.and_then(|key| EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, key.secret_pkcs8_der(), &random).ok());
        let key = key.ok_or("BOUND_APNS_KEY_FILE isn't a key from Apple, which is a file that ends in .p8")?;
        // The provider is named, as another crate in the same build may bring its own.
        // This one lacks post-quantum key exchange. Nothing here has to stay secret for that long, and
        // it builds for the image with only a C compiler.
        #[allow(deprecated)]
        let tls = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
        let mut tls = tls.with_safe_default_protocol_versions().map_err(|_| "TLS doesn't work")?.with_root_certificates(roots).with_no_client_auth();
        tls.alpn_protocols = vec![b"h2".to_vec()];
        let tls = TlsConnector::from(Arc::new(tls));
        Ok(Self {
            key,
            config: config.clone(),
            host: host.into(),
            address: (address.0.into(), address.1),
            tls,
            random,
            token: None,
            connection: None,
        })
    }

    /// Sends one push and waits for the answer.
    pub async fn send(&mut self, push: &PushToSend, now: u64) -> Reply {
        let reply = match self.exchange(push, now).await {
            Ok((status, body)) => read_answer(status, &body),
            Err(reason) => Reply { answer: PushAnswer::NotNow(0), reason: Some(reason), takes_key: None },
        };
        if matches!(reply.answer, PushAnswer::NotNow(_)) {
            // Apple ties a connection to the first key that it saw there, and closes some itself.
            self.connection = None;
        }
        reply
    }

    async fn exchange(&mut self, push: &PushToSend, now: u64) -> Result<(u16, Bytes), String> {
        let token = self.token(now)?;
        let path = format!("https://{}/3/device/{}", self.host, hex(&push.token));
        let transfer = write_header(&push.transfer.0);
        let request = Request::post(path)
            .header(header::AUTHORIZATION, token)
            .header("apns-topic", &self.config.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", push.expires_at.to_string())
            // If it's ever sent twice, the phone shows it once.
            .header("apns-collapse-id", &transfer)
            .body(())
            .map_err(|_| "the request can't be made")?;
        let body = json!({"aps": {"alert": "A file is waiting", "mutable-content": 1}, "t": transfer}).to_string();

        let mut connection = self.connect().await?;
        let exchange = async {
            let (answer, mut stream) = connection.send_request(request, false)?;
            stream.send_data(body.into(), true)?;
            let (head, mut body) = answer.await?.into_parts();
            let mut all = Vec::new();
            while let Some(some) = body.data().await {
                let some = some?;
                body.flow_control().release_capacity(some.len())?;
                all.extend_from_slice(&some);
                if all.len() > MAX_ANSWER {
                    break;
                }
            }
            Ok::<_, h2::Error>((head.status.as_u16(), all.into()))
        };
        let result = tokio::time::timeout(LONGEST_STEP, exchange).await;
        result.map_err(|_| "no answer in time")?.map_err(|_| "the connection broke".into())
    }

    /// The connection from before, or a new one.
    async fn connect(&mut self) -> Result<SendRequest<Bytes>, String> {
        if let Some((connection, used)) = self.connection.take()
            && used.elapsed() < LONGEST_IDLE
            && let Ok(Ok(ready)) = tokio::time::timeout(LONGEST_STEP, connection.ready()).await
        {
            self.connection = Some((ready.clone(), Instant::now()));
            return Ok(ready);
        }
        let connect = async {
            let name = ServerName::try_from(self.host.clone()).map_err(|_| "the name can't be used")?;
            let stream =
                TcpStream::connect((self.address.0.as_str(), self.address.1)).await.map_err(|error| format!("can't connect: {}", error.kind()))?;
            let stream = self.tls.connect(name, stream).await.map_err(|_| "TLS failed, or the certificate isn't Apple's")?;
            if stream.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err("the server doesn't speak HTTP/2".to_owned());
            }
            let (sender, connection) = h2::client::handshake(stream).await.map_err(|_| "HTTP/2 failed")?;
            // It ends when Apple closes it or when the last sender is dropped.
            tokio::spawn(connection);
            sender.ready().await.map_err(|_| "HTTP/2 failed".into())
        };
        let sender = tokio::time::timeout(LONGEST_STEP, connect).await.map_err(|_| "can't connect in time")??;
        self.connection = Some((sender.clone(), Instant::now()));
        Ok(sender)
    }

    /// The token that says whose app it is (RFC 7519).
    fn token(&mut self, now: u64) -> Result<HeaderValue, String> {
        if let Some((token, made)) = &self.token
            && now.abs_diff(*made) < TOKEN_SECONDS
        {
            return Ok(token.clone());
        }
        let part = |value: serde_json::Value| write_header(value.to_string().as_bytes());
        let head = part(json!({"alg": "ES256", "kid": self.config.key_id}));
        let signed = format!("{head}.{}", part(json!({"iss": self.config.team_id, "iat": now})));
        let signature = self.key.sign(&self.random, signed.as_bytes()).map_err(|_| "the key can't sign")?;
        let token = HeaderValue::try_from(format!("bearer {signed}.{}", write_header(signature.as_ref())));
        let mut token = token.map_err(|_| "the key can't sign")?;
        token.set_sensitive(true);
        self.token = Some((token.clone(), now));
        Ok(token)
    }
}

#[derive(Default, serde::Deserialize)]
struct Problem {
    #[serde(default)]
    reason: String,
    /// In milliseconds.
    timestamp: Option<u64>,
}

/// What Apple's answers mean, by its page "Handling notification responses from APNs".
fn read_answer(status: u16, body: &[u8]) -> Reply {
    if status == 200 {
        return Reply { answer: PushAnswer::Sent, reason: None, takes_key: Some(true) };
    }
    let Problem { reason, timestamp } = serde_json::from_slice(body).unwrap_or_default();
    let is_word = !reason.is_empty() && reason.len() <= 40 && reason.bytes().all(|c| c.is_ascii_alphanumeric());
    let reason = if is_word { reason } else { format!("status {status}") };
    let (answer, takes_key) = match (status, reason.as_str()) {
        (410, _) => (PushAnswer::BadToken(timestamp.map(|time| time / 1000)), Some(true)),
        (400, "BadDeviceToken") => (PushAnswer::BadToken(None), Some(true)),
        (400, "IdleTimeout") => (PushAnswer::NotNow(0), None),
        (403, "Forbidden") => (PushAnswer::Refused, None),
        (403, _) => (PushAnswer::NotNow(AFTER_BAD_KEY), Some(false)),
        (429, "TooManyProviderTokenUpdates") => (PushAnswer::NotNow(BETWEEN_TOKENS), None),
        (429, _) => (PushAnswer::TooMany, Some(true)),
        (400..=499, _) => (PushAnswer::Refused, Some(true)),
        _ => (PushAnswer::NotNow(AFTER_ITS_ERROR), None),
    };
    Reply { answer, reason: Some(reason), takes_key }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_has_a_meaning() {
        use PushAnswer::*;
        for (status, reason, answer, takes_key) in [
            (400, "BadDeviceToken", BadToken(None), Some(true)),
            (400, "DeviceTokenNotForTopic", Refused, Some(true)),
            (400, "BadTopic", Refused, Some(true)),
            (403, "InvalidProviderToken", NotNow(3600), Some(false)),
            (403, "ExpiredProviderToken", NotNow(3600), Some(false)),
            (403, "Forbidden", Refused, None),
            (410, "Unregistered", BadToken(None), Some(true)),
            (413, "PayloadTooLarge", Refused, Some(true)),
            (429, "TooManyRequests", TooMany, Some(true)),
            (429, "TooManyProviderTokenUpdates", NotNow(1200), None),
            (500, "InternalServerError", NotNow(900), None),
            (503, "Shutdown", NotNow(900), None),
        ] {
            let reply = read_answer(status, json!({ "reason": reason }).to_string().as_bytes());
            assert_eq!((reply.answer, reply.reason.as_deref(), reply.takes_key), (answer, Some(reason), takes_key));
        }
        let gone = read_answer(410, br#"{"reason":"Unregistered","timestamp":1800000000999}"#);
        assert_eq!(gone.answer, BadToken(Some(1_800_000_000)));
        // Whatever isn't one of Apple's words stays out of the log.
        for body in [&b""[..], b"<html>", br#"{"reason":"a b"}"#, br#"{"reason":""}"#] {
            assert_eq!(read_answer(302, body).reason.as_deref(), Some("status 302"));
        }
    }
}
