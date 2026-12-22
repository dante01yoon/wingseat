//! Who may be the viewer: a single-use pairing token, devices that may come back, plus Host and
//! Origin checks.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use axum::http::{HeaderMap, header};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use serde::Serialize;
use subtle::ConstantTimeEq;

/// 256 random bits. Has no `Debug`, so it cannot end up in a log by accident.
struct Token(String);

impl Token {
    fn random() -> Self {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).expect("the system random source works");
        Self(BASE64_URL_SAFE_NO_PAD.encode(bytes))
    }

    fn is(&self, presented: &str) -> bool {
        self.0.as_bytes().ct_eq(presented.as_bytes()).into()
    }
}

/// The one outstanding pairing token.
///
/// Redeeming consumes it. It lives only in this process's memory and on the terminal of the person
/// who started the host. There is never a cookie: browsers would also send that to every other
/// port on the same host, including a server started by the agent.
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
        self.0.lock().unwrap().take_if(|token| token.is(presented)).is_some()
    }

    /// Someone is watching, so nobody else needs a link.
    pub fn retire(&self) {
        *self.0.lock().unwrap() = None;
    }
}

pub type DeviceId = u32;

const FORGET_AFTER: Duration = Duration::from_secs(12 * 60 * 60);

struct Device {
    id: DeviceId,
    name: &'static str,
    secret: Token,
    seen: Instant,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeviceStatus {
    pub id: DeviceId,
    pub name: &'static str,
}

/// Browsers that paired since the host started. Each has a secret of its own to come back with.
///
/// The list exists only in memory. On disk, the agent could add itself.
#[derive(Default)]
pub struct Devices(Mutex<(DeviceId, Vec<Device>)>);

impl Devices {
    pub fn add(&self, user_agent: &str, now: Instant) -> DeviceId {
        let (last, devices) = &mut *self.0.lock().unwrap();
        *last += 1;
        devices.push(Device { id: *last, name: device_name(user_agent), secret: Token::random(), seen: now });
        *last
    }

    pub fn secret(&self, id: DeviceId) -> Option<String> {
        let (_, devices) = &*self.0.lock().unwrap();
        devices.iter().find(|device| device.id == id).map(|device| device.secret.0.clone())
    }

    /// The device that holds this secret, unless it was forgotten.
    pub fn recognize(&self, presented: &str, now: Instant) -> Option<DeviceId> {
        let (_, devices) = &mut *self.0.lock().unwrap();
        devices.retain(|device| now.saturating_duration_since(device.seen) < FORGET_AFTER);
        devices.iter().find(|device| device.secret.is(presented)).map(|device| device.id)
    }

    pub fn left(&self, id: DeviceId, now: Instant) {
        let (_, devices) = &mut *self.0.lock().unwrap();
        devices.iter_mut().filter(|device| device.id == id).for_each(|device| device.seen = now);
    }

    pub fn forget(&self, id: DeviceId) {
        self.0.lock().unwrap().1.retain(|device| device.id != id);
    }

    pub fn list(&self) -> Vec<DeviceStatus> {
        let (_, devices) = &*self.0.lock().unwrap();
        devices.iter().map(|device| DeviceStatus { id: device.id, name: device.name }).collect()
    }
}

/// Only names from this list, because a browser can claim to be called anything.
fn device_name(user_agent: &str) -> &'static str {
    let names = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android device"),
        ("Macintosh", "Mac or iPad"),
        ("Windows", "Windows PC"),
        ("Linux", "Linux PC"),
    ];
    names.iter().find(|(hint, _)| user_agent.contains(hint)).map_or("Unknown device", |(_, name)| name)
}

/// Where a browser may keep the secret that lets it come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// Not at all. On a LAN anyone could have read it on the way.
    Nowhere,
    /// In the page's memory. Browsers store more than that in files the agent can read.
    WhileOpen,
    /// In the tab's storage, on a device that is not this Mac.
    AcrossReloads,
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

    pub fn keep(&self, viewer: IpAddr) -> Keep {
        match self.ip() {
            ip if ip.is_loopback() => Keep::WhileOpen,
            ip if !is_tailscale(ip) => Keep::Nowhere,
            ip if ip == viewer => Keep::WhileOpen,
            _ => Keep::AcrossReloads,
        }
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
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || is_tailscale(ip),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    }
}

/// 100.64.0.0/10 and fd7a:115c:a1e0::/48, the ranges Tailscale assigns from. It encrypts everything
/// between two devices.
fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64,
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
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
    fn a_device_comes_back_with_its_own_secret_until_it_is_forgotten() {
        let (devices, now) = (Devices::default(), Instant::now());
        let phone = devices.add("Mozilla/5.0 (iPhone; ...", now);
        let other = devices.add("<b>evil</b>", now);
        let secret = devices.secret(phone).unwrap();
        assert_ne!(secret, devices.secret(other).unwrap());
        assert_eq!(devices.recognize(&secret, now), Some(phone));
        assert_eq!(devices.recognize("", now), None);
        assert_eq!(devices.recognize(&secret[..42], now), None);
        assert_eq!(devices.list()[0], DeviceStatus { id: phone, name: "iPhone" });
        assert_eq!(devices.list()[1].name, "Unknown device");

        devices.left(phone, now + FORGET_AFTER / 2);
        assert_eq!(
            devices.recognize(&secret, now + FORGET_AFTER),
            Some(phone),
            "counted from the last visit"
        );
        devices.forget(phone);
        assert_eq!(devices.recognize(&secret, now), None);
        assert!(devices.add("iPhone", now) > other, "ids are not reused");
    }

    #[test]
    fn a_secret_is_kept_only_where_neither_the_network_nor_the_agent_can_read_it() {
        let keep = |listen: &str, viewer: &str| {
            let address = SocketAddr::new(listen.parse().unwrap(), 80);
            Authority::private(address).unwrap().keep(viewer.parse().unwrap())
        };
        assert_eq!(keep("100.101.102.103", "100.64.0.9"), Keep::AcrossReloads);
        assert_eq!(keep("fd7a:115c:a1e0::1", "fd7a:115c:a1e0::2"), Keep::AcrossReloads);
        assert_eq!(keep("100.101.102.103", "100.101.102.103"), Keep::WhileOpen, "a browser on this Mac");
        assert_eq!(keep("127.0.0.1", "127.0.0.1"), Keep::WhileOpen);
        assert_eq!(keep("192.168.0.5", "192.168.0.9"), Keep::Nowhere);
        assert_eq!(keep("fd00::1", "fd00::2"), Keep::Nowhere);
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
