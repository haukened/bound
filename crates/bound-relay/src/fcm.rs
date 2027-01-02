//! Sends pushes to Google: Firebase Cloud Messaging, HTTP v1. Google wants a token for that, which it gives
//! for a request signed by the operator's key.
use std::path::Path;

use axum::http::{HeaderMap, HeaderValue, Request, Response, header};
use bound_relay_core::{PushAnswer, PushToSend, Service};
use bound_wire::write_header;
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use rustls::pki_types::{PrivatePkcs8KeyDer, pem::PemObject as _};
use serde_json::{Value, json};

use crate::{
    connection::Connection,
    push::{Messenger, Reply},
};

/// Where the messages go, and where the tokens come from. The key file names an address for the second one
/// too, but nothing but this is ever used.
const HOST: &str = "fcm.googleapis.com";
const TOKEN_HOST: &str = "oauth2.googleapis.com";
/// What the token is for: only this.
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// How long the signed request for a token counts, which is the most that Google allows. Its tokens last as
/// long, and the relay gets the next one a little earlier.
const TOKEN_SECONDS: u64 = 60 * 60;
const EARLIER: u64 = 5 * 60;
/// The longest that Google keeps a message for a phone that's off.
const MAX_LIFETIME: u64 = 28 * 24 * 60 * 60;
/// Google asks to wait this long if there were too many messages.
const AFTER_TOO_MANY: u64 = 60;
/// The operator has to do something first.
const AFTER_BAD_KEY: u64 = 60 * 60;
/// A phone that has just registered may not be known everywhere at Google yet.
const NEW_TOKEN_SECONDS: u64 = 60;

/// The file that Google gives the operator for a service account. It has more in it.
#[derive(serde::Deserialize)]
struct KeyFile {
    project_id: String,
    private_key_id: String,
    private_key: String,
    client_email: String,
}

/// The way to Google.
pub struct Google {
    key: RsaKeyPair,
    key_id: String,
    account: String,
    path: String,
    random: SystemRandom,
    /// The token from Google, and until when to use it.
    token: Option<(HeaderValue, u64)>,
    messages: Connection,
    tokens: Connection,
}

impl Google {
    /// Reads the key. It connects only once there's something to send.
    pub fn new(key_file: &Path) -> Result<Self, String> {
        Self::with(key_file, Connection::to(HOST)?, Connection::to(TOKEN_HOST)?)
    }

    /// For tests, with a server that isn't Google's. Releases don't have this.
    #[cfg(debug_assertions)]
    pub fn elsewhere(key_file: &Path, host: &str, port: u16, roots: rustls::RootCertStore) -> Result<Self, String> {
        Self::with(key_file, Connection::elsewhere(host, port, roots.clone())?, Connection::elsewhere(host, port, roots)?)
    }

    fn with(key_file: &Path, messages: Connection, tokens: Connection) -> Result<Self, String> {
        let file = std::fs::read(key_file).map_err(|error| format!("BOUND_FCM_KEY_FILE can't be read: {}", error.kind()))?;
        let file = serde_json::from_slice::<KeyFile>(&file).ok();
        let read = |file: KeyFile| {
            let key = PrivatePkcs8KeyDer::from_pem_slice(file.private_key.as_bytes()).ok()?;
            let is_plain = |c: u8| c.is_ascii_alphanumeric() || b"-.:".contains(&c);
            let is_name = !file.project_id.is_empty() && file.project_id.bytes().all(is_plain);
            is_name.then_some((RsaKeyPair::from_pkcs8(key.secret_pkcs8_der()).ok()?, file))
        };
        let (key, file) =
            file.and_then(read).ok_or("BOUND_FCM_KEY_FILE isn't a service account's key from Google, which is a file that ends in .json")?;
        Ok(Self {
            key,
            key_id: file.private_key_id,
            account: file.client_email,
            path: format!("/v1/projects/{}/messages:send", file.project_id),
            random: SystemRandom::new(),
            token: None,
            messages,
            tokens,
        })
    }

    /// The token from before, or a new one (RFC 7523).
    async fn token(&mut self, now: u64) -> Result<HeaderValue, Reply> {
        if let Some((token, until)) = &self.token
            && now < *until
        {
            return Ok(token.clone());
        }
        let assertion = self.signed_request(now).map_err(|reason| unreachable(reason.into()))?;
        let body = format!("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}");
        let request = Request::post(self.tokens.url("/token")).header(header::CONTENT_TYPE, "application/x-www-form-urlencoded").body(body);
        let request = request.map_err(|_| unreachable("the request can't be made".into()))?;
        let answer = self.tokens.ask(request).await.map_err(unreachable)?;
        let (token, lifetime) = read_token(&answer)?;
        self.token = Some((token.clone(), now + lifetime.min(TOKEN_SECONDS).saturating_sub(EARLIER)));
        Ok(token)
    }

