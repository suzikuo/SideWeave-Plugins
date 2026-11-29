use crate::models::ServerConfig;
use crate::storage;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::{Datelike, Duration, Timelike, Utc};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;

#[derive(Clone)]
pub struct TlsBundle {
    pub acceptor: TlsAcceptor,
    pub ca_cert_pem: String,
    pub ca_cert_path: PathBuf,
    pub using_custom: bool,
    pub san_ips: Vec<String>,
    pub fingerprint_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LeafMeta {
    san_ips: Vec<String>,
    not_after_unix: i64,
}

pub fn ensure_tls_bundle(
    cfg: &ServerConfig,
    detected_ips: &[String],
    force_regen_ca: bool,
) -> Result<TlsBundle, String> {
    let custom_cert = cfg.tls_cert_path.trim();
    let custom_key = cfg.tls_key_path.trim();
    if !custom_cert.is_empty() || !custom_key.is_empty() {
        if custom_cert.is_empty() || custom_key.is_empty() {
            return Err("使用自定义 HTTPS 证书时，必须同时提供证书和私钥 PEM 文件路径".into());
        }
        return load_custom_bundle(Path::new(custom_cert), Path::new(custom_key));
    }

    ensure_self_signed_bundle(detected_ips, force_regen_ca)
}

fn load_custom_bundle(cert_path: &Path, key_path: &Path) -> Result<TlsBundle, String> {
    let cert_pem = fs::read_to_string(cert_path)
        .map_err(|e| format!("读取自定义证书失败 ({}): {e}", cert_path.display()))?;
    let key_pem = fs::read_to_string(key_path)
        .map_err(|e| format!("读取自定义私钥失败 ({}): {e}", key_path.display()))?;

    let certs = parse_pem_blocks(&cert_pem, &["CERTIFICATE"])?;
    if certs.is_empty() {
        return Err("自定义证书文件中未找到 CERTIFICATE PEM 块".into());
    }
    let key = parse_private_key_pem(&key_pem)?;
    let fingerprint = sha256_fingerprint(&certs[0]);
    let cert_chain: Vec<CertificateDer<'static>> =
        certs.into_iter().map(CertificateDer::from).collect();

    let acceptor = build_acceptor(cert_chain, key)?;
    Ok(TlsBundle {
        acceptor,
        ca_cert_pem: cert_pem,
        ca_cert_path: cert_path.to_path_buf(),
        using_custom: true,
        san_ips: Vec::new(),
        fingerprint_sha256: fingerprint,
    })
}

fn ensure_self_signed_bundle(
    detected_ips: &[String],
    force_regen_ca: bool,
) -> Result<TlsBundle, String> {
    let dir = storage::tls_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建证书目录失败: {e}"))?;

    let ca_crt_path = dir.join("ca.crt");
    let ca_key_path = dir.join("ca.key");
    let srv_crt_path = dir.join("server.crt");
    let srv_key_path = dir.join("server.key");
    let srv_meta_path = dir.join("server.meta.json");

    let rng = SystemRandom::new();

    // 1. Load or create Root CA
    let (ca_cert_der, ca_cert_pem, ca_key_der, ca_regenerated) =
        if !force_regen_ca && ca_crt_path.is_file() && ca_key_path.is_file() {
            match (
                fs::read_to_string(&ca_crt_path),
                fs::read_to_string(&ca_key_path),
            ) {
                (Ok(crt_pem), Ok(key_pem)) => {
                    let certs = parse_pem_blocks(&crt_pem, &["CERTIFICATE"]).unwrap_or_default();
                    let keys = parse_pem_blocks(&key_pem, &["PRIVATE KEY"]).unwrap_or_default();
                    if let (Some(c), Some(k)) = (certs.into_iter().next(), keys.into_iter().next())
                    {
                        if EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &k, &rng)
                            .is_ok()
                        {
                            (c, crt_pem, k, false)
                        } else {
                            let (c, p, k) = generate_and_save_ca(&ca_crt_path, &ca_key_path, &rng)?;
                            (c, p, k, true)
                        }
                    } else {
                        let (c, p, k) = generate_and_save_ca(&ca_crt_path, &ca_key_path, &rng)?;
                        (c, p, k, true)
                    }
                }
                _ => {
                    let (c, p, k) = generate_and_save_ca(&ca_crt_path, &ca_key_path, &rng)?;
                    (c, p, k, true)
                }
            }
        } else {
            let (c, p, k) = generate_and_save_ca(&ca_crt_path, &ca_key_path, &rng)?;
            (c, p, k, true)
        };

