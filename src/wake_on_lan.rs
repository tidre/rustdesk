//! Turning a computer on from afar. The magic packet that does it stays inside a network, so a
//! computer that is on in there sends it, asked through an ordinary tunnel login.

use crate::client::{handle_hash, Client, Data, Interface, LoginConfigHandler};
use async_trait::async_trait;
use base::{config::keys, message_proto::*};
use hbb_common::{
    bail,
    config::{Config, LocalConfig, PeerConfig},
    log,
    protobuf::Message as _,
    rendezvous_proto::ConnType,
    timeout, tokio, ResultType, Stream,
};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, RwLock},
};

/// What a computer tells in `platform_additions`, and what the controller keeps per peer.
const WAKE_MAC: &str = "wake-mac";
const WAKE_LAN: &str = "wake-lan";
/// A tunnel target that stands for "wake this MAC", as "RDP" stands for port 3389.
const HOST_PREFIX: &str = "WOL ";

/// What this computer tells whoever logs in: the network it is on, always, because it can wake a
/// neighbor, and the address that wakes it, blank while the permission is off.
pub async fn platform_additions() -> Map<String, Value> {
    let mut additions = Map::new();
    let allowed = Config::get_bool_option(keys::OPTION_ALLOW_WAKE_ON_LAN);
    if !allowed {
        additions.insert(WAKE_MAC.into(), json!(""));
    }
    // A gateway deaf to ARP holds this for seconds, which a login cannot wait for.
    let lookup = tokio::task::spawn_blocking(default_net::get_default_interface);
    let Ok(Ok(Ok(interface))) = timeout(1000, lookup).await else {
        log::warn!("Wake on LAN: cannot tell which network this is");
        return additions;
    };
    if let Some(lan) = lan_of(&interface) {
        additions.insert(WAKE_LAN.into(), json!(lan));
    }
    // Wi-Fi does not wake a computer that is off.
    if allowed && interface.if_type != default_net::interface::InterfaceType::Wireless80211 {
        if let Some(mac) = interface.mac_addr.as_ref().and_then(address) {
            additions.insert(WAKE_MAC.into(), json!(mac));
        }
    }
    additions
}

/// Keeps what the peer told. What it left out stays as it was: it could not tell this time.
pub fn remember(options: &mut HashMap<String, String>, platform_additions: &str) {
    let additions: Map<String, Value> =
        serde_json::from_str(platform_additions).unwrap_or_default();
    for key in [WAKE_MAC, WAKE_LAN] {
        match additions.get(key).and_then(Value::as_str) {
            Some("") => {
                options.remove(key);
            }
            Some(mac) if mac.parse::<wol::MacAddr>().is_ok() => {
                options.insert(key.to_owned(), mac.to_owned());
            }
            _ => {}
        }
    }
}

/// Turns a computer on. Ok means the magic packet went out in its network, not that it woke.
#[tokio::main(flavor = "current_thread")]
pub async fn wake(id: &str) -> ResultType<()> {
    let options = PeerConfig::load(id).options;
    let (Some(mac), lan) = (options.get(WAKE_MAC), options.get(WAKE_LAN)) else {
        bail!("Failed");
    };
    // Free to try, and all it takes when this computer shares the network.
    let sent = mac.parse().map_or(false, broadcast);
    let here = default_net::get_default_interface()
        .ok()
        .and_then(|interface| lan_of(&interface));
    if sent && lan.is_some() && here.as_ref() == lan {
        return Ok(());
    }
    let neighbors = PeerConfig::peers(None)
        .into_iter()
        // Only a saved password logs in with nobody at the other keyboard.
        .filter(|(peer, _, config)| peer != id && !config.password.is_empty())
        .filter(|(_, _, config)| lan.is_some() && config.options.get(WAKE_LAN) == lan);
    for (neighbor, _, _) in neighbors {
        match timeout(20_000, ask(&neighbor, mac)).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(err)) => log::warn!("Wake on LAN: {neighbor} did not help: {err}"),
            Err(_) => log::warn!("Wake on LAN: {neighbor} took too long"),
        }
    }
    bail!("wake-on-lan-no-neighbor-tip");
}

