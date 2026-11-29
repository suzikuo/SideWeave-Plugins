use crate::models::{AdapterKind, NetworkInterfaceInfo};
use std::net::Ipv4Addr;

#[derive(Debug, Clone)]
pub struct RawAdapterInfo {
    pub name: String,
    pub description: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub has_gateway: bool,
    pub if_type: u32,
    pub metric: u32,
}

pub fn is_valid_usable_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_link_local() && !ip.is_multicast()
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

fn is_benchmark_or_proxy_fake_ip(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub fn classify_and_score_adapter(raw: &RawAdapterInfo) -> Option<NetworkInterfaceInfo> {
    if !is_valid_usable_ipv4(raw.ip) {
        return None;
    }
    let combined = format!(
        "{} {}",
        raw.name.to_ascii_lowercase(),
        raw.description.to_ascii_lowercase()
    );
    let virtual_keywords = [
        "wintun",
        "sing-box",
        "singbox",
        "mihomo",
        "clash",
        "v2ray",
        "nekoray",
        "flclash",
        "tap-windows",
        "tap-",
        "openvpn",
        "wireguard",
        "vethernet",
        "hyper-v",
        "wsl",
        "docker",
        "vmware",
        "virtualbox",
        "vbox",
        "npcap",
        "teredo",
        "isatap",
        "radmin",
        "hamachi",
        "loopback",
        "meta",
    ];
    let mesh_keywords = ["tailscale", "zerotier", "headscale", "easytier"];
    let hotspot_keywords = [
        "wi-fi direct",
        "local area connection*",
        "本地连接*",
        "hosted network",
    ];

    let is_mesh = contains_any(&combined, &mesh_keywords) || is_cgnat(raw.ip);
    let is_virtual = !is_mesh
        && (contains_any(&combined, &virtual_keywords)
            || raw.if_type == 131
            || raw.if_type == 53
            || is_benchmark_or_proxy_fake_ip(raw.ip));
    let is_hotspot = !is_virtual
        && !is_mesh
        && (contains_any(&combined, &hotspot_keywords)
            || raw.ip == Ipv4Addr::new(192, 168, 137, 1));

    let kind = if is_virtual {
        AdapterKind::Virtual
    } else if is_mesh {
        AdapterKind::MeshVpn
    } else if is_hotspot {
        AdapterKind::Hotspot
    } else if raw.if_type == 6 {
        AdapterKind::Ethernet
    } else if raw.if_type == 71 {
        AdapterKind::Wifi
    } else {
        AdapterKind::Other
    };

    let mut score = match kind {
        AdapterKind::Ethernet => 110,
        AdapterKind::Wifi => 100,
        AdapterKind::Other => 60,
        AdapterKind::Hotspot => 40,
        AdapterKind::MeshVpn => 20,
        AdapterKind::Virtual => -100,
    };

    if kind != AdapterKind::Virtual {
        if raw.has_gateway {
            score += 50;
        }
        let octets = raw.ip.octets();
        if octets[0] == 192 && octets[1] == 168 {
            score += 30;
        } else if octets[0] == 10 {
            score += 20;
        } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
            score += 10;
        }
    }

    Some(NetworkInterfaceInfo {
        name: raw.name.clone(),
        description: raw.description.clone(),
        ip: raw.ip.to_string(),
        prefix_len: raw.prefix_len,
        has_gateway: raw.has_gateway,
        kind,
        score,
        recommended: false,
    })
}

pub fn sort_and_mark_interfaces(raw_list: Vec<RawAdapterInfo>) -> Vec<NetworkInterfaceInfo> {
    let mut items: Vec<(NetworkInterfaceInfo, u32)> = raw_list
        .into_iter()
        .filter_map(|raw| {
            let metric = raw.metric;
            classify_and_score_adapter(&raw).map(|info| (info, metric))
        })
        .collect();

    items.sort_by(|(left, left_metric), (right, right_metric)| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left_metric.cmp(right_metric))
            .then_with(|| left.ip.cmp(&right.ip))
    });

    let mut seen_ips = std::collections::HashSet::new();
    let mut deduped = Vec::with_capacity(items.len());
    for (info, _) in items {
        if seen_ips.insert(info.ip.clone()) {
            deduped.push(info);
        }
    }

    let is_single = deduped.len() == 1;
    if let Some(first) = deduped.first_mut() {
        if first.score > 0 || is_single {
            first.recommended = true;
        }
    }
    deduped
}

