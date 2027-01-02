//! Settings from the environment.
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
};

use bound_relay_core::Limits;
use bound_wire::MAX_RELAY_ADDRESS_BYTES;
use ipnet::IpNet;

/// What the operator chose.
#[derive(Clone, Debug)]
pub struct Config {
    /// Where devices find the relay, without a slash at the end.
    pub public_url: String,
    /// Whose word on client addresses counts.
    pub trusted_proxies: Vec<IpNet>,
    /// Where requests come in.
    pub listen: SocketAddr,
    /// Where status and metrics are.
    pub internal_listen: SocketAddr,
    /// Where all data is.
    pub data_dir: PathBuf,
    /// How many requests with bodies are read at once.
    pub max_concurrent: usize,
    /// Whether every request is logged, and not only security events. For finding faults.
    pub logs_requests: bool,
    /// What may be kept.
    pub limits: Limits,
    /// How to reach phones through Apple, if the operator has a key for that.
    pub apple: Option<AppleConfig>,
    /// The file with the key to reach phones through Google, if the operator has one.
    pub google_key: Option<PathBuf>,
}

/// What Apple needs to know about the operator's app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleConfig {
    /// The file with the key from Apple.
    pub key_file: PathBuf,
    /// The key's ID.
    pub key_id: String,
    /// The team that the key belongs to.
    pub team_id: String,
    /// The app's bundle ID.
    pub topic: String,
}

const GB: u64 = 1_000_000_000;
const DAY: u64 = 24 * 60 * 60;

impl Config {
    /// Reads the settings. `get` looks one up by name, so tests don't touch the environment.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let number = |name: &str, usual: u64| match get(name) {
            None => Ok(usual),
            Some(text) => text.trim().parse().ok().filter(|n| *n > 0).ok_or(format!("{name} must be a whole number above zero")),
        };
        let size = |name: &str, usual: u64| match get(name) {
            None => Ok(usual),
            Some(text) => read_size(&text).ok_or(format!("{name} must be a size such as 5GB")),
        };
        let address = |name: &str, usual: &str| {
            let text = get(name).unwrap_or_else(|| usual.into());
            text.trim().parse().map_err(|_| format!("{name} must look like 0.0.0.0:8080"))
        };
        let identity_bytes = size("BOUND_IDENTITY_QUOTA", 20 * GB)?;
        Ok(Self {
            public_url: read_url(get("BOUND_PUBLIC_URL"))?,
            trusted_proxies: read_proxies(get("BOUND_TRUSTED_PROXIES"))?,
            listen: address("BOUND_LISTEN", "0.0.0.0:8080")?,
            internal_listen: address("BOUND_INTERNAL_LISTEN", "0.0.0.0:9090")?,
            data_dir: data_dir(&get),
            max_concurrent: usize::try_from(number("BOUND_MAX_CONCURRENT", 32)?).unwrap_or(usize::MAX).min(10_000),
            logs_requests: match get("BOUND_LOG_LEVEL").as_deref().map(str::trim) {
                None | Some("warn") => false,
                Some("info") => true,
                Some(_) => return Err("BOUND_LOG_LEVEL must be info or warn".into()),
            },
            limits: Limits {
                file_bytes: size("BOUND_MAX_FILE_SIZE", 5 * GB)?,
                identity_bytes,
                total_bytes: get("BOUND_MAX_STORAGE").map(|_| size("BOUND_MAX_STORAGE", 0)).transpose()?,
                free_bytes: size("BOUND_MIN_FREE_DISK", 5 * GB)?,
                lifetime: number("BOUND_MAX_LIFETIME_DAYS", 30)?.min(30) * DAY,
                unfinished: usize::try_from(number("BOUND_MAX_UNFINISHED", 20)?).unwrap_or(usize::MAX),
                allows_people: match get("BOUND_PEOPLE").as_deref().map(str::trim) {
                    None | Some("on") => true,
                    Some("off") => false,
                    Some(_) => return Err("BOUND_PEOPLE must be on or off".into()),
                },
                person_bytes: size("BOUND_PERSON_QUOTA", 5 * GB)?,
                people_bytes: size("BOUND_PEOPLE_QUOTA", identity_bytes / 2)?,
            },
            apple: read_apple(&get)?,
            google_key: get("BOUND_FCM_KEY_FILE").map(|path| path.trim().to_owned()).filter(|path| !path.is_empty()).map(Into::into),
        })
    }
}