    /// Says who asks, for what, and when (RFC 7519).
    fn signed_request(&self, now: u64) -> Result<String, &'static str> {
        let part = |value: Value| write_header(value.to_string().as_bytes());
        let head = part(json!({"alg": "RS256", "typ": "JWT", "kid": self.key_id}));
        let to = format!("https://{TOKEN_HOST}/token");
        let claims = part(json!({"iss": self.account, "scope": SCOPE, "aud": to, "iat": now, "exp": now + TOKEN_SECONDS}));
        let signed = format!("{head}.{claims}");
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key.sign(&RSA_PKCS1_SHA256, &self.random, signed.as_bytes(), &mut signature).map_err(|_| "the key can't sign")?;
        Ok(format!("{signed}.{}", write_header(&signature)))
    }

    async fn exchange(&mut self, push: &PushToSend, now: u64) -> Result<Reply, Reply> {
        let token = self.token(now).await?;
        // Only that there's something. The phone asks the relay what.
        let message = json!({"message": {
            "fid": String::from_utf8_lossy(&push.token),
            "data": {"about": "files"},
            "android": {"priority": "high", "ttl": format!("{}s", push.expires_at.saturating_sub(now).min(MAX_LIFETIME))},
        }});
        let request = Request::post(self.messages.url(&self.path))
            .header(header::AUTHORIZATION, token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(message.to_string())
            .map_err(|_| unreachable("the request can't be made".into()))?;
        Ok(read_answer(&self.messages.ask(request).await.map_err(unreachable)?, now))
    }
}

impl Messenger for Google {
    const SERVICE: Service = Service::Google;

    async fn send(&mut self, push: &PushToSend, now: u64) -> Reply {
        let reply = self.exchange(push, now).await.unwrap_or_else(|reply| reply);
        if matches!(reply.answer, PushAnswer::NotNow(_)) {
            self.messages.close();
            self.tokens.close();
        }
        if reply.takes_key == Some(false) {
            self.token = None;
        }
        reply
    }
}

fn unreachable(reason: String) -> Reply {
    Reply { answer: PushAnswer::NotNow(0), reason: Some(reason), takes_key: None }
}

fn bad_key(reason: String) -> Reply {
    Reply { answer: PushAnswer::NotNow(AFTER_BAD_KEY), reason: Some(reason), takes_key: Some(false) }
}

/// Google's word for a problem, if it's one that may be logged.
fn word(value: Option<&Value>, status: u16) -> String {
    let is_word = |word: &&str| !word.is_empty() && word.len() <= 40 && word.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    value.and_then(Value::as_str).filter(is_word).map_or_else(|| format!("status {status}"), Into::into)
}

/// How many seconds Google wants to be left alone, at most a day.
fn retry_after(headers: &HeaderMap) -> u64 {
    let seconds = headers.get(header::RETRY_AFTER).and_then(|value| value.to_str().ok()).and_then(|text| text.trim().parse().ok());
    seconds.unwrap_or(0).min(24 * 60 * 60)
}

fn read_token(answer: &Response<Vec<u8>>) -> Result<(HeaderValue, u64), Reply> {
    let body: Value = serde_json::from_slice(answer.body()).unwrap_or_default();
    let status = answer.status().as_u16();
    if status == 200 {
        let token = body.get("access_token").and_then(Value::as_str).and_then(|token| HeaderValue::try_from(format!("Bearer {token}")).ok());
        let mut token = token.ok_or_else(|| unreachable("there's no token in the answer".into()))?;
        token.set_sensitive(true);
        return Ok((token, body.get("expires_in").and_then(Value::as_u64).unwrap_or(0)));
    }
    let reason = word(body.get("error"), status);
    Err(match status {
        400..=428 | 430..=499 => bad_key(reason),
        _ => Reply { answer: PushAnswer::NotNow(retry_after(answer.headers())), reason: Some(reason), takes_key: None },
    })
}

