//! RichEdit puts a single space on the text clipboard for a selected bitmap.
//! Accept only its single inline, uncompressed 24-bit raster. Never deserialize
//! an OLE object, follow a link, render a metafile, or open a file.
use clipboard_win::{Clipboard, raw};
use image::ImageEncoder;

pub(super) fn attachment() -> Option<Vec<u8>> {
    let rtf = {
        let _clipboard = Clipboard::new_attempts(10).ok()?;
        let format = raw::register_format("Rich Text Format")?.get();
        if !raw::is_format_avail(format) || raw::is_format_avail(clipboard_win::formats::CF_HDROP) {
            return None;
        }
        let mut text = [0; 4];
        if raw::get(clipboard_win::formats::CF_UNICODETEXT, &mut text).ok()? != text.len()
            || text != [b' ', 0, 0, 0]
        {
            return None;
        }
        let len = raw::size(format)?.get();
        if len > 32 * 1024 * 1024 {
            return None;
        }
        let mut bytes = vec![0; len];
        if raw::get(format, &mut bytes).ok()? != len {
            return None;
        }
        bytes
    };
    let picture = inline_metafile(rtf.split(|b| *b == 0).next()?)?;
    bitmap_png(&picture)
}

fn inline_metafile(rtf: &[u8]) -> Option<Vec<u8>> {
    if !rtf.starts_with(br"{\rtf1") {
        return None;
    }
    let mut parts = rtf.split(|b| *b == b'\\');
    let mut picture = None;
    while let Some(token) = parts.next() {
        if token.starts_with(b"object") || token.starts_with(b"field") || token.starts_with(b"bin")
        {
            return None;
        }
        if token != b"pict" {
            continue;
        }
        if picture.is_some() || parts.next()? != b"wmetafile8" {
            return None;
        }
        for name in ["picw", "pich", "picwgoal"] {
            let value = parts.next()?.strip_prefix(name.as_bytes())?;
            if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
                return None;
            }
        }
        let end = parts.next()?.strip_prefix(b"pichgoal")?;
        let start = end.iter().position(u8::is_ascii_whitespace)?;
        let hex = end.get(start..end.iter().position(|b| *b == b'}')?)?;
        let mut digits = hex.iter().filter(|b| !b.is_ascii_whitespace());
        let mut data = Vec::with_capacity(hex.len() / 2);
        while let Some(&high) = digits.next() {
            let low = *digits.next()?;
            data.push(((high as char).to_digit(16)? * 16 + (low as char).to_digit(16)?) as u8);
        }
        picture = Some(data);
    }
    picture
}

fn bitmap_png(wmf: &[u8]) -> Option<Vec<u8>> {
    // RichEdit emits META_SETWINDOWORG, META_SETWINDOWEXT, META_STRETCHDIB
    // (SRCCOPY), then META_EOF. Ignore all other record layouts.
    let u16_at = |i: usize| u16::from_le_bytes([wmf[i], wmf[i + 1]]);
    let u32_at = |i: usize| u32::from(u16_at(i)) | (u32::from(u16_at(i + 2)) << 16);
    if wmf.len() < 112
        || !wmf.starts_with(&[1, 0, 9, 0, 0, 3])
        || u32_at(6) as u64 * 2 != wmf.len() as u64
        || u32_at(18) != 5
        || u16_at(22) != 0x020b
        || u32_at(28) != 5
        || u16_at(32) != 0x020c
        || u32_at(38) as u64 * 2 != (wmf.len() - 44) as u64
        || u16_at(42) != 0x0f43
        || u32_at(44) != 0x00cc0020
        || u16_at(48) != 0
        || !wmf.ends_with(&[3, 0, 0, 0, 0, 0])
    {
        return None;
    }
    let (width, height) = (u32_at(70) as usize, u32_at(74) as usize);
    if u32_at(66) != 40
        || u16_at(78) != 1
        || u16_at(80) != 24
        || u32_at(82) != 0
        || u32_at(98) != 0
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || u16_at(50) as usize != height
        || u16_at(52) as usize != width
        || u32_at(54) != 0
    {
        return None;
    }
    let stride = (width * 3).next_multiple_of(4);
    let pixels = &wmf[106..wmf.len() - 6];
    if pixels.len() != stride * height {
        return None;
    }
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in pixels.rchunks_exact(stride) {
        for pixel in row[..width * 3].as_chunks::<3>().0 {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &rgb,
            width as u32,
            height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    (png.len() <= 8 * 1024 * 1024).then_some(png)
}
