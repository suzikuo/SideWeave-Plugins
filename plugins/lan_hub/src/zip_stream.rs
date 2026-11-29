use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{Datelike, Local, Timelike};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

pub const MAX_ZIP_FILES: usize = 500;
pub const MAX_ZIP_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

pub struct ZipCandidate {
    pub archive_name: String,
    pub disk_path: PathBuf,
    pub size: u64,
    pub dos_time: u16,
    pub dos_date: u16,
}

struct CentralEntry {
    name_bytes: Vec<u8>,
    crc32: u32,
    size: u32,
    local_offset: u32,
    dos_time: u16,
    dos_date: u16,
}

pub fn collect_dir_files(
    root: &Path,
    current_dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<ZipCandidate>,
    total_bytes: &mut u64,
) -> Result<(), (StatusCode, String)> {
    let entries = fs::read_dir(current_dir)
        .map_err(|_| (StatusCode::FORBIDDEN, "无法读取目录".to_string()))?;
    let mut items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    items.sort();

    for path in items {
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy().into_owned();
        if name.starts_with(".sideweave-upload-") && name.ends_with(".part") {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.starts_with(root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        let archive_rel = if rel_prefix.is_empty() {
            name
        } else {
            format!("{rel_prefix}/{name}")
        };
        if meta.is_dir() {
            collect_dir_files(root, &canonical, &archive_rel, out, total_bytes)?;
        } else if meta.is_file() {
            if out.len() >= MAX_ZIP_FILES {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("单次 ZIP 打包最多支持 {MAX_ZIP_FILES} 个文件"),
                ));
            }
            let size = meta.len();
            *total_bytes = total_bytes.saturating_add(size);
            if *total_bytes > MAX_ZIP_TOTAL_BYTES {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "单次 ZIP 打包总大小不能超过 512 MB".into(),
                ));
            }
            let (dos_time, dos_date) = meta
                .modified()
                .ok()
                .map(system_time_to_dos)
                .unwrap_or((0, 0x0021));
            out.push(ZipCandidate {
                archive_name: archive_rel,
                disk_path: canonical,
                size,
                dos_time,
                dos_date,
            });
        }
    }
    Ok(())
}

fn system_time_to_dos(time: std::time::SystemTime) -> (u16, u16) {
    let dt: chrono::DateTime<Local> = time.into();
    let year = dt.year().clamp(1980, 2107) as u16;
    let month = dt.month() as u16;
    let day = dt.day() as u16;
    let hour = dt.hour() as u16;
    let minute = dt.minute() as u16;
    let second = (dt.second() / 2) as u16;
    let dos_time = (hour << 11) | (minute << 5) | second;
    let dos_date = ((year - 1980) << 9) | (month << 5) | day;
    (dos_time, dos_date)
}

pub fn stream_zip_response(candidates: Vec<ZipCandidate>, zip_filename: &str) -> Response {
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    std::thread::spawn(move || {
        let _ = write_zip_store_stream(candidates, &tx);
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });

    let encoded_name = percent_encode_filename(zip_filename);
    let disposition = format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_fallback(zip_filename),
        encoded_name
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "ZIP stream failed").into_response())
}

fn send_chunk(tx: &mpsc::Sender<Result<Bytes, std::io::Error>>, data: Vec<u8>) -> bool {
    tx.blocking_send(Ok(Bytes::from(data))).is_ok()
}

