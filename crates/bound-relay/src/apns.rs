//! Sends pushes to Apple, with a token signed by the operator's key.
use axum::http::{HeaderValue, Request, Response, header};
use bound_relay_core::{PushAnswer, PushToSend, Service};
use bound_wire::write_header;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use rustls::pki_types::{PrivatePkcs8KeyDer, pem::PemObject as _};
use serde_json::json;

use crate::{
    config::AppleConfig,
    connection::Connection,
    hex,
    push::{Messenger, Reply},
};

const HOST: &str = "api.push.apple.com";
/// Apple wants a new token every 20 to 60 minutes.
const TOKEN_SECONDS: u64 = 40 * 60;
/// Apple asks to leave it alone for this long after an error of its own, and between tokens.
const AFTER_ITS_ERROR: u64 = 15 * 60;
const BETWEEN_TOKENS: u64 = 20 * 60;
/// The operator has to do something first.
const AFTER_BAD_KEY: u64 = 60 * 60;

/// The way to Apple.
pub struct Apple {
    key: EcdsaKeyPair,
    config: AppleConfig,
    random: SystemRandom,
    /// The signed token, and when it was made.
    token: Option<(HeaderValue, u64)>,
    connection: Connection,
}

impl Apple {
    /// Reads the key. It connects only once there's something to send.
    pub fn new(config: &AppleConfig) -> Result<Self, String> {
        Self::with(config, Connection::to(HOST)?)
    }

    /// For tests, with a server that isn't Apple's. Releases don't have this.
    #[cfg(debug_assertions)]
    pub fn elsewhere(config: &AppleConfig, host: &str, port: u16, roots: rustls::RootCertStore) -> Result<Self, String> {
        Self::with(config, Connection::elsewhere(host, port, roots)?)
    }

    fn with(config: &AppleConfig, connection: Connection) -> Result<Self, String> {
        let file = std::fs::read(&config.key_file).map_err(|error| format!("BOUND_APNS_KEY_FILE can't be read: {}", error.kind()))?;
        let random = SystemRandom::new();
        let key = PrivatePkcs8KeyDer::from_pem_slice(&file).ok();
        let key = key.and_then(|key| EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, key.secret_pkcs8_der(), &random).ok());
        let key = key.ok_or("BOUND_APNS_KEY_FILE isn't a key from Apple, which is a file that ends in .p8")?;
        Ok(Self { key, config: config.clone(), random, token: None, connection })
    }

    async fn exchange(&mut self, push: &PushToSend, now: u64) -> Result<Response<Vec<u8>>, String> {
        let transfer = write_header(&push.transfer.0);
        let request = Request::post(self.connection.url(&format!("/3/device/{}", hex(&push.token))))
            .header(header::AUTHORIZATION, self.token(now)?)
            .header("apns-topic", &self.config.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", push.expires_at.to_string())
            // If it's ever sent twice, the phone shows it once.
            .header("apns-collapse-id", &transfer)
            .body(json!({"aps": {"alert": "A file is waiting", "mutable-content": 1}, "t": transfer}).to_string())
            .map_err(|_| "the request can't be made")?;
        self.connection.ask(request).await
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

impl Messenger for Apple {
    const SERVICE: Service = Service::Apple;

    async fn send(&mut self, push: &PushToSend, now: u64) -> Reply {
        let reply = match self.exchange(push, now).await {
            Ok(answer) => read_answer(answer.status().as_u16(), answer.body()),
            Err(reason) => Reply { answer: PushAnswer::NotNow(0), reason: Some(reason), takes_key: None },
        };
        if matches!(reply.answer, PushAnswer::NotNow(_)) {
            // Apple ties a connection to the first key that it saw there, and closes some itself.
            self.connection.close();
        }
        reply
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
        (429, _) => (PushAnswer::TooMany(0), Some(true)),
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
            (429, "TooManyRequests", TooMany(0), Some(true)),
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
