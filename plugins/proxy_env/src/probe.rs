use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(2500);
const LOCAL_SCAN_TIMEOUT: Duration = Duration::from_millis(160);
const SOCKS_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(400);

const ALLOWED_SCHEMES: [&str; 6] = ["http", "https", "socks5", "socks5h", "socks4", "socks4a"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProxy {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub normalized: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyEndpointTestResult {
    pub field: String,
    pub url: String,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedLocalProxy {
    pub port: u16,
    pub label: String,
    pub protocol: String,
    pub url: String,
    pub latency_ms: u64,
}

pub fn validate_no_proxy(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err("NO_PROXY 不能包含换行或控制字符".into());
    }
    Ok(trimmed.to_string())
}

pub fn validate_proxy_url(raw: &str) -> Result<Option<ParsedProxy>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("代理地址不能包含空格或换行符".into());
    }

    let (scheme_raw, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "缺少协议头，例如 http://127.0.0.1:7897 或 socks5://127.0.0.1:10808".to_string())?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if !ALLOWED_SCHEMES.contains(&scheme.as_str()) {
        return Err(format!(
            "不支持的代理协议「{scheme_raw}」，请使用 http / https / socks5 / socks5h"
        ));
    }

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    if host_port.is_empty() {
        return Err("代理主机地址不能为空".into());
    }

    let (host, port_opt) = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (ipv6, tail) = after_bracket
            .split_once(']')
            .ok_or_else(|| "IPv6 地址缺少右括号 ]".to_string())?;
        if ipv6.is_empty() {
            return Err("IPv6 主机地址不能为空".into());
        }
        let port = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(parse_port(port_str)?)
        } else {
            return Err("代理地址端口格式无效".into());
        };
        (format!("[{ipv6}]"), port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        if h.is_empty() {
            return Err("代理主机地址不能为空".into());
        }
        (h.to_string(), Some(parse_port(p)?))
    } else {
        (host_port.to_string(), None)
    };

    let port = port_opt.unwrap_or(match scheme.as_str() {
        "https" => 443,
        "socks5" | "socks5h" | "socks4" | "socks4a" => 1080,
        _ => 80,
    });

    Ok(Some(ParsedProxy {
        scheme,
        host,
        port,
        normalized: trimmed.to_string(),
    }))
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("无效端口号：{raw}（需在 1-65535 之间）"))?;
    if port == 0 {
        return Err("端口号不能为 0（需在 1-65535 之间）".into());
    }
    Ok(port)
}

fn probe_socks5_handshake(stream: &mut TcpStream) -> bool {
    let _ = stream.set_read_timeout(Some(SOCKS_HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKS_HANDSHAKE_TIMEOUT));
    if stream.write_all(&[0x05, 0x01, 0x00]).is_err() {
        return false;
    }
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).is_ok() && reply[0] == 0x05
}

pub fn test_proxy_endpoint(field: &str, raw_url: &str) -> ProxyEndpointTestResult {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return ProxyEndpointTestResult {
            field: field.to_string(),
            url: String::new(),
            ok: true,
            latency_ms: None,
            message: "未配置（跳过）".into(),
        };
    }

    let parsed = match validate_proxy_url(trimmed) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return ProxyEndpointTestResult {
                field: field.to_string(),
                url: String::new(),
                ok: true,
                latency_ms: None,
                message: "未配置（跳过）".into(),
            }
        }
        Err(error) => {
            return ProxyEndpointTestResult {
                field: field.to_string(),
                url: trimmed.to_string(),
                ok: false,
                latency_ms: None,
                message: error,
            }
        }
    };

    let addr_text = format!("{}:{}", parsed.host, parsed.port);
    let socket_addr = match addr_text.to_socket_addrs().ok().and_then(|mut it| it.next()) {
        Some(addr) => addr,
        None => {
            return ProxyEndpointTestResult {
                field: field.to_string(),
                url: parsed.normalized,
                ok: false,
                latency_ms: None,
                message: format!("无法解析主机 {addr_text}"),
            }
        }
    };

    let started = Instant::now();
    match TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT) {
        Ok(mut stream) => {
            let latency = started.elapsed().as_millis() as u64;
            let detail = if parsed.scheme == "socks5" || parsed.scheme == "socks5h" {
                if probe_socks5_handshake(&mut stream) {
                    format!("SOCKS5 握手成功（{latency} ms）")
                } else {
                    format!("端口可达（{latency} ms，非免密 SOCKS5 或混合端口）")
                }
            } else {
                format!("代理端口可达（{latency} ms）")
            };
            ProxyEndpointTestResult {
                field: field.to_string(),
                url: parsed.normalized,
                ok: true,
                latency_ms: Some(latency),
                message: detail,
            }
        }
        Err(error) => {
            let reason = match error.kind() {
                std::io::ErrorKind::TimedOut => "连接超时",
                std::io::ErrorKind::ConnectionRefused => "连接被拒绝（代理未启动或端口不对）",
                _ => "无法连接",
            };
            ProxyEndpointTestResult {
                field: field.to_string(),
                url: parsed.normalized,
                ok: false,
                latency_ms: None,
                message: format!("{addr_text} {reason}"),
            }
        }
    }
}