/// Logs in to a computer only to have it send the magic packet.
async fn ask(id: &str, mac: &str) -> ResultType<()> {
    let mut lc = LoginConfigHandler::default();
    let conn_type = ConnType::PORT_FORWARD;
    lc.initialize(id.to_owned(), conn_type, None, false, None, None, None, "");
    let asker = Asker(Arc::new(RwLock::new(lc)));
    let key = crate::get_key(false).await;
    let token = LocalConfig::get_option("access_token");
    let ((mut stream, _, pk, _kcp, _), _) =
        Client::start(id, &key, &token, conn_type, asker.clone()).await?;
    // Nobody is there to confirm an insecure connection, as a tunnel would ask.
    if !stream.is_secured() {
        bail!("The connection is not encrypted");
    }
    let mut trust = crate::trusted_devices::client::Session::new(
        &asker.0.read().unwrap(),
        true,
        pk.as_deref(),
    )?;
    asker.log_in(mac, &mut trust, &mut stream).await
}

#[derive(Clone)]
struct Asker(Arc<RwLock<LoginConfigHandler>>);

impl Asker {
    async fn log_in(
        &self,
        mac: &str,
        trust: &mut crate::trusted_devices::client::Session,
        stream: &mut Stream,
    ) -> ResultType<()> {
        self.0.write().unwrap().port_forward = (format!("{HOST_PREFIX}{mac}"), 0);
        while let Some(bytes) = stream.next().await {
            match Message::parse_from_bytes(&bytes?)?.union {
                Some(message::Union::Hash(hash)) => {
                    if !self.handle_hash("", hash, trust, stream).await {
                        bail!("Failed to log in");
                    }
                }
                Some(message::Union::LoginResponse(lr)) => match lr.union {
                    Some(login_response::Union::PeerInfo(_)) => return Ok(()),
                    Some(login_response::Union::Error(err)) => bail!(err),
                    _ => {}
                },
                _ => {}
            }
        }
        bail!("Reset by the peer");
    }
}

#[async_trait]
impl Interface for Asker {
    fn send(&self, _data: Data) {}
    fn msgbox(&self, _msgtype: &str, title: &str, text: &str, _link: &str) {
        log::warn!("Wake on LAN: {title}: {text}");
    }
    fn handle_login_error(&self, _err: &str) -> bool {
        false
    }
    fn handle_peer_info(&self, _pi: PeerInfo) {}
    fn set_multiple_windows_session(&self, _sessions: Vec<WindowsSession>) {}
    async fn handle_hash(
        &self,
        pass: &str,
        hash: Hash,
        trust: &mut crate::trusted_devices::client::Session,
        peer: &mut Stream,
    ) -> bool {
        handle_hash(self.0.clone(), pass, hash, self, trust, peer).await
    }
    async fn handle_login_from_ui(
        &self,
        _os_username: String,
        _os_password: String,
        _password: String,
        _remember: bool,
        _trust: &mut crate::trusted_devices::client::Session,
        _peer: &mut Stream,
    ) {
    }
    async fn handle_test_delay(&self, _t: TestDelay, _peer: &mut Stream) {}
    fn get_lch(&self) -> Arc<RwLock<LoginConfigHandler>> {
        self.0.clone()
    }
}

/// The neighbor to wake, when that is all a login asks.
pub fn requested(lr: &LoginRequest) -> Option<wol::MacAddr> {
    match lr.union.as_ref()? {
        login_request::Union::PortForward(pf) if pf.port == 0 => {
            pf.host.strip_prefix(HOST_PREFIX)?.parse().ok()
        }
        _ => None,
    }
}

