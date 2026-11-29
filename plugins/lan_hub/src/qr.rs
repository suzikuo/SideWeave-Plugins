use qrcode::{Color, QrCode};

const MAX_QR_INPUT_BYTES: usize = 2048;

pub fn generate_qr_svg(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("二维码内容不能为空".into());
    }
    if text.len() > MAX_QR_INPUT_BYTES {
        return Err(format!("二维码内容不能超过 {MAX_QR_INPUT_BYTES} 字节"));
    }
    let code =
        QrCode::new(text.as_bytes()).map_err(|error| format!("生成二维码失败: {error}"))?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let mut path = String::with_capacity(colors.len() * 10);
    for y in 0..width {
        for x in 0..width {
            if colors[y * width + x] == Color::Dark {
                use std::fmt::Write;
                let _ = write!(path, "M{} {}h1v1h-1z", x + quiet, y + quiet);
            }
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#ffffff"/><path d="{path}" fill="#111827"/></svg>"##
    ))
}
