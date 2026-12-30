//! Lettura dello stato di Tailscale: chi sono, quali miei PC esistono, chi mi chiama.

use serde::Deserialize;
use std::{collections::HashMap, net::IpAddr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Identificativo stabile assegnato da Tailscale, non cambia rinominando il PC.
    pub id: String,
    pub name: String,
    pub ip: IpAddr,
    pub online: bool,
    pub windows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub me: Device,
    /// Solo dispositivi del mio stesso account.
    pub mine: Vec<Device>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    NotInstalled,
    NotConnected,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawStatus {
    #[serde(default)]
    backend_state: String,
    #[serde(rename = "Self")]
    me: Option<RawNode>,
    #[serde(default)]
    peer: Option<HashMap<String, RawNode>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawNode {
    #[serde(rename = "ID", default)]
    id: String,
    #[serde(default)]
    host_name: String,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(rename = "UserID", default)]
    user_id: i64,
    #[serde(rename = "TailscaleIPs", default)]
    ips: Option<Vec<IpAddr>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    online: bool,
}

impl RawNode {
    fn device(&self) -> Option<Device> {
        let ips = self.ips.as_deref()?;
        let ip = *ips.iter().find(|i| i.is_ipv4()).or(ips.first())?;
        if self.id.is_empty() {
            return None;
        }
        let short = self.dns_name.split('.').next().unwrap_or_default();
        Some(Device {
            id: self.id.clone(),
            name: if short.is_empty() { self.host_name.clone() } else { short.into() },
            ip,
            online: self.online,
            windows: self.os == "windows",
        })
    }
}

pub fn parse(json: &[u8]) -> Result<Network, Problem> {
    let raw: RawStatus = serde_json::from_slice(json).map_err(|_| Problem::NotConnected)?;
    let me = raw.me.filter(|_| raw.backend_state == "Running").ok_or(Problem::NotConnected)?;
    let device = me.device().ok_or(Problem::NotConnected)?;
    // I dispositivi con tag appartengono alla rete e non a una persona: esclusi.
    let personal = |n: &RawNode| n.tags.as_ref().is_none_or(|t| t.is_empty());
    let mut mine: Vec<_> = raw
        .peer
        .unwrap_or_default()
        .values()
        .filter(|n| personal(&me) && personal(n) && me.user_id != 0 && n.user_id == me.user_id)
        .filter_map(RawNode::device)
        .collect();
    mine.sort_by(|a, b| (!a.online, &a.name, &a.id).cmp(&(!b.online, &b.name, &b.id)));
    Ok(Network { me: device, mine })
}

impl Network {
    pub fn by_ip(&self, ip: IpAddr) -> Option<&Device> {
        self.mine.iter().find(|d| d.ip == ip)
    }

    /// Questo PC e gli altri PC Windows dello stesso account, per chi non può leggere Tailscale da sé.
    pub fn pcs_json(&self) -> String {
        let pc = |d: &Device, online| serde_json::json!({ "id": d.id, "name": d.name, "ip": d.ip, "online": online });
        let others = self.mine.iter().filter(|d| d.windows).map(|d| pc(d, d.online));
        serde_json::Value::from_iter([pc(&self.me, true)].into_iter().chain(others)).to_string()
    }
}

#[cfg(feature = "dev")]
pub fn read() -> Result<Network, Problem> {
    let path = std::env::var("PIRI_STATUS_FILE").map_err(|_| Problem::NotInstalled)?;
    parse(&std::fs::read(path).map_err(|_| Problem::NotInstalled)?)
}

#[cfg(not(feature = "dev"))]
pub fn read() -> Result<Network, Problem> {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    let program = std::path::Path::new(
        &std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()),
    )
    .join(r"Tailscale\tailscale.exe");
    #[cfg(not(windows))]
    let program = "tailscale";

    let mut cmd = Command::new(program);
    cmd.args(["status", "--json"]).stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    parse(&cmd.output().map_err(|_| Problem::NotInstalled)?.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = r#"{
      "BackendState": "Running",
      "Self": {"ID":"n1","HostName":"CASA","DNSName":"casa.tail1.ts.net.","OS":"windows","UserID":7,"TailscaleIPs":["100.64.0.1","fd7a::1"],"Online":true},
      "Peer": {
        "a": {"ID":"n2","HostName":"x","DNSName":"ufficio.tail1.ts.net.","OS":"windows","UserID":7,"TailscaleIPs":["100.64.0.2"],"Online":false},
        "b": {"ID":"n3","HostName":"PORTATILE","DNSName":"","OS":"windows","UserID":7,"TailscaleIPs":["fd7a::3","100.64.0.3"],"Online":true},
        "c": {"ID":"n4","HostName":"altrui","DNSName":"","OS":"windows","UserID":8,"TailscaleIPs":["100.64.0.4"],"Online":true},
        "d": {"ID":"n5","HostName":"server","DNSName":"","OS":"linux","UserID":7,"Tags":["tag:srv"],"TailscaleIPs":["100.64.0.5"],"Online":true},
        "e": {"ID":"n6","HostName":"senza-ip","OS":"windows","UserID":7,"TailscaleIPs":null,"Online":true}
      }}"#;

    #[test]
    fn only_devices_of_the_same_account_are_listed() {
        let net = parse(STATUS.as_bytes()).unwrap();
        assert_eq!(net.me.name, "casa");
        let names: Vec<_> = net.mine.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["PORTATILE", "ufficio"]);
        assert_eq!(net.by_ip("100.64.0.3".parse().unwrap()).unwrap().id, "n3");
        assert!(net.by_ip("100.64.0.4".parse().unwrap()).is_none(), "altro account");
        assert!(net.by_ip("100.64.0.5".parse().unwrap()).is_none(), "dispositivo con tag");
    }

    #[test]
    fn phones_get_only_the_pcs_of_the_same_account() {
        let json = parse(STATUS.as_bytes()).unwrap().pcs_json();
        let list: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        let brief: Vec<_> = list.iter().map(|d| (d["name"].as_str().unwrap(), d["online"].as_bool().unwrap())).collect();
        assert_eq!(brief, [("casa", true), ("PORTATILE", true), ("ufficio", false)]);
        assert_eq!(list[0]["ip"], "100.64.0.1");
    }

    #[test]
    fn stopped_or_broken_status_is_not_connected() {
        let stopped = STATUS.replace("Running", "Stopped");
        assert_eq!(parse(stopped.as_bytes()), Err(Problem::NotConnected));
        assert_eq!(parse(b""), Err(Problem::NotConnected));
        assert_eq!(parse(br#"{"BackendState":"NeedsLogin","Peer":null}"#), Err(Problem::NotConnected));
    }
}