struct PortCandidate {
    port: u16,
    label: &'static str,
    default_proto: &'static str,
}

const COMMON_PROXY_PORTS: &[PortCandidate] = &[
    PortCandidate { port: 7897, label: "Clash Verge / Mihomo", default_proto: "http" },
    PortCandidate { port: 7890, label: "Clash 混合端口", default_proto: "http" },
    PortCandidate { port: 7891, label: "Clash SOCKS5", default_proto: "socks5" },
    PortCandidate { port: 10809, label: "v2rayN HTTP", default_proto: "http" },
    PortCandidate { port: 10808, label: "v2rayN SOCKS5 / 混合", default_proto: "socks5" },
    PortCandidate { port: 1080, label: "通用 SOCKS5", default_proto: "socks5" },
    PortCandidate { port: 2080, label: "Sing-box / Nekoray", default_proto: "http" },
    PortCandidate { port: 20171, label: "v2rayA HTTP", default_proto: "http" },
    PortCandidate { port: 8080, label: "通用 HTTP 代理", default_proto: "http" },
    PortCandidate { port: 8888, label: "Fiddler / Charles", default_proto: "http" },
];

pub fn scan_local_proxy_ports() -> Vec<DetectedLocalProxy> {
    let handles: Vec<_> = COMMON_PROXY_PORTS
        .iter()
        .map(|candidate| {
            let port = candidate.port;
            let label = candidate.label;
            let default_proto = candidate.default_proto;
            thread::spawn(move || {
                let addr: SocketAddr = ([127, 0, 0, 1], port).into();
                let started = Instant::now();
                let Ok(mut stream) = TcpStream::connect_timeout(&addr, LOCAL_SCAN_TIMEOUT) else {
                    return None;
                };
                let latency_ms = started.elapsed().as_millis() as u64;
                let proto = if default_proto == "socks5" && probe_socks5_handshake(&mut stream) {
                    "socks5"
                } else {
                    default_proto
                };
                Some(DetectedLocalProxy {
                    port,
                    label: label.to_string(),
                    protocol: proto.to_string(),
                    url: format!("{proto}://127.0.0.1:{port}"),
                    latency_ms,
                })
            })
        })
        .collect();

    let mut found = Vec::new();
    for handle in handles {
        if let Ok(Some(item)) = handle.join() {
            found.push(item);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_standard_proxy_urls() {
        let http = validate_proxy_url("http://127.0.0.1:7897").unwrap().unwrap();
        assert_eq!(http.scheme, "http");
        assert_eq!(http.host, "127.0.0.1");
        assert_eq!(http.port, 7897);

        let socks = validate_proxy_url("socks5h://user:pass@127.0.0.1:10808")
            .unwrap()
            .unwrap();
        assert_eq!(socks.scheme, "socks5h");
        assert_eq!(socks.host, "127.0.0.1");
        assert_eq!(socks.port, 10808);

        let ipv6 = validate_proxy_url("http://[::1]:7890").unwrap().unwrap();
        assert_eq!(ipv6.host, "[::1]");
        assert_eq!(ipv6.port, 7890);

        assert!(validate_proxy_url("").unwrap().is_none());
    }

    #[test]
    fn reject_invalid_proxy_urls() {
        assert!(validate_proxy_url("127.0.0.1:7897").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:0").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:7897\nset X=1").is_err());
    }
}
