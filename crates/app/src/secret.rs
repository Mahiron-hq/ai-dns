//! The hidden greeting's picture: a lossless WebP kept encrypted inside the binary.

use std::io::Cursor;

use image_webp::WebPDecoder;

const ASSET: &[u8] = include_bytes!("../assets/cat.bin");

/// Set at build time; builds without it show no picture.
const KEY: Option<&str> = option_env!("AIDNS_SECRET_KEY");

fn key() -> Option<[u8; 32]> {
    let text = KEY?;
    let mut key = [0u8; 32];
    for (i, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

/// The asset is a 24-byte nonce followed by the XChaCha20-Poly1305 sealed WebP.
fn decrypt(data: &[u8]) -> Option<Vec<u8>> {
    use chacha20poly1305::aead::Aead;
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    let (nonce, sealed) = data.split_at_checked(24)?;
    let nonce: [u8; 24] = nonce.try_into().ok()?;
    XChaCha20Poly1305::new(&key()?.into())
        .decrypt(&XNonce::from(nonce), sealed)
        .ok()
}

const MAX_TEXTURE: u32 = 2048;

fn shrink(width: u32, height: u32, data: &[u8], max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let longest = width.max(height);
    if longest <= max {
        return None;
    }
    let out_w = (width as u64 * max as u64 / longest as u64).max(1) as u32;
    let out_h = (height as u64 * max as u64 / longest as u64).max(1) as u32;
    let mut out = vec![0u8; out_w as usize * out_h as usize * 4];
    for oy in 0..out_h {
        let y0 = (oy as u64 * height as u64 / out_h as u64) as usize;
        let mut y1 = ((oy + 1) as u64 * height as u64 / out_h as u64) as usize;
        if y1 <= y0 {
            y1 = y0 + 1;
        }
        for ox in 0..out_w {
            let x0 = (ox as u64 * width as u64 / out_w as u64) as usize;
            let mut x1 = ((ox + 1) as u64 * width as u64 / out_w as u64) as usize;
            if x1 <= x0 {
                x1 = x0 + 1;
            }
            let mut sum_a = 0u64;
            let mut sum = [0u64; 3];
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * width as usize + x) * 4;
                    let a = u64::from(data[i + 3]);
                    sum_a += a;
                    for (c, slot) in sum.iter_mut().enumerate() {
                        *slot += u64::from(data[i + c]) * a;
                    }
                    count += 1;
                }
            }
            let o = (oy as usize * out_w as usize + ox as usize) * 4;
            out[o + 3] = (sum_a / count.max(1)) as u8;
            for (c, slot) in sum.iter().enumerate() {
                if let Some(value) = slot.checked_div(sum_a) {
                    out[o + c] = value as u8;
                }
            }
        }
    }
    Some((out_w, out_h, out))
}

/// The decoded picture as width, height and RGBA pixels, shrunk to a texture size.
pub fn picture() -> Option<(u32, u32, Vec<u8>)> {
    let plain = decrypt(ASSET)?;
    let mut decoder = WebPDecoder::new(Cursor::new(&plain)).ok()?;
    let (width, height) = decoder.dimensions();
    let alpha = decoder.has_alpha();
    let mut data = vec![0u8; decoder.output_buffer_size()?];
    decoder.read_image(&mut data).ok()?;
    if !alpha {
        let mut rgba = Vec::with_capacity(data.len() / 3 * 4);
        for chunk in data.as_chunks::<3>().0 {
            rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
        }
        data = rgba;
    }
    Some(shrink(width, height, &data, MAX_TEXTURE).unwrap_or((width, height, data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_picture_is_an_encrypted_lossless_webp() {
        assert_ne!(&ASSET[24..28], b"RIFF");
        // Builds without the key cannot open it, and must not fail for that.
        let Some(plain) = decrypt(ASSET) else {
            assert!(KEY.is_none() || picture().is_none());
            return;
        };
        assert_eq!(&plain[..4], b"RIFF");
        assert_eq!(&plain[8..16], b"WEBPVP8L");
        let decoder = WebPDecoder::new(Cursor::new(&plain)).unwrap();
        assert_eq!(
            decoder.dimensions().0.max(decoder.dimensions().1),
            MAX_TEXTURE
        );
        assert!(decoder.has_alpha());
        let mut tampered = ASSET.to_vec();
        tampered[100] ^= 1;
        assert!(decrypt(&tampered).is_none());
    }

    #[test]
    fn a_shrunk_picture_averages_its_pixels() {
        let mut data = vec![0u8; 4 * 2 * 4];
        for (i, pixel) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel.copy_from_slice(&[
                if i % 2 == 0 { 200 } else { 100 },
                50,
                25,
                if i < 4 { 255 } else { 0 },
            ]);
        }
        let (w, h, out) = shrink(4, 2, &data, 2).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(out.len(), 2 * 4);
        assert_eq!(&out[..4], &[150, 50, 25, 127]);
        assert_eq!(shrink(2, 2, &data[..16], 2), None);
    }
}