/// Where all data is. Commands other than the server need it too.
pub fn data_dir(get: impl Fn(&str) -> Option<String>) -> PathBuf {
    get("BOUND_DATA_DIR").unwrap_or_else(|| "/data".into()).into()
}

/// Reads the settings for Apple: all of them or none. An empty one counts as missing, as Compose
/// passes on variables that aren't set.
fn read_apple(get: impl Fn(&str) -> Option<String>) -> Result<Option<AppleConfig>, String> {
    const NAMES: [&str; 4] = ["BOUND_APNS_KEY_FILE", "BOUND_APNS_KEY_ID", "BOUND_APNS_TEAM_ID", "BOUND_APNS_TOPIC"];
    let values = NAMES.map(|name| get(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()));
    if values.iter().all(Option::is_none) {
        return Ok(None);
    }
    let [Some(key_file), Some(key_id), Some(team_id), Some(topic)] = values else {
        let missing: Vec<_> = NAMES.into_iter().zip(&values).filter(|(_, value)| value.is_none()).map(|(name, _)| name).collect();
        return Err(format!("push through Apple needs all four BOUND_APNS_ settings, and there's no {}", missing.join(" or ")));
    };
    for (name, id) in [("BOUND_APNS_KEY_ID", &key_id), ("BOUND_APNS_TEAM_ID", &team_id)] {
        if id.len() != 10 || !id.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(format!("{name} must be the 10 letters and digits from Apple"));
        }
    }
    if !topic.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)) {
        return Err("BOUND_APNS_TOPIC must be the app's bundle ID, such as com.example.app".into());
    }
    Ok(Some(AppleConfig { key_file: key_file.into(), key_id, team_id, topic }))
}

/// Reads `5GB`, `512 MB` or a number of bytes.
fn read_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, unit) = text.split_at_checked(digits)?;
    let unit = match unit.trim() {
        "" | "B" => 1,
        "MB" => 1_000_000,
        "GB" => GB,
        "TB" => 1000 * GB,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(unit).filter(|size| *size > 0)
}

/// Reads the relay's address. Devices sign it, so there must be only one way to write it.
pub fn read_url(value: Option<String>) -> Result<String, String> {
    let value = value.ok_or("BOUND_PUBLIC_URL is required")?;
    let url = value.trim().trim_end_matches('/');
    let host = url.strip_prefix("https://").ok_or("BOUND_PUBLIC_URL must start with https://")?;
    let is_plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-:[]".contains(&c);
    if host.is_empty() || !host.bytes().all(is_plain) || url.len() > MAX_RELAY_ADDRESS_BYTES || url.ends_with(":443") {
        return Err("BOUND_PUBLIC_URL must be only a host in lowercase, such as https://relay.example".into());
    }
    Ok(url.into())
}

