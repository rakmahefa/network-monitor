//! Trafic par application, sans KDE.
//!
//! Le noyau expose pour chaque socket TCP les octets cumulés
//! (`bytes_received` / `bytes_sent`) par le protocole `NETLINK_SOCK_DIAG`,
//! celui que `ss` utilise. Aucun privilège n'est nécessaire : le noyau ne
//! renvoie que les sockets de l'utilisateur courant.
//!
//! Limites : TCP seulement — l'UDP n'a pas de compteur par socket, donc le
//! QUIC (une partie de la vidéo et du web) finit dans la ligne « Autre » — et
//! une connexion plus courte qu'un relevé ne laisse aucune trace.

use netlink_packet_core::{
    NetlinkHeader, NetlinkMessage, NetlinkPayload, NLM_F_DUMP, NLM_F_REQUEST,
};
use netlink_packet_sock_diag::{
    constants::*,
    inet::{nlas::Nla, ExtensionFlags, InetRequest, SocketId, StateFlags},
    SockDiagMessage,
};
use netlink_sys::{protocols::NETLINK_SOCK_DIAG, Socket, SocketAddr};
use std::collections::HashMap;

/// Octets cumulés d'un socket TCP, avec son inode (clé vers le PID).
pub struct SocketUse {
    pub inode: u32,
    pub rx: u64,
    pub tx: u64,
}

/// Tous les sockets TCP de l'utilisateur, IPv4 et IPv6, hors boucle locale.
pub fn sample() -> Vec<SocketUse> {
    let mut list = dump(AF_INET);
    list.extend(dump(AF_INET6));
    list
}

fn dump(family: u8) -> Vec<SocketUse> {
    let mut socket = match Socket::new(NETLINK_SOCK_DIAG) {
        Ok(socket) => socket,
        Err(_) => return Vec::new(),
    };
    if socket.bind_auto().is_err() || socket.connect(&SocketAddr::new(0, 0)).is_err() {
        return Vec::new();
    }

    let mut header = NetlinkHeader::default();
    header.flags = NLM_F_REQUEST | NLM_F_DUMP;
    let id = if family == AF_INET { SocketId::new_v4() } else { SocketId::new_v6() };
    let mut packet = NetlinkMessage::new(
        header,
        SockDiagMessage::InetRequest(InetRequest {
            family,
            protocol: IPPROTO_TCP,
            extensions: ExtensionFlags::INFO,
            states: StateFlags::all(),
            socket_id: id,
        })
        .into(),
    );
    packet.finalize();

    let mut buffer = vec![0; packet.buffer_len()];
    packet.serialize(&mut buffer[..]);
    if socket.send(&buffer[..], 0).is_err() {
        return Vec::new();
    }

    let mut list = Vec::new();
    let mut receive = vec![0; 65536];
    loop {
        let Ok(size) = socket.recv(&mut &mut receive[..], 0) else { break };
        let mut offset = 0;
        let mut done = false;
        while offset < size {
            let bytes = &receive[offset..size];
            let Ok(message) = <NetlinkMessage<SockDiagMessage>>::deserialize(bytes) else {
                break;
            };
            done = matches!(message.payload, NetlinkPayload::Done(_));
            if let NetlinkPayload::InnerMessage(SockDiagMessage::InetResponse(resp)) = message.payload {
                let id = &resp.header.socket_id;
                let local = id.source_address.is_loopback() && id.destination_address.is_loopback();
                let (mut rx, mut tx) = (0, 0);
                for nla in &resp.nlas {
                    if let Nla::TcpInfo(info) = nla {
                        rx = info.bytes_received;
                        tx = info.bytes_sent;
                    }
                }
                if !local && rx + tx > 0 {
                    list.push(SocketUse { inode: resp.header.inode, rx, tx });
                }
            }
            if done || message.header.length == 0 {
                break;
            }
            offset += message.header.length as usize;
        }
        if done {
            break;
        }
    }
    list
}

/// Application qui possède un socket.
pub struct Owner {
    pub pid: u32,
    pub name: String,
}

/// Date de démarrage d'un processus, en horloge depuis le démarrage du
/// noyau (champ 22 de `/proc/<pid>/stat`). Deux processus se comparent.
pub fn start_ticks(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = text.rsplit_once(')')?.1;
    // Après « (comm) » : état = champ 3, donc le champ 22 est le 20e jeton.
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// Nom de l'exécutable d'un PID, sans le suffixe « (deleted) ».
fn process_name(pid: u32) -> String {
    if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/exe")) {
        if let Some(name) = path.file_name() {
            let name = name.to_string_lossy();
            let name = name.strip_suffix(" (deleted)").unwrap_or(&name).to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "?".to_string())
}

/// Table inode de socket -> application qui le possède.
pub fn owners() -> HashMap<u32, Owner> {
    let mut map = HashMap::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return map };
    for entry in procs.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let mut name: Option<String> = None;
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else { continue };
            let text = link.to_string_lossy();
            let Some(inode) = text
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|inode| inode.parse::<u32>().ok())
            else {
                continue;
            };
            let label = name.get_or_insert_with(|| process_name(pid));
            map.insert(inode, Owner { pid, name: label.clone() });
        }
    }
    map
}
