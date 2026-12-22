//! Whether Tailscale encrypts what goes between this Mac and a viewer.
//!
//! An address cannot tell: carriers and other VPNs use 100.64.0.0/10 too. The local tailscaled knows.
//! Without its word, or without its command line tool, the answer is no. It names the node at the other
//! end of a connection. Whether the browser is on that node, or behind a proxy there, nobody can tell.

use std::net::IpAddr;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(2);

/// Whether `ours` is this Mac's address in a tailnet, and `peer` another device's in the same one.
pub async fn connects(ours: IpAddr, peer: IpAddr) -> bool {
    let (peer_text, about_us) = (peer.to_string(), ["status", "--json", "--peers=false"]);
    let about_them = ["whois", "--json", &peer_text];
    let (status, whois) = tokio::join!(ask(&about_us), ask(&about_them));
    status.zip(whois).is_some_and(|(status, whois)| vouches(&status, &whois, ours, peer))
}

async fn ask(args: &[&str]) -> Option<Value> {
    let mut tailscale = Command::new("tailscale");
    tailscale.args(args).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let output = timeout(PATIENCE, tailscale.output()).await.ok()?.ok()?;
    output.status.success().then(|| serde_json::from_slice(&output.stdout).ok())?
}

fn vouches(status: &Value, whois: &Value, ours: IpAddr, peer: IpAddr) -> bool {
    let lists = |list: &Value, wanted: IpAddr| {
        list.as_array().is_some_and(|addresses| {
            addresses.iter().filter_map(Value::as_str).any(|address| {
                // Self has plain addresses, a node has them as networks of one.
                let address = address.strip_suffix("/32").or(address.strip_suffix("/128")).unwrap_or(address);
                address.parse() == Ok(wanted)
            })
        })
    };
    let own = &status["Self"]["TailscaleIPs"];
    status["BackendState"] == "Running"
        // Without a network interface of its own, tailscaled forwards connections from this Mac.
        && status["TUN"] == true
        && lists(own, ours)
        && lists(&whois["Node"]["Addresses"], peer)
        && !lists(own, peer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tailscale_must_know_both_ends() {
        let status = json!({ "BackendState": "Running", "TUN": true,
            "Self": { "TailscaleIPs": ["100.101.102.103", "fd7a:115c:a1e0::1"] } });
        let whois = json!({ "Node": { "Addresses": ["100.101.102.104/32", "fd7a:115c:a1e0::2/128"] } });
        let check = |status: &Value, whois: &Value, ours: &str, peer: &str| {
            vouches(status, whois, ours.parse().unwrap(), peer.parse().unwrap())
        };
        let (ours, peer) = ("100.101.102.103", "100.101.102.104");
        assert!(check(&status, &whois, ours, peer));
        assert!(check(&status, &whois, "fd7a:115c:a1e0::1", "fd7a:115c:a1e0::2"));
        assert!(!check(&status, &whois, "100.101.102.99", peer), "the address is another network's");
        assert!(!check(&status, &whois, ours, "100.101.102.99"), "the peer is not that node");
        assert!(!check(&status, &json!({}), ours, peer));
        let own = json!({ "Node": { "Addresses": ["100.101.102.103/32"] } });
        assert!(!check(&status, &own, ours, ours), "a browser on this Mac");
        // A node may route a whole network. That is not its own address.
        let routes = json!({ "Node": { "Addresses": ["100.101.102.0/24"], "AllowedIPs": ["0.0.0.0/0"] } });
        assert!(!check(&status, &routes, ours, "100.101.102.0"));
        for (field, value) in [("BackendState", json!("Stopped")), ("TUN", json!(false))] {
            let mut changed = status.clone();
            changed[field] = value;
            assert!(!check(&changed, &whois, ours, peer), "{field}");
        }
    }
}