fn read_proxies(value: Option<String>) -> Result<Vec<IpNet>, String> {
    let value = value.ok_or("BOUND_TRUSTED_PROXIES is required")?;
    let mut proxies = Vec::new();
    for item in value.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let net = item.parse().or_else(|_| item.parse::<IpAddr>().map(IpNet::from));
        let net: IpNet = net.map_err(|_| "BOUND_TRUSTED_PROXIES must list IP addresses or CIDR ranges")?;
        if net.prefix_len() < if net.addr().is_ipv4() { 8 } else { 16 } {
            return Err("BOUND_TRUSTED_PROXIES contains a range that is too broad".into());
        }
        proxies.push(net);
    }
    if proxies.is_empty() { Err("BOUND_TRUSTED_PROXIES must not be empty".into()) } else { Ok(proxies) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const URL: (&str, &str) = ("BOUND_PUBLIC_URL", "https://relay.example/");
    const PROXY: (&str, &str) = ("BOUND_TRUSTED_PROXIES", "172.30.0.1, 10.0.0.0/8,::1");

    fn load(pairs: &[(&str, &str)]) -> Result<Config, String> {
        // The last one counts.
        Config::load(|name| pairs.iter().rev().find(|(known, _)| *known == name).map(|(_, value)| value.to_string()))
    }

    #[test]
    fn two_settings_are_enough() {
        let config = load(&[URL, PROXY]).unwrap();
        assert_eq!((config.public_url.as_str(), config.trusted_proxies.len()), ("https://relay.example", 3));
        assert_eq!((config.limits.file_bytes, config.limits.total_bytes, config.limits.lifetime), (5 * GB, None, 30 * DAY));
        assert!(config.limits.allows_people);
        assert!(!config.logs_requests);
        assert_eq!((config.limits.person_bytes, config.limits.people_bytes), (5 * GB, 10 * GB));
        let limits = |setting| load(&[URL, PROXY, setting]).unwrap().limits;
        assert_eq!(limits(("BOUND_IDENTITY_QUOTA", "8GB")).people_bytes, 4 * GB);
        assert_eq!((limits(("BOUND_PEOPLE_QUOTA", "3GB")).people_bytes, limits(("BOUND_PERSON_QUOTA", "2GB")).person_bytes), (3 * GB, 2 * GB));
        assert!(load(&[PROXY]).unwrap_err().contains("BOUND_PUBLIC_URL"));
        assert!(load(&[URL]).unwrap_err().contains("BOUND_TRUSTED_PROXIES"));
    }

    #[test]
    fn push_through_google_needs_one_setting() {
        let key = |value| load(&[URL, PROXY, ("BOUND_FCM_KEY_FILE", value)]).unwrap();
        assert_eq!(key(" /run/secrets/fcm ").google_key, Some("/run/secrets/fcm".into()));
        assert_eq!((key("").google_key, key("x").apple), (None, None));
    }

    #[test]
    fn push_through_apple_needs_all_four_settings() {
        const ALL: [(&str, &str); 4] = [
            ("BOUND_APNS_KEY_FILE", "/run/secrets/apns"),
            ("BOUND_APNS_KEY_ID", "ABC123DEFG"),
            ("BOUND_APNS_TEAM_ID", "DEF123GHIJ"),
            ("BOUND_APNS_TOPIC", "com.example.app"),
        ];
        let with = |push: &[(&str, &str)]| load(&[&[URL, PROXY], push].concat()).map(|config| config.apple);
        assert_eq!(with(&[]).unwrap(), None);
        assert_eq!(with(&ALL.map(|(name, _)| (name, " "))).unwrap(), None);
        assert_eq!(with(&ALL).unwrap().unwrap().topic, "com.example.app");
        for (name, _) in ALL {
            let others: Vec<_> = ALL.into_iter().filter(|(other, _)| *other != name).collect();
            let problem = with(&others).unwrap_err();
            assert!(problem.ends_with(&format!("there's no {name}")), "{problem}");
        }
        for (name, bad) in [("BOUND_APNS_KEY_ID", "ABC"), ("BOUND_APNS_TEAM_ID", "DEF123GHI\""), ("BOUND_APNS_TOPIC", "com example")] {
            assert!(with(&[&ALL[..], &[(name, bad)]].concat()).unwrap_err().starts_with(name));
        }
    }

    #[test]
    fn unsafe_or_unclear_settings_are_refused() {
        for bad in ["", " , ", "caddy", "0.0.0.0/0", "::/0", "0.0.0.0/1,128.0.0.0/1", "*"] {
            assert!(load(&[URL, ("BOUND_TRUSTED_PROXIES", bad)]).is_err(), "{bad}");
        }
        for bad in [
            "",
            "relay.example",
            "http://relay.example",
            "https://",
            "https://Relay.example",
            "https://a.example/path",
            "https://a@b",
            "https://a.example:443",
        ] {
            assert!(load(&[PROXY, ("BOUND_PUBLIC_URL", bad)]).is_err(), "{bad}");
        }
        assert!(!load(&[URL, PROXY, ("BOUND_PEOPLE", "off")]).unwrap().limits.allows_people);
        assert_eq!(load(&[URL, PROXY, ("BOUND_PEOPLE", "no")]).unwrap_err(), "BOUND_PEOPLE must be on or off");
        let logs = |level| load(&[URL, PROXY, ("BOUND_LOG_LEVEL", level)]).map(|config| config.logs_requests);
        assert_eq!((logs("info"), logs("warn")), (Ok(true), Ok(false)));
        assert_eq!(logs("debug").unwrap_err(), "BOUND_LOG_LEVEL must be info or warn");
        for bad in ["0", "-1", "5 GiB", "GB", "99999999999TB"] {
            assert!(load(&[URL, PROXY, ("BOUND_MAX_STORAGE", bad)]).is_err(), "{bad}");
        }
        assert_eq!(load(&[URL, PROXY, ("BOUND_MAX_STORAGE", " 512 MB")]).unwrap().limits.total_bytes, Some(512_000_000));
    }
}
