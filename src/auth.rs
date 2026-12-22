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

use crate::tailscale;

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
    address: IpAddr,
    secret: Token,
    seen: Instant,
}

impl Device {
    fn status(&self) -> DeviceStatus {
        DeviceStatus { id: self.id, name: self.name }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeviceStatus {
    pub id: DeviceId,
    pub name: &'static str,
}

/// The one viewer's seat, and the browsers that paired since the host started. Each has a secret of
/// its own to come back with.
///
/// They are one value under one lock, so that a device cannot be forgotten between showing its
/// secret and sitting down. It exists only in memory. On disk, the agent could add itself.
#[derive(Default)]
pub struct Seat {
    last_id: DeviceId,
    devices: Vec<Device>,
    taken_by: Option<DeviceId>,
    /// The same device is back on a new connection, before we noticed that the old one is dead.
    wanted_back: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    Seated(DeviceId),
    /// Its own earlier connection has to go first. Ask again when the seat is free.
    Wait,
    /// Another device is watching.
    Busy,
    /// Never paired, forgotten, or away for too long.
    Unknown,
}

impl Seat {
    /// For a browser that has just redeemed the pairing token.
    pub fn pair(&mut self, user_agent: &str, from: IpAddr, now: Instant) -> Arrival {
        if self.is_taken() {
            return Arrival::Busy;
        }
        self.last_id += 1;
        let (id, name) = (self.last_id, device_name(user_agent));
        self.devices.push(Device { id, name, address: from, secret: Token::random(), seen: now });
        self.sit(id)
    }

    /// For a browser that has paired before. `from` is its address, if nobody on the way there can
    /// read what we send. Any other secret that arrives has been exposed, and becomes worthless.
    pub fn come_back(&mut self, presented: &str, from: Option<IpAddr>, now: Instant) -> Arrival {
        self.expire(now);
        let Some(device) = self.devices.iter_mut().find(|device| device.secret.is(presented)) else {
            return Arrival::Unknown;
        };
        if Some(device.address) != from {
            device.secret = Token::random();
            return Arrival::Unknown;
        }
        let id = device.id;
        match self.taken_by {
            None => self.sit(id),
            Some(sitting) if sitting == id => {
                self.wanted_back = true;
                Arrival::Wait
            }
            Some(_) => Arrival::Busy,
        }
    }

    fn sit(&mut self, id: DeviceId) -> Arrival {
        (self.taken_by, self.wanted_back) = (Some(id), false);
        Arrival::Seated(id)
    }

    pub fn stand_up(&mut self, now: Instant) {
        let taken_by = self.taken_by.take();
        self.devices
            .iter_mut()
            .filter(|device| Some(device.id) == taken_by)
            .for_each(|device| device.seen = now);
        self.wanted_back = false;
    }

    pub fn is_taken(&self) -> bool {
        self.taken_by.is_some()
    }

    pub fn is_wanted_back(&self) -> bool {
        self.wanted_back
    }

    /// What the device in the seat can come back with.
    pub fn secret(&self) -> Option<String> {
        self.sitting().map(|device| device.secret.0.clone())
    }

    pub fn watching(&self) -> Option<DeviceStatus> {
        self.sitting().map(Device::status)
    }

    fn sitting(&self) -> Option<&Device> {
        self.devices.iter().find(|device| Some(device.id) == self.taken_by)
    }

    pub fn forget(&mut self, id: DeviceId) {
        self.devices.retain(|device| device.id != id);
    }

    pub fn list(&mut self, now: Instant) -> Vec<DeviceStatus> {
        self.expire(now);
        self.devices.iter().map(Device::status).collect()
    }

    /// Counts from when a device left, so one that is watching stays.
    fn expire(&mut self, now: Instant) {
        let taken_by = self.taken_by;
        self.devices.retain(|device| {
            Some(device.id) == taken_by || now.saturating_duration_since(device.seen) < FORGET_AFTER
        });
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

    /// Whether nobody on the way can read what we and this viewer send: it is on this Mac, or
    /// Tailscale vouches for it.
    pub async fn is_safe_from(&self, viewer: IpAddr) -> bool {
        self.ip() == viewer || is_tailscale(viewer) && tailscale::connects(self.ip(), viewer).await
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

/// 100.64.0.0/10 and fd7a:115c:a1e0::/48, the ranges Tailscale assigns from. Others use the first one
/// too, so an address in it does not mean that anything is encrypted.
fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64,
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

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

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1));

    fn paired(seat: &mut Seat, user_agent: &str, now: Instant) -> (DeviceId, String) {
        let Arrival::Seated(id) = seat.pair(user_agent, HOME, now) else { panic!("the seat was taken") };
        (id, seat.secret().unwrap())
    }

    #[test]
    fn a_device_comes_back_with_its_own_secret_until_it_is_forgotten() {
        let (mut seat, now) = (Seat::default(), Instant::now());
        let (phone, secret) = paired(&mut seat, "Mozilla/5.0 (iPhone; ...", now);
        assert_eq!(seat.watching(), Some(DeviceStatus { id: phone, name: "iPhone" }));
        assert_eq!(seat.pair("another", HOME, now), Arrival::Busy);
        assert_eq!(seat.list(now).len(), 1, "who found the seat taken did not pair");
        seat.stand_up(now);
        let (other, other_secret) = paired(&mut seat, "<b>evil</b>", now);
        assert_ne!(secret, other_secret);
        assert_eq!(seat.watching().unwrap().name, "Unknown device");
        assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Busy);
        seat.stand_up(now);
        for wrong in ["", &secret[..42]] {
            assert_eq!(seat.come_back(wrong, Some(HOME), now), Arrival::Unknown);
        }
        assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Seated(phone));
        seat.stand_up(now);
        seat.forget(phone);
        assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Unknown);
        assert!(paired(&mut seat, "iPhone", now).0 > other, "ids are not reused");
    }

    #[test]
    fn a_device_forgotten_while_it_waits_for_the_seat_does_not_get_it() {
        let (mut seat, now) = (Seat::default(), Instant::now());
        let (phone, secret) = paired(&mut seat, "iPhone", now);
        assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Wait);
        assert!(seat.is_wanted_back());
        seat.forget(phone);
        seat.stand_up(now);
        assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Unknown);
        assert!(!seat.is_taken());
    }

    #[test]
    fn a_device_expires_everywhere_but_not_while_it_watches() {
        let (mut seat, start) = (Seat::default(), Instant::now());
        let (phone, secret) = paired(&mut seat, "iPhone", start);
        let left = start + FORGET_AFTER * 2;
        assert_eq!(seat.list(left).len(), 1, "it is watching");
        seat.stand_up(left);
        assert_eq!(seat.list(left + FORGET_AFTER / 2).len(), 1);
        assert_eq!(seat.come_back(&secret, Some(HOME), left + FORGET_AFTER / 2), Arrival::Seated(phone));
        seat.stand_up(left);
        assert!(seat.list(left + FORGET_AFTER).is_empty(), "it need not try to come back first");
        assert_eq!(seat.come_back(&secret, Some(HOME), left), Arrival::Unknown);
    }

    #[test]
    fn a_secret_that_was_exposed_is_worthless() {
        let (mut seat, now) = (Seat::default(), Instant::now());
        for from in [None, Some(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2)))] {
            let (_, secret) = paired(&mut seat, "iPhone", now);
            seat.stand_up(now);
            let (other, other_secret) = paired(&mut seat, "iPad", now);
            seat.stand_up(now);
            assert_eq!(seat.come_back(&secret, from, now), Arrival::Unknown);
            assert_eq!(seat.come_back(&secret, Some(HOME), now), Arrival::Unknown);
            assert_eq!(seat.come_back(&other_secret, Some(HOME), now), Arrival::Seated(other));
            seat.stand_up(now);
        }
    }

    #[tokio::test]
    async fn an_address_alone_is_never_safe() {
        for (listen, viewer, expected) in [
            ("127.0.0.1", "127.0.0.1", true),
            ("192.168.0.5", "192.168.0.5", true),
            ("192.168.0.5", "192.168.0.9", false),
            // In Tailscale's range, but not addresses that a tailscaled here would know.
            ("100.127.255.253", "100.127.255.254", false),
        ] {
            let authority = Authority::private(SocketAddr::new(listen.parse().unwrap(), 80)).unwrap();
            assert_eq!(authority.is_safe_from(viewer.parse().unwrap()).await, expected, "{listen} {viewer}");
        }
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