fn write_zip_store_stream(
    candidates: Vec<ZipCandidate>,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> Result<(), ()> {
    let mut offset: u64 = 0;
    let mut central: Vec<CentralEntry> = Vec::with_capacity(candidates.len());
    let mut read_buf = vec![0u8; 64 * 1024];

    for item in candidates {
        let Ok(mut file) = File::open(&item.disk_path) else {
            continue;
        };
        let name_bytes = item.archive_name.as_bytes().to_vec();
        let local_offset = offset as u32;

        // Local file header with data descriptor flag (bit 3) + UTF-8 flag (bit 11)
        let mut lfh = Vec::with_capacity(30 + name_bytes.len());
        lfh.extend_from_slice(&0x04034b50u32.to_le_bytes());
        lfh.extend_from_slice(&20u16.to_le_bytes());
        lfh.extend_from_slice(&(0x0808u16).to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes()); // store (no compression)
        lfh.extend_from_slice(&item.dos_time.to_le_bytes());
        lfh.extend_from_slice(&item.dos_date.to_le_bytes());
        lfh.extend_from_slice(&0u32.to_le_bytes());
        lfh.extend_from_slice(&0u32.to_le_bytes());
        lfh.extend_from_slice(&0u32.to_le_bytes());
        lfh.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes());
        lfh.extend_from_slice(&name_bytes);
        offset += lfh.len() as u64;
        if !send_chunk(tx, lfh) {
            return Err(());
        }

        let mut hasher = crc32fast::Hasher::new();
        let mut written: u64 = 0;
        loop {
            match file.read(&mut read_buf) {
                Ok(0) => break,
                Ok(n) => {
                    let slice = &read_buf[..n];
                    hasher.update(slice);
                    written += n as u64;
                    offset += n as u64;
                    if !send_chunk(tx, slice.to_vec()) {
                        return Err(());
                    }
                }
                Err(_) => break,
            }
        }
        let crc = hasher.finalize();
        let size32 = written as u32;

        let mut dd = Vec::with_capacity(16);
        dd.extend_from_slice(&0x08074b50u32.to_le_bytes());
        dd.extend_from_slice(&crc.to_le_bytes());
        dd.extend_from_slice(&size32.to_le_bytes());
        dd.extend_from_slice(&size32.to_le_bytes());
        offset += dd.len() as u64;
        if !send_chunk(tx, dd) {
            return Err(());
        }

        central.push(CentralEntry {
            name_bytes,
            crc32: crc,
            size: size32,
            local_offset,
            dos_time: item.dos_time,
            dos_date: item.dos_date,
        });
    }

    let cd_start = offset as u32;
    let mut cd_buf = Vec::new();
    for entry in &central {
        cd_buf.extend_from_slice(&0x02014b50u32.to_le_bytes());
        cd_buf.extend_from_slice(&20u16.to_le_bytes());
        cd_buf.extend_from_slice(&20u16.to_le_bytes());
        cd_buf.extend_from_slice(&(0x0808u16).to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes());
        cd_buf.extend_from_slice(&entry.dos_time.to_le_bytes());
        cd_buf.extend_from_slice(&entry.dos_date.to_le_bytes());
        cd_buf.extend_from_slice(&entry.crc32.to_le_bytes());
        cd_buf.extend_from_slice(&entry.size.to_le_bytes());
        cd_buf.extend_from_slice(&entry.size.to_le_bytes());
        cd_buf.extend_from_slice(&(entry.name_bytes.len() as u16).to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes());
        cd_buf.extend_from_slice(&0u32.to_le_bytes());
        cd_buf.extend_from_slice(&entry.local_offset.to_le_bytes());
        cd_buf.extend_from_slice(&entry.name_bytes);
    }
    let cd_size = cd_buf.len() as u32;
    let count = central.len() as u16;
    cd_buf.extend_from_slice(&0x06054b50u32.to_le_bytes());
    cd_buf.extend_from_slice(&0u16.to_le_bytes());
    cd_buf.extend_from_slice(&0u16.to_le_bytes());
    cd_buf.extend_from_slice(&count.to_le_bytes());
    cd_buf.extend_from_slice(&count.to_le_bytes());
    cd_buf.extend_from_slice(&cd_size.to_le_bytes());
    cd_buf.extend_from_slice(&cd_start.to_le_bytes());
    cd_buf.extend_from_slice(&0u16.to_le_bytes());

    if !send_chunk(tx, cd_buf) {
        return Err(());
    }
    Ok(())
}

fn ascii_fallback(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.trim_matches('_').is_empty() {
        "archive.zip".into()
    } else {
        clean
    }
}

fn percent_encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}