    // Normalize SAN IPs list (always include 127.0.0.1 + ::1 + all detected IPv4s)
    let mut ip_set: BTreeSet<String> = BTreeSet::new();
    ip_set.insert("127.0.0.1".into());
    for ip_str in detected_ips {
        let trimmed = ip_str.trim();
        if trimmed.parse::<Ipv4Addr>().is_ok() {
            ip_set.insert(trimmed.to_string());
        }
    }
    let desired_ips: Vec<String> = ip_set.into_iter().collect();

    // 2. Load or regenerate Leaf Server Cert
    let now_unix = Utc::now().timestamp();
    let need_new_leaf = if ca_regenerated || !srv_crt_path.is_file() || !srv_key_path.is_file() {
        true
    } else if let Ok(meta_str) = fs::read_to_string(&srv_meta_path) {
        if let Ok(meta) = serde_json::from_str::<LeafMeta>(&meta_str) {
            let expires_soon = meta.not_after_unix < now_unix + 30 * 86400;
            let missing_ip = desired_ips.iter().any(|ip| !meta.san_ips.contains(ip));
            expires_soon || missing_ip
        } else {
            true
        }
    } else {
        true
    };

    let (srv_cert_der, srv_key_der) = if !need_new_leaf {
        match (
            fs::read_to_string(&srv_crt_path),
            fs::read_to_string(&srv_key_path),
        ) {
            (Ok(crt_pem), Ok(key_pem)) => {
                let certs = parse_pem_blocks(&crt_pem, &["CERTIFICATE"]).unwrap_or_default();
                let keys = parse_pem_blocks(&key_pem, &["PRIVATE KEY"]).unwrap_or_default();
                if let (Some(c), Some(k)) = (certs.into_iter().next(), keys.into_iter().next()) {
                    (c, k)
                } else {
                    generate_and_save_leaf(
                        &srv_crt_path,
                        &srv_key_path,
                        &srv_meta_path,
                        &ca_key_der,
                        &desired_ips,
                        &rng,
                    )?
                }
            }
            _ => generate_and_save_leaf(
                &srv_crt_path,
                &srv_key_path,
                &srv_meta_path,
                &ca_key_der,
                &desired_ips,
                &rng,
            )?,
        }
    } else {
        generate_and_save_leaf(
            &srv_crt_path,
            &srv_key_path,
            &srv_meta_path,
            &ca_key_der,
            &desired_ips,
            &rng,
        )?
    };

    let cert_chain = vec![
        CertificateDer::from(srv_cert_der),
        CertificateDer::from(ca_cert_der.clone()),
    ];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(srv_key_der));
    let acceptor = build_acceptor(cert_chain, key)?;
    let fingerprint = sha256_fingerprint(&ca_cert_der);

    Ok(TlsBundle {
        acceptor,
        ca_cert_pem,
        ca_cert_path: ca_crt_path,
        using_custom: false,
        san_ips: desired_ips,
        fingerprint_sha256: fingerprint,
    })
}

fn build_acceptor(
    cert_chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<TlsAcceptor, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut server_cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("初始化 TLS 协议版本失败: {e}"))?
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .map_err(|e| format!("加载 HTTPS 证书或私钥失败: {e}"))?;
    // HTTP/1.1 keeps WebSocket upgrades (`wss://`) seamless across all browsers
    server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(server_cfg)))
}

