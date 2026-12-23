//! [INPUT]: depends on GDI for text; depends on the output size from rustcam-proto
//! [OUTPUT]: provides render
//! [POS]: draws the message picture that engine.rs publishes while the camera cannot be used
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use rustcam_proto::{OUT_BYTES, OUT_HEIGHT, OUT_WIDTH};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;

const TEXT_HEIGHT: i32 = 56;
const TEXT_WIDTH: i32 = 1500;

/// Light grey text on a dark background, as tight limited-range NV12.
pub fn render(text: &str, out: &mut Vec<u8>) -> windows::core::Result<()> {
    let (width, height) = (OUT_WIDTH as i32, OUT_HEIGHT as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative means top row first
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let font = CreateFontW(
            -TEXT_HEIGHT, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"),
        );
        let dc = CreateCompatibleDC(None);
        let old_bitmap = SelectObject(dc, bitmap.into());
        let old_font = SelectObject(dc, font.into());
        SetTextColor(dc, COLORREF(0x00E0E0E0));
        SetBkMode(dc, TRANSPARENT);

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let style = DT_CENTER | DT_WORDBREAK | DT_NOPREFIX;
        let left = (width - TEXT_WIDTH) / 2;
        let mut area = RECT { left, top: 0, right: left + TEXT_WIDTH, bottom: height };
        let text_height = DrawTextW(dc, &mut wide, &mut area, style | DT_CALCRECT);
        let mut area = RECT { left, top: (height - text_height) / 2, right: left + TEXT_WIDTH, bottom: height };
        DrawTextW(dc, &mut wide, &mut area, style);
        let _ = GdiFlush();

        let pixels = std::slice::from_raw_parts(bits as *const u32, (OUT_WIDTH * OUT_HEIGHT) as usize);
        out.clear();
        out.extend(pixels.iter().map(|&pixel| luma(pixel as u8)));
        out.resize(OUT_BYTES, 128); // neutral chroma

        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
    }
    Ok(())
}

/// The bitmap is grey on black, so one channel is enough. Black becomes the dark background.
fn luma(grey: u8) -> u8 {
    const BACKGROUND: u32 = 34;
    const WHITE: u32 = 235;
    (BACKGROUND + grey as u32 * (WHITE - BACKGROUND) / 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slate_is_a_dark_picture_with_centred_text() {
        assert_eq!((luma(0), luma(255)), (34, 235));
        let mut out = vec![1; 10];
        render("No camera connected.\nPlug it in.", &mut out).unwrap();
        assert_eq!(out.len(), OUT_BYTES);
        let (y, uv) = out.split_at((OUT_WIDTH * OUT_HEIGHT) as usize);
        assert!(uv.iter().all(|&v| v == 128));
        let rows: Vec<usize> = y.chunks(OUT_WIDTH as usize).enumerate().filter(|(_, r)| r.iter().any(|&v| v > 150)).map(|(i, _)| i).collect();
        let (first, last) = (rows[0], rows[rows.len() - 1]);
        assert!(first > 400 && last < 680 && last - first > 60, "text rows {first}..{last}");
    }
}
