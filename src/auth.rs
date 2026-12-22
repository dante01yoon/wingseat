//! Who may be the viewer: a single-use pairing token, plus Host and Origin checks.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use anyhow::{Result, ensure};
use axum::http::{HeaderMap, header};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use subtle::ConstantTimeEq;

/// 256 random bits. Has no `Debug`, so it cannot end up in a log by accident.
struct Token(String);

impl Token {
    fn random() -> Self {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).expect("the system random source works");
        Self(BASE64_URL_SAFE_NO_PAD.encode(bytes))
    }
}

/// The one outstanding pairing token.
///
/// Redeeming consumes it. From then on the open WebSocket is the credential, so there is no cookie
/// or session id for another process to find. (A cookie would also be sent to every other port on
/// localhost, including a server started by the agent.) It lives only in this process's memory
/// and on the terminal of the person who started the host.
#[derive(Default)]
pub struct Pairing(Mutex<Option<Token>>);

impl Pairing {
    /// Replaces the token and returns the new one, for showing to the human.
    pub fn renew(&self) -> String {
        let token = Token::random();
        let shown = token.0.clone();
        *self.0.lock().unwrap() = Some(token);
        shown
    }

    pub fn redeem(&self, presented: &str) -> bool {
        let mut current = self.0.lock().unwrap();
        let matches =
            current.as_ref().is_some_and(|token| token.0.as_bytes().ct_eq(presented.as_bytes()).into());
        if matches {
            *current = None;
        }
        matches
    }
}

/// The address the viewer's browser must be talking to.
///
/// A page on another site can make a browser send requests here, and DNS rebinding can make them
/// look same-origin, but it cannot forge `Host` or `Origin`.
#[derive(Clone, Copy)]
pub struct Authority(SocketAddr);

impl Authority {
    /// Refuses addresses reachable from the public internet, and wildcards that might be.
    pub fn private(address: SocketAddr) -> Result<Self> {
        ensure!(
            is_private(address.ip()),
            "{} is not a loopback, LAN or Tailscale address. Name one interface, not a wildcard",
            address.ip()
        );
        Ok(Self(address))
    }

    pub fn ip(&self) -> IpAddr {
        self.0.ip()
    }

    pub fn allows_host(&self, headers: &HeaderMap) -> bool {
        self.host(headers).is_some()
    }

    pub fn allows_origin(&self, headers: &HeaderMap) -> bool {
        let origin = single(headers, header::ORIGIN);
        self.host(headers).is_some_and(|host| origin == Some(&format!("http://{host}")))
    }

    fn host<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        single(headers, header::HOST).filter(|host| {
            *host == self.0.to_string()
                || self.0.ip().is_loopback() && *host == format!("localhost:{}", self.0.port())
        })
    }
}

impl fmt::Display for Authority {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Repeated headers are refused, not resolved.
fn single(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        // 100.64.0.0/10 is the shared range Tailscale assigns from.
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || (a == 100 && b & 0xc0 == 64)
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_pairs_once() {
        let pairing = Pairing::default();
        assert!(!pairing.redeem(""));
        let token = pairing.renew();
        assert_eq!(token.len(), 43, "256 bits in base64");
        assert!(!pairing.redeem(&token[..42]));
        assert!(!pairing.redeem(&"A".repeat(43)));
        assert!(pairing.redeem(&token));
        assert!(!pairing.redeem(&token));
    }

    #[test]
    fn renewing_retires_the_old_token() {
        let pairing = Pairing::default();
        let old = pairing.renew();
        let new = pairing.renew();
        assert!(!pairing.redeem(&old));
        assert!(pairing.redeem(&new));
    }

    #[test]
    fn only_private_addresses_can_be_listened_on() {
        let allowed = |ip: &str| Authority::private(SocketAddr::new(ip.parse().unwrap(), 80)).is_ok();
        for ip in ["127.0.0.1", "::1", "192.168.0.5", "10.1.2.3", "172.16.0.1", "100.101.102.103", "fd7a::1"]
        {
            assert!(allowed(ip), "{ip}");
        }
        for ip in ["0.0.0.0", "::", "8.8.8.8", "100.128.0.1", "172.32.0.1", "2001:db8::1"] {
            assert!(!allowed(ip), "{ip}");
        }
    }

    #[test]
    fn host_and_origin_must_name_this_server() {
        let local = Authority::private("127.0.0.1:7878".parse().unwrap()).unwrap();
        let lan = Authority::private("192.168.0.5:7878".parse().unwrap()).unwrap();
        let check = |authority: Authority, host: &str, origin: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            headers.insert(header::ORIGIN, origin.parse().unwrap());
            authority.allows_origin(&headers)
        };
        assert!(check(local, "127.0.0.1:7878", "http://127.0.0.1:7878"));
        assert!(check(local, "localhost:7878", "http://localhost:7878"));
        assert!(check(lan, "192.168.0.5:7878", "http://192.168.0.5:7878"));

        assert!(!check(lan, "localhost:7878", "http://localhost:7878"));
        assert!(!check(local, "evil.example:7878", "http://evil.example:7878"), "DNS rebinding");
        assert!(!check(local, "127.0.0.1:7878", "http://evil.example"), "cross-site");
        assert!(!check(local, "127.0.0.1:7878", "http://localhost:3000"), "another local port");
        assert!(!check(local, "127.0.0.1:7878", "null"));
        assert!(!local.allows_origin(&HeaderMap::new()));
    }
}