fn generate_and_save_ca(
    ca_crt_path: &Path,
    ca_key_path: &Path,
    rng: &SystemRandom,
) -> Result<(Vec<u8>, String, Vec<u8>), String> {
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, rng)
        .map_err(|_| "生成 CA 密钥失败".to_string())?;
    let key_der = pkcs8.as_ref().to_vec();
    let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &key_der, rng)
        .map_err(|_| "解析 CA 密钥失败".to_string())?;

    let not_before = Utc::now() - Duration::days(1);
    let not_after = Utc::now() + Duration::days(3650);
    let serial = random_serial(rng)?;
    let pub_key = key_pair.public_key().as_ref();
    let ski = key_identifier(pub_key);

    let dn = der_name("SideWeave LAN Hub Local CA", "SideWeave LAN Hub");
    let extensions = vec![
        // BasicConstraints: critical, cA=TRUE
        der_extension(&OID_BASIC_CONSTRAINTS, true, &der_sequence(&der_bool(true))),
        // KeyUsage: critical, keyCertSign (bit 5) | cRLSign (bit 6)
        der_extension(&OID_KEY_USAGE, true, &der_bit_string_raw(1, &[0x06])),
        // SubjectKeyIdentifier
        der_extension(&OID_SKI, false, &der_octet_string(&ski)),
    ];

    let cert_der = build_and_sign_cert(
        &serial,
        &dn,
        &dn,
        not_before,
        not_after,
        pub_key,
        &extensions,
        &key_pair,
        rng,
    )?;

    let cert_pem = encode_pem("CERTIFICATE", &cert_der);
    let key_pem = encode_pem("PRIVATE KEY", &key_der);
    fs::write(ca_crt_path, &cert_pem).map_err(|e| format!("保存 CA 证书失败: {e}"))?;
    fs::write(ca_key_path, &key_pem).map_err(|e| format!("保存 CA 私钥失败: {e}"))?;
    Ok((cert_der, cert_pem, key_der))
}

fn generate_and_save_leaf(
    srv_crt_path: &Path,
    srv_key_path: &Path,
    srv_meta_path: &Path,
    ca_key_der: &[u8],
    san_ips: &[String],
    rng: &SystemRandom,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let ca_key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, ca_key_der, rng)
        .map_err(|_| "加载 CA 私钥失败".to_string())?;
    let ca_ski = key_identifier(ca_key_pair.public_key().as_ref());

    let leaf_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, rng)
        .map_err(|_| "生成服务端密钥失败".to_string())?;
    let leaf_key_der = leaf_pkcs8.as_ref().to_vec();
    let leaf_key_pair =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &leaf_key_der, rng)
            .map_err(|_| "解析服务端密钥失败".to_string())?;

    let not_before = Utc::now() - Duration::days(1);
    // <= 397 days satisfies Apple iOS/macOS ATS leaf certificate validity rules
    let not_after = Utc::now() + Duration::days(395);
    let serial = random_serial(rng)?;
    let leaf_pub = leaf_key_pair.public_key().as_ref();
    let leaf_ski = key_identifier(leaf_pub);

    let issuer_dn = der_name("SideWeave LAN Hub Local CA", "SideWeave LAN Hub");
    let primary_cn = san_ips
        .iter()
        .find(|ip| ip.as_str() != "127.0.0.1")
        .map(String::as_str)
        .unwrap_or("localhost");
    let subject_dn = der_name(primary_cn, "SideWeave LAN Hub");

    // SubjectAltName: DNS:localhost + IPv4s + IPv6 ::1
    let mut san_items = Vec::new();
    san_items.extend_from_slice(&der_tlv(0x82, b"localhost"));
    for ip_str in san_ips {
        if let Ok(ip) = ip_str.parse::<IpAddr>() {
            match ip {
                IpAddr::V4(v4) => san_items.extend_from_slice(&der_tlv(0x87, &v4.octets())),
                IpAddr::V6(v6) => san_items.extend_from_slice(&der_tlv(0x87, &v6.octets())),
            }
        }
    }
    san_items.extend_from_slice(&der_tlv(0x87, &Ipv6Addr::LOCALHOST.octets()));

    let eku_val = der_sequence(&der_oid(&OID_EKU_SERVER_AUTH));
    let aki_val = der_sequence(&der_tlv(0x80, &ca_ski));

    let extensions = vec![
        // BasicConstraints: critical, cA=FALSE
        der_extension(&OID_BASIC_CONSTRAINTS, true, &der_sequence(&[])),
        // KeyUsage: critical, digitalSignature (bit 0)
        der_extension(&OID_KEY_USAGE, true, &der_bit_string_raw(7, &[0x80])),
        // ExtendedKeyUsage: serverAuth
        der_extension(&OID_EXT_KEY_USAGE, false, &eku_val),
        // SubjectAltName
        der_extension(&OID_SAN, false, &der_sequence(&san_items)),
        // AuthorityKeyIdentifier
        der_extension(&OID_AKI, false, &aki_val),
        // SubjectKeyIdentifier
        der_extension(&OID_SKI, false, &der_octet_string(&leaf_ski)),
    ];

    let cert_der = build_and_sign_cert(
        &serial,
        &issuer_dn,
        &subject_dn,
        not_before,
        not_after,
        leaf_pub,
        &extensions,
        &ca_key_pair,
        rng,
    )?;

    let cert_pem = encode_pem("CERTIFICATE", &cert_der);
    let key_pem = encode_pem("PRIVATE KEY", &leaf_key_der);
    fs::write(srv_crt_path, &cert_pem).map_err(|e| format!("保存服务端证书失败: {e}"))?;
    fs::write(srv_key_path, &key_pem).map_err(|e| format!("保存服务端私钥失败: {e}"))?;

    let meta = LeafMeta {
        san_ips: san_ips.to_vec(),
        not_after_unix: not_after.timestamp(),
    };
    let _ = storage::save_json_atomic(srv_meta_path, &meta);

    Ok((cert_der, leaf_key_der))
}