/// What Google's answers mean, by its pages "FCM error codes" and "ErrorCode".
fn read_answer(answer: &Response<Vec<u8>>, now: u64) -> Reply {
    let status = answer.status().as_u16();
    if status == 200 {
        return Reply { answer: PushAnswer::Sent, reason: None, takes_key: Some(true) };
    }
    let body: Value = serde_json::from_slice(answer.body()).unwrap_or_default();
    let details = body.pointer("/error/details").and_then(Value::as_array);
    // Without one, the problem isn't about the message.
    let code = details.and_then(|details| details.iter().find_map(|detail| detail.get("errorCode")));
    let reason = word(code.or(body.pointer("/error/status")), status);
    let later = retry_after(answer.headers());
    let (answer, takes_key) = match (status, reason.as_str()) {
        (404, "UNREGISTERED") => (PushAnswer::BadToken(Some(now.saturating_sub(NEW_TOKEN_SECONDS))), Some(true)),
        (400, _) | (403, "SENDER_ID_MISMATCH") => (PushAnswer::Refused, Some(true)),
        // The token, what the account may do, or the project.
        (401 | 403 | 404, _) => return bad_key(reason),
        (429, _) => (PushAnswer::TooMany(later.max(AFTER_TOO_MANY)), Some(true)),
        (402..=499, _) => (PushAnswer::Refused, Some(true)),
        _ => (PushAnswer::NotNow(later), None),
    };
    Reply { answer, reason: Some(reason), takes_key }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str, later: Option<&str>) -> Response<Vec<u8>> {
        let answer = Response::builder().status(status);
        let answer = if let Some(later) = later { answer.header("Retry-After", later) } else { answer };
        answer.body(body.into()).unwrap()
    }
    fn problem(status: &str, code: Option<&str>) -> String {
        let mut details = vec![json!({"@type": "type.googleapis.com/google.rpc.BadRequest", "fieldViolations": []})];
        details.extend(code.map(|code| json!({"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code})));
        json!({"error": {"code": status.len(), "message": "Words.", "status": status, "details": details}}).to_string()
    }

    #[test]
    fn every_answer_has_a_meaning() {
        use PushAnswer::*;
        for (status, general, code, meaning, takes_key) in [
            (400, "INVALID_ARGUMENT", Some("INVALID_ARGUMENT"), Refused, Some(true)),
            (403, "PERMISSION_DENIED", Some("SENDER_ID_MISMATCH"), Refused, Some(true)),
            (404, "NOT_FOUND", Some("UNREGISTERED"), BadToken(Some(940)), Some(true)),
            (429, "RESOURCE_EXHAUSTED", Some("QUOTA_EXCEEDED"), TooMany(60), Some(true)),
            (500, "INTERNAL", Some("INTERNAL"), NotNow(0), None),
            (503, "UNAVAILABLE", Some("UNAVAILABLE"), NotNow(0), None),
            (401, "UNAUTHENTICATED", None, NotNow(3600), Some(false)),
            (403, "PERMISSION_DENIED", None, NotNow(3600), Some(false)),
            (404, "NOT_FOUND", None, NotNow(3600), Some(false)),
        ] {
            let reply = read_answer(&answer(status, &problem(general, code), None), 1000);
            assert_eq!((reply.answer, reply.reason.as_deref(), reply.takes_key), (meaning, code.or(Some(general)), takes_key));
        }
        assert_eq!(read_answer(&answer(503, "", Some("120")), 0).answer, NotNow(120));
        assert_eq!(read_answer(&answer(429, "", Some("7200")), 0).answer, TooMany(7200));
        assert_eq!(read_answer(&answer(429, "", Some("5")), 0).answer, TooMany(60));
        assert_eq!(read_answer(&answer(503, "", Some("99999999")), 0).answer, NotNow(86400));
        // Whatever isn't one of Google's words stays out of the log.
        for body in ["", "<html>", r#"{"error":{"status":"a b"}}"#, r#"{"error":"x"}"#, r#"{"error":{"status":7}}"#] {
            assert_eq!(read_answer(&answer(502, body, None), 0).reason.as_deref(), Some("status 502"));
        }
    }

    #[test]
    fn a_refused_key_is_told_from_an_outage() {
        let read = |status, body: &str| read_token(&answer(status, body, Some("90"))).err().unwrap();
        let refused = read(400, r#"{"error":"invalid_grant","error_description":"Invalid JWT Signature."}"#);
        assert_eq!((refused.answer, refused.reason.as_deref(), refused.takes_key), (PushAnswer::NotNow(3600), Some("invalid_grant"), Some(false)));
        for status in [429, 500, 503] {
            assert_eq!((read(status, "").answer, read(status, "").takes_key), (PushAnswer::NotNow(90), None));
        }
        for bad in ["", "{}", r#"{"access_token":5}"#, r#"{"access_token":"a\nb"}"#] {
            assert_eq!(read(200, bad).takes_key, None);
        }
        let (token, lifetime) = read_token(&answer(200, r#"{"access_token":"a.b-c","expires_in":3599,"token_type":"Bearer"}"#, None)).ok().unwrap();
        assert!(token == "Bearer a.b-c" && token.is_sensitive() && lifetime == 3599);
    }
}