pub fn select_lan_ip(interfaces: &[NetworkInterfaceInfo], preferred: &str) -> Option<String> {
    let preferred = preferred.trim();
    if !preferred.is_empty() {
        if let Some(found) = interfaces.iter().find(|iface| iface.ip == preferred) {
            return Some(found.ip.clone());
        }
    }
    interfaces
        .iter()
        .find(|iface| iface.recommended)
        .or_else(|| interfaces.first())
        .map(|iface| iface.ip.clone())
}

pub fn list_network_interfaces() -> Vec<NetworkInterfaceInfo> {
    #[cfg(windows)]
    {
        enumerate_windows_adapters()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn enumerate_windows_adapters() -> Vec<NetworkInterfaceInfo> {
    use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_INCLUDE_PREFIX;
    let mut buf_len: u32 = 32 * 1024;
    let mut buffer: Vec<u8> = vec![0; buf_len as usize];

    let mut status = unsafe {
        GetAdaptersAddresses(
            AF_INET as u32,
            flags,
            std::ptr::null(),
            buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
            &mut buf_len,
        )
    };
    if status == ERROR_BUFFER_OVERFLOW {
        buffer.resize(buf_len as usize, 0);
        status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut buf_len,
            )
        };
    }
    if status != 0 {
        return Vec::new();
    }

    let mut raw_list = Vec::new();
    let mut ptr = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !ptr.is_null() {
        let adapter = unsafe { &*ptr };
        if adapter.OperStatus == IfOperStatusUp {
            let name = unsafe { pwstr_to_string(adapter.FriendlyName) };
            let description = unsafe { pwstr_to_string(adapter.Description) };

            let mut has_gateway = false;
            let mut gw = adapter.FirstGatewayAddress;
            while !gw.is_null() {
                let gw_ref = unsafe { &*gw };
                if !gw_ref.Address.lpSockaddr.is_null()
                    && gw_ref.Address.iSockaddrLength as usize >= std::mem::size_of::<SOCKADDR_IN>()
                {
                    let sockaddr = unsafe { &*(gw_ref.Address.lpSockaddr as *const SOCKADDR_IN) };
                    if sockaddr.sin_family == AF_INET {
                        let gw_ip = decode_sockaddr_ipv4(sockaddr);
                        if !gw_ip.is_unspecified() {
                            has_gateway = true;
                            break;
                        }
                    }
                }
                gw = gw_ref.Next;
            }

            let mut unicast = adapter.FirstUnicastAddress;
            while !unicast.is_null() {
                let uni_ref = unsafe { &*unicast };
                if !uni_ref.Address.lpSockaddr.is_null()
                    && uni_ref.Address.iSockaddrLength as usize >= std::mem::size_of::<SOCKADDR_IN>()
                {
                    let sockaddr = unsafe { &*(uni_ref.Address.lpSockaddr as *const SOCKADDR_IN) };
                    if sockaddr.sin_family == AF_INET {
                        let ip = decode_sockaddr_ipv4(sockaddr);
                        raw_list.push(RawAdapterInfo {
                            name: name.clone(),
                            description: description.clone(),
                            ip,
                            prefix_len: uni_ref.OnLinkPrefixLength,
                            has_gateway,
                            if_type: adapter.IfType,
                            metric: adapter.Ipv4Metric,
                        });
                    }
                }
                unicast = uni_ref.Next;
            }
        }
        ptr = adapter.Next;
    }

    sort_and_mark_interfaces(raw_list)
}

#[cfg(windows)]
fn decode_sockaddr_ipv4(sockaddr: &windows_sys::Win32::Networking::WinSock::SOCKADDR_IN) -> Ipv4Addr {
    let raw = unsafe { sockaddr.sin_addr.S_un.S_addr };
    Ipv4Addr::from(raw.to_ne_bytes())
}

#[cfg(windows)]
unsafe fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 && len < 512 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}