#[allow(clippy::too_many_arguments)]
fn build_and_sign_cert(
    serial: &[u8],
    issuer_dn: &[u8],
    subject_dn: &[u8],
    not_before: chrono::DateTime<Utc>,
    not_after: chrono::DateTime<Utc>,
    subject_pub_key: &[u8],
    extensions: &[Vec<u8>],
    signer: &EcdsaKeyPair,
    rng: &SystemRandom,
) -> Result<Vec<u8>, String> {
    let sig_alg = der_sequence(&der_oid(&OID_ECDSA_WITH_SHA256));

    let mut validity_inner = Vec::new();
    validity_inner.extend_from_slice(&der_time(not_before));
    validity_inner.extend_from_slice(&der_time(not_after));
    let validity = der_sequence(&validity_inner);

    let mut spki_alg_inner = Vec::new();
    spki_alg_inner.extend_from_slice(&der_oid(&OID_EC_PUBLIC_KEY));
    spki_alg_inner.extend_from_slice(&der_oid(&OID_PRIME256V1));
    let mut spki_inner = Vec::new();
    spki_inner.extend_from_slice(&der_sequence(&spki_alg_inner));
    spki_inner.extend_from_slice(&der_bit_string(subject_pub_key));
    let spki = der_sequence(&spki_inner);

    let mut ext_seq_inner = Vec::new();
    for ext in extensions {
        ext_seq_inner.extend_from_slice(ext);
    }
    let ext_explicit = der_tlv(0xA3, &der_sequence(&ext_seq_inner));

    let mut tbs_inner = Vec::new();
    // version [0] EXPLICIT INTEGER 2 (v3)
    tbs_inner.extend_from_slice(&der_tlv(0xA0, &der_integer(&[2])));
    tbs_inner.extend_from_slice(&der_integer(serial));
    tbs_inner.extend_from_slice(&sig_alg);
    tbs_inner.extend_from_slice(issuer_dn);
    tbs_inner.extend_from_slice(&validity);
    tbs_inner.extend_from_slice(subject_dn);
    tbs_inner.extend_from_slice(&spki);
    tbs_inner.extend_from_slice(&ext_explicit);
    let tbs_der = der_sequence(&tbs_inner);

    let sig = signer
        .sign(rng, &tbs_der)
        .map_err(|_| "签名 X.509 证书失败".to_string())?;

    let mut cert_inner = Vec::new();
    cert_inner.extend_from_slice(&tbs_der);
    cert_inner.extend_from_slice(&sig_alg);
    cert_inner.extend_from_slice(&der_bit_string(sig.as_ref()));
    Ok(der_sequence(&cert_inner))
}