/// Wakes the neighbor, and answers the login with how that went.
pub async fn answer(mac: wol::MacAddr) -> Message {
    log::info!("Wake on LAN: a peer asks to wake {:02x?}", mac.0);
    let mut res = LoginResponse::new();
    if tokio::task::spawn_blocking(move || broadcast(mac))
        .await
        .unwrap_or(false)
    {
        res.set_peer_info(PeerInfo::new());
    } else {
        res.set_error("Failed to send the magic packet".to_owned());
    }
    let mut msg = Message::new();
    msg.set_login_response(res);
    msg
}

/// Sends the magic packet out of every network card. False when none took it.
fn broadcast(mac: wol::MacAddr) -> bool {
    let mut sent = false;
    for interface in default_net::get_interfaces() {
        for ip in &interface.ipv4 {
            match wol::send_wol(mac, None, Some(IpAddr::V4(ip.addr))) {
                Ok(()) => sent |= !ip.addr.is_loopback(),
                // Expected from a card with nothing plugged in.
                Err(err) => log::trace!("Wake on LAN: cannot send from {}: {err}", ip.addr),
            }
        }
    }
    sent
}

/// Computers behind the same gateway hear each other's broadcasts, so its MAC names the network.
fn lan_of(interface: &default_net::Interface) -> Option<String> {
    address(&interface.gateway.as_ref()?.mac_addr)
}

fn address(mac: &default_net::interface::MacAddr) -> Option<String> {
    (mac.octets() != [0; 6]).then(|| mac.address())
}

/// Gets this computer ready to be turned on from the network, or takes that back.
#[cfg(windows)]
pub fn prepare(allowed: bool) {
    log::info!("Wake on LAN: allowed: {allowed}");
    if let Err(err) = prepare_windows(allowed) {
        log::error!("Wake on LAN: cannot change the Windows settings: {err}");
    }
}

#[cfg(windows)]
fn prepare_windows(allowed: bool) -> std::io::Result<()> {
    use winreg::{enums::*, RegKey};
    let control =
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey("SYSTEM\\CurrentControlSet\\Control")?;
    if allowed {
        // Fast startup turns the card off along with the computer.
        control
            .open_subkey_with_flags("Session Manager\\Power", KEY_SET_VALUE)?
            .set_value("HiberbootEnabled", &0u32)?;
    }
    prepare_cards(
        &control.open_subkey("Class\\{4d36e972-e325-11ce-bfc1-08002be10318}")?,
        allowed,
    )
}

