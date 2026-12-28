use ipnet::IpNet;
use sha2::{Digest, Sha256};
use std::{net::IpAddr, net::SocketAddr, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub listen: SocketAddr,
    pub internal_listen: SocketAddr,
    pub data_dir: PathBuf,
    pub token_hash: [u8; 32],
    pub trusted_proxies: Vec<IpNet>,
    pub max_part_size: u64,
    pub max_file_size: u64,
    pub max_storage: u64,
    pub min_free_disk: u64,
    pub max_unfinished: usize,
    pub max_concurrent: usize,
    pub lifetime_secs: u64,
}

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

impl Config {
    /// `get` looks up a setting by name, so tests don't touch the process environment.
    pub fn load(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let token = match (get("BOUND_UPLOAD_TOKEN"), get("BOUND_UPLOAD_TOKEN_FILE")) {
            (Some(_), Some(_)) => {
                return Err("set only one of BOUND_UPLOAD_TOKEN and BOUND_UPLOAD_TOKEN_FILE".into());
            }
            (Some(t), None) => t,
            (None, Some(path)) => std::fs::read_to_string(path)
                .map_err(|e| format!("BOUND_UPLOAD_TOKEN_FILE can't be read: {}", e.kind()))?,
            (None, None) => {
                return Err("BOUND_UPLOAD_TOKEN or BOUND_UPLOAD_TOKEN_FILE is required".into());
            }
        };
        let token = token.trim();
        if token.len() < 32 {
            return Err("the upload token must have at least 32 characters".into());
        }

        let num = |name: &str, default: u64| -> Result<u64, String> {
            match get(name) {
                None => Ok(default),
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) if n > 0 => Ok(n),
                    _ => Err(format!("{name} must be a whole number above zero")),
                },
            }
        };
        let addr = |name: &str, default: &str| -> Result<SocketAddr, String> {
            get(name)
                .unwrap_or_else(|| default.into())
                .parse()
                .map_err(|_| format!("{name} must look like 0.0.0.0:8080"))
        };

        Ok(Config {
            listen: addr("BOUND_LISTEN", "0.0.0.0:8080")?,
            internal_listen: addr("BOUND_INTERNAL_LISTEN", "0.0.0.0:9090")?,
            data_dir: get("BOUND_DATA_DIR")
                .unwrap_or_else(|| "/data".into())
                .into(),
            token_hash: Sha256::digest(token.as_bytes()).into(),
            trusted_proxies: parse_proxies(get("BOUND_TRUSTED_PROXIES"))?,
            max_part_size: num("BOUND_MAX_PART_SIZE", 64 * MIB)?,
            max_file_size: num("BOUND_MAX_FILE_SIZE", 5 * GIB)?,
            max_storage: num("BOUND_MAX_STORAGE", 20 * GIB)?,
            min_free_disk: num("BOUND_MIN_FREE_DISK", 5 * GIB)?,
            max_unfinished: num("BOUND_MAX_UNFINISHED", 20)? as usize,
            max_concurrent: num("BOUND_MAX_CONCURRENT", 32)? as usize,
            lifetime_secs: num("BOUND_LIFETIME_SECONDS", 24 * 3600)?,
        })
    }
}

fn parse_proxies(value: Option<String>) -> Result<Vec<IpNet>, String> {
    let value = value.ok_or("BOUND_TRUSTED_PROXIES is required")?;
    let mut nets = Vec::new();
    for item in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let net: IpNet = item
            .parse()
            .or_else(|_| item.parse::<IpAddr>().map(IpNet::from))
            .map_err(|_| "BOUND_TRUSTED_PROXIES must list IP addresses or CIDR ranges")?;
        let shortest = if net.addr().is_ipv4() { 8 } else { 16 };
        if net.prefix_len() < shortest {
            return Err("BOUND_TRUSTED_PROXIES contains a range that is too broad".into());
        }
        nets.push(net);
    }
    if nets.is_empty() {
        return Err("BOUND_TRUSTED_PROXIES must not be empty".into());
    }
    Ok(nets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(pairs: &[(&str, &str)]) -> Result<Config, String> {
        Config::load(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }
    const TOKEN: (&str, &str) = ("BOUND_UPLOAD_TOKEN", "0123456789abcdef0123456789abcdef");

    #[test]
    fn accepts_addresses_and_ranges() {
        let c = load(&[
            TOKEN,
            ("BOUND_TRUSTED_PROXIES", "172.30.0.1, 10.0.0.0/8,::1"),
        ])
        .unwrap();
        assert_eq!(c.trusted_proxies.len(), 3);
        assert_eq!(c.max_part_size, 64 * MIB);
    }

    #[test]
    fn refuses_missing_invalid_or_trust_all_proxies() {
        assert!(load(&[TOKEN]).unwrap_err().contains("required"));
        for bad in [
            "",
            " , ",
            "caddy",
            "0.0.0.0/0",
            "::/0",
            "0.0.0.0/1,128.0.0.0/1",
            "*",
        ] {
            assert!(
                load(&[TOKEN, ("BOUND_TRUSTED_PROXIES", bad)]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn refuses_missing_or_short_token_without_echoing_it() {
        let p = ("BOUND_TRUSTED_PROXIES", "127.0.0.1");
        assert!(load(&[p]).is_err());
        let e = load(&[p, ("BOUND_UPLOAD_TOKEN", "hunter2")]).unwrap_err();
        assert!(!e.contains("hunter2"));
    }

    #[test]
    fn refuses_bad_numbers() {
        for bad in ["0", "-1", "5GB"] {
            let r = load(&[
                TOKEN,
                ("BOUND_TRUSTED_PROXIES", "::1"),
                ("BOUND_MAX_STORAGE", bad),
            ]);
            assert!(r.is_err(), "{bad}");
        }
    }
}