// ---------------- OIDs & ASN.1 DER Helpers ----------------

const OID_ECDSA_WITH_SHA256: [u32; 7] = [1, 2, 840, 10045, 4, 3, 2];
const OID_EC_PUBLIC_KEY: [u32; 6] = [1, 2, 840, 10045, 2, 1];
const OID_PRIME256V1: [u32; 7] = [1, 2, 840, 10045, 3, 1, 7];
const OID_COMMON_NAME: [u32; 4] = [2, 5, 4, 3];
const OID_ORGANIZATION: [u32; 4] = [2, 5, 4, 10];
const OID_SKI: [u32; 4] = [2, 5, 29, 14];
const OID_KEY_USAGE: [u32; 4] = [2, 5, 29, 15];
const OID_SAN: [u32; 4] = [2, 5, 29, 17];
const OID_BASIC_CONSTRAINTS: [u32; 4] = [2, 5, 29, 19];
const OID_AKI: [u32; 4] = [2, 5, 29, 35];
const OID_EXT_KEY_USAGE: [u32; 4] = [2, 5, 29, 37];
const OID_EKU_SERVER_AUTH: [u32; 9] = [1, 3, 6, 1, 5, 5, 7, 3, 1];

fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + value.len() + 4);
    out.push(tag);
    let len = value.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xFFFF {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xFF) as u8);
    } else {
        out.push(0x83);
        out.push((len >> 16) as u8);
        out.push(((len >> 8) & 0xFF) as u8);
        out.push((len & 0xFF) as u8);
    }
    out.extend_from_slice(value);
    out
}

fn der_sequence(inner: &[u8]) -> Vec<u8> {
    der_tlv(0x30, inner)
}

fn der_set(inner: &[u8]) -> Vec<u8> {
    der_tlv(0x31, inner)
}

fn der_bool(val: bool) -> Vec<u8> {
    der_tlv(0x01, &[if val { 0xFF } else { 0x00 }])
}

fn der_integer(unsigned_be: &[u8]) -> Vec<u8> {
    let mut start = 0;
    while start + 1 < unsigned_be.len() && unsigned_be[start] == 0 {
        start += 1;
    }
    let slice = &unsigned_be[start..];
    if slice.is_empty() {
        return der_tlv(0x02, &[0]);
    }
    if slice[0] & 0x80 != 0 {
        let mut buf = Vec::with_capacity(slice.len() + 1);
        buf.push(0x00);
        buf.extend_from_slice(slice);
        der_tlv(0x02, &buf)
    } else {
        der_tlv(0x02, slice)
    }
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    der_bit_string_raw(0, bytes)
}

fn der_bit_string_raw(unused_bits: u8, bytes: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(bytes.len() + 1);
    buf.push(unused_bits);
    buf.extend_from_slice(bytes);
    der_tlv(0x03, &buf)
}

fn der_octet_string(bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x04, bytes)
}

fn der_utf8_string(s: &str) -> Vec<u8> {
    der_tlv(0x0C, s.as_bytes())
}