/// The drivers read this when Windows starts. Restarting a card for it to count now would drop
/// every connection of this computer.
#[cfg(windows)]
fn prepare_cards(cards: &winreg::RegKey, allowed: bool) -> std::io::Result<()> {
    use winreg::enums::*;
    // From sleep, then from shutdown as each maker calls it: Intel up to 1 Gbps, where the I210 and
    // I211 come with it off, Intel 2.5 Gbps, Realtek, Killer and Atheros, JMicron, NVIDIA.
    const SWITCHES: [&str; 7] = [
        "*WakeOnMagicPacket",
        "EnablePME",
        "WakeOnMagicPacketFromS5",
        "S5WakeOnLan",
        "ShutdownWake",
        "WakeFromS5",
        "EthWOLFromPowerOff",
    ];
    const ETHERNET: u32 = 6; // IF_TYPE_ETHERNET_CSMACD, while Wi-Fi is 71
    const WAKE_DISABLED: u32 = 0x98; // NDIS_DEVICE_DISABLE_PM, _WAKE_UP and _WAKE_ON_MAGIC_PACKET
    for name in cards.enum_keys().flatten() {
        // The class also has a "Properties" that no one may open.
        let Ok(card) = cards.open_subkey_with_flags(&name, KEY_READ | KEY_SET_VALUE) else {
            continue;
        };
        if card.get_value("*IfType").ok() != Some(ETHERNET) {
            continue;
        }
        for key in SWITCHES {
            if card.get_raw_value(key).is_ok() {
                card.set_value(key, &if allowed { "1" } else { "0" })?;
            }
        }
        if let (true, Ok(flags)) = (allowed, card.get_value::<u32, _>("PnPCapabilities")) {
            card.set_value("PnPCapabilities", &(flags & !WAKE_DISABLED))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: &str = "00:0a:0b:0c:0d:0e";

    #[test]
    fn remembers_until_the_peer_takes_it_back() {
        let mut options = HashMap::new();
        let all = format!(r#"{{"is_installed":true,"wake-mac":"{MAC}","wake-lan":"{MAC}"}}"#);
        remember(&mut options, &all);
        assert_eq!(options.get(WAKE_MAC).unwrap(), MAC);
        assert_eq!(options.get(WAKE_LAN).unwrap(), MAC);
        // An older version, a lookup that failed and garbage change nothing.
        for silent in ["", "{}", r#"{"wake-mac":"WOL","wake-lan":1}"#] {
            remember(&mut options, silent);
            assert_eq!(options.len(), 2);
        }
        remember(&mut options, r#"{"wake-mac":""}"#);
        assert_eq!(options.get(WAKE_MAC), None);
        assert_eq!(options.get(WAKE_LAN).unwrap(), MAC);
    }

    #[test]
    fn only_a_wake_target_is_a_request() {
        let login = |host: &str, port| {
            let mut lr = LoginRequest::new();
            lr.set_port_forward(PortForward {
                host: host.to_owned(),
                port,
                ..Default::default()
            });
            requested(&lr)
        };
        assert_eq!(login(&format!("WOL {MAC}"), 0), MAC.parse().ok());
        assert_eq!(login(&format!("WOL {MAC}"), 80), None);
        assert_eq!(login("WOL 192.168.0.1", 0), None);
        assert_eq!(login("RDP", 0), None);
        assert_eq!(login(MAC, 0), None);
        assert_eq!(requested(&LoginRequest::new()), None);
    }

    #[cfg(windows)]
    #[test]
    fn prepares_only_what_an_ethernet_card_already_has() {
        use winreg::{enums::*, RegKey};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!("Software\\wake-on-lan-test-{}", std::process::id());
        let (cards, _) = user.create_subkey(&path).unwrap();
        let card = |name: &str, if_type: u32| {
            let (card, _) = cards.create_subkey(name).unwrap();
            card.set_value("*IfType", &if_type).unwrap();
            card.set_value("*WakeOnMagicPacket", &"0").unwrap();
            card.set_value("PnPCapabilities", &0x118u32).unwrap();
            card
        };
        let (ethernet, wifi) = (card("0000", 6), card("0001", 71));
        ethernet.set_value("EnablePME", &"0").unwrap();
        let read = |card: &RegKey, key| card.get_value::<String, _>(key).ok();

        prepare_cards(&cards, true).unwrap();
        assert_eq!(read(&ethernet, "*WakeOnMagicPacket").as_deref(), Some("1"));
        assert_eq!(read(&ethernet, "EnablePME").as_deref(), Some("1"));
        assert_eq!(read(&ethernet, "S5WakeOnLan"), None);
        assert_eq!(
            ethernet.get_value::<u32, _>("PnPCapabilities").unwrap(),
            0x100
        );
        assert_eq!(read(&wifi, "*WakeOnMagicPacket").as_deref(), Some("0"));
        assert_eq!(wifi.get_value::<u32, _>("PnPCapabilities").unwrap(), 0x118);

        prepare_cards(&cards, false).unwrap();
        assert_eq!(read(&ethernet, "*WakeOnMagicPacket").as_deref(), Some("0"));
        assert_eq!(read(&ethernet, "EnablePME").as_deref(), Some("0"));
        user.delete_subkey_all(&path).unwrap();
    }
}