fn der_oid(arcs: &[u32]) -> Vec<u8> {
    let mut body = Vec::new();
    body.push((arcs[0] * 40 + arcs[1]) as u8);
    for &arc in &arcs[2..] {
        let mut stack = Vec::new();
        let mut v = arc;
        stack.push((v & 0x7F) as u8);
        v >>= 7;
        while v > 0 {
            stack.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
        while let Some(b) = stack.pop() {
            body.push(b);
        }
    }
    der_tlv(0x06, &body)
}

fn der_name(cn: &str, org: &str) -> Vec<u8> {
    let mut cn_attr = Vec::new();
    cn_attr.extend_from_slice(&der_oid(&OID_COMMON_NAME));
    cn_attr.extend_from_slice(&der_utf8_string(cn));
    let rdn_cn = der_set(&der_sequence(&cn_attr));

    let mut org_attr = Vec::new();
    org_attr.extend_from_slice(&der_oid(&OID_ORGANIZATION));
    org_attr.extend_from_slice(&der_utf8_string(org));
    let rdn_org = der_set(&der_sequence(&org_attr));

    let mut inner = Vec::new();
    inner.extend_from_slice(&rdn_org);
    inner.extend_from_slice(&rdn_cn);
    der_sequence(&inner)
}

fn der_time(dt: chrono::DateTime<Utc>) -> Vec<u8> {
    if dt.year() < 2050 {
        let s = format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}Z",
            dt.year() % 100,
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x17, s.as_bytes())
    } else {
        let s = format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}Z",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
        der_tlv(0x18, s.as_bytes())
    }
}

fn der_extension(oid: &[u32], critical: bool, value_der: &[u8]) -> Vec<u8> {
    let mut inner = Vec::new();
    inner.extend_from_slice(&der_oid(oid));
    if critical {
        inner.extend_from_slice(&der_bool(true));
    }
    inner.extend_from_slice(&der_octet_string(value_der));
    der_sequence(&inner)
}

fn random_serial(rng: &SystemRandom) -> Result<Vec<u8>, String> {
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes)
        .map_err(|_| "生成随机序列号失败".to_string())?;
    bytes[0] = (bytes[0] & 0x7F) | 0x01;
    Ok(bytes.to_vec())
}

fn key_identifier(pub_key: &[u8]) -> [u8; 20] {
    let hash = Sha256::digest(pub_key);
    let mut out = [0u8; 20];
    out.copy_from_slice(&hash[..20]);
    out
}

pub fn sha256_fingerprint(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

// ---------------- PEM Helpers ----------------

fn encode_pem(label: &str, der: &[u8]) -> String {
    let b64 = BASE64.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

pub fn parse_pem_blocks(pem: &str, allowed_labels: &[&str]) -> Result<Vec<Vec<u8>>, String> {
    let mut results = Vec::new();
    let mut in_block = false;
    let mut current_label = String::new();
    let mut body = String::new();

    for raw_line in pem.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("-----BEGIN ") {
            if let Some(label) = rest.strip_suffix("-----") {
                in_block = true;
                current_label = label.trim().to_string();
                body.clear();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("-----END ") {
            if let Some(label) = rest.strip_suffix("-----") {
                if in_block && label.trim() == current_label {
                    if allowed_labels.iter().any(|l| *l == current_label) {
                        let decoded = BASE64
                            .decode(body.as_bytes())
                            .map_err(|e| format!("PEM Base64 解码失败: {e}"))?;
                        results.push(decoded);
                    }
                }
                in_block = false;
                current_label.clear();
                body.clear();
            }
            continue;
        }
        if in_block {
            body.push_str(line);
        }
    }
    Ok(results)
}

fn parse_private_key_pem(pem: &str) -> Result<PrivateKeyDer<'static>, String> {
    if let Some(der) = parse_pem_blocks(pem, &["PRIVATE KEY"])?.into_iter().next() {
        return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der)));
    }
    if let Some(der) = parse_pem_blocks(pem, &["RSA PRIVATE KEY"])?
        .into_iter()
        .next()
    {
        return Ok(PrivateKeyDer::Pkcs1(der.into()));
    }
    if let Some(der) = parse_pem_blocks(pem, &["EC PRIVATE KEY"])?
        .into_iter()
        .next()
    {
        return Ok(PrivateKeyDer::Sec1(der.into()));
    }
    Err("未在私钥文件中找到有效的 PEM 私钥（支持 PKCS#8 / RSA / EC PRIVATE KEY）".into())
}

// ---------------- Windows CurrentUser Root Trust ----------------

pub fn trust_windows_ca(ca_path: &Path) -> Result<String, String> {
    if !ca_path.is_file() {
        return Err("CA 根证书文件尚不存在，请先启动 HTTPS 服务".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("certutil")
            .args(["-user", "-addstore", "Root"])
            .arg(ca_path)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("调用 certutil 失败: {e}"))?;
        if output.status.success() {
            Ok("已将 SideWeave LAN Hub 根证书导入当前 Windows 用户的受信任根证书存储区".into())
        } else {
            let err = String::from_utf8_lossy(&output.stderr);
            let out = String::from_utf8_lossy(&output.stdout);
            let detail = if !err.trim().is_empty() {
                err.trim()
            } else {
                out.trim()
            };
            Err(format!("未能完成信任（可能已取消弹窗）: {detail}"))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = ca_path;
        Err("当前操作系统不支持自动导入 Windows 证书存储区，请手动安装 ca.crt".into())
    }
}

// ---------------- Mobile Certificate Guide HTML ----------------

pub fn cert_guide_html(https_url: &str, fingerprint: &str, san_ips: &[String]) -> String {
    let escaped_url = html_escape(https_url);
    let escaped_fp = html_escape(fingerprint);
    let ips_text = html_escape(&san_ips.join(" · "));
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>安装 HTTPS 根证书 · SideWeave 局域网互传台</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif; background:#0b111c; color:#f1f5f9; padding:20px 14px; line-height:1.6; }}
  .wrap {{ max-width:520px; margin:0 auto; display:flex; flex-direction:column; gap:14px; }}
  .card {{ background:#141c2b; border:1px solid #263246; border-radius:14px; padding:16px; }}
  h1 {{ margin:0 0 6px; font-size:18px; }}
  h2 {{ margin:0 0 8px; font-size:14.5px; color:#93c5fd; }}
  p, li {{ margin:0; font-size:13.5px; color:#cbd5e1; }}
  ol {{ padding-left:20px; display:flex; flex-direction:column; gap:6px; margin:6px 0 0; }}
  .btn {{ display:block; text-align:center; padding:12px 16px; border-radius:10px; text-decoration:none; font-weight:600; font-size:14.5px; margin-top:10px; }}
  .btn-primary {{ background:#2563eb; color:#fff; }}
  .btn-sub {{ background:#1e293b; color:#93c5fd; border:1px solid #334155; }}
  .mono {{ font-family:ui-monospace,SFMono-Regular,Consolas,monospace; font-size:11.5px; word-break:break-all; color:#94a3b8; background:#0b111c; padding:8px 10px; border-radius:8px; border:1px solid #1e293b; margin-top:8px; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>🔒 HTTPS 局域网加密证书</h1>
    <p>本机互传台已开启 HTTPS/WSS 加密传输。您可以直接点下方按钮进入（浏览器首次需点「继续访问」），或一次性安装根证书消除浏览器警告。</p>
    <a class="btn btn-primary" href="/ca.crt">⬇️ 一键下载根证书 (SideWeave-LAN-Hub-CA.crt)</a>
    <a class="btn btn-sub" href="{escaped_url}">🚀 直接前往 HTTPS 互传台</a>
    <div class="mono">SHA-256 指纹：{escaped_fp}</div>
    <div class="mono">证书覆盖 IP：{ips_text}</div>
  </div>
  <div class="card">
    <h2>📱 iPhone / iPad (iOS) 安装步骤</h2>
    <ol>
      <li>使用 <strong>Safari 浏览器</strong> 点击上方「一键下载根证书」，弹出提示时点「允许」。</li>
      <li>打开系统「设置」→「已下载描述文件」→ 安装 <strong>SideWeave LAN Hub Local CA</strong>。</li>
      <li>打开「设置」→「通用」→「关于本机」→ 最底部「证书信任设置」→ 开启对该根证书的完全信任。</li>
    </ol>
  </div>
  <div class="card">
    <h2>🤖 Android 手机安装步骤</h2>
    <ol>
      <li>点击上方按钮下载 <code>SideWeave-LAN-Hub-CA.crt</code>。</li>
      <li>打开系统「设置」→ 搜索「安装证书」或「CA 证书」→ 选择刚下载的文件安装。</li>
    </ol>
  </div>
</div>
</body>
</html>"#
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
