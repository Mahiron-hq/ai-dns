//! The hidden greeting's picture: a lossless WebP kept encrypted inside the binary.

use std::io::Cursor;

use image_webp::WebPDecoder;

const ASSET: &[u8] = include_bytes!("../assets/cat.bin");
const KEY: [u8; 32] = [
    0x8f, 0x3a, 0x91, 0xc7, 0xd2, 0x4e, 0x6b, 0x05, 0xa1, 0xf7, 0x0c, 0x9d, 0x3e, 0x28, 0xb4, 0x6c,
    0xd7, 0x5a, 0x1f, 0x03, 0xe9, 0xc2, 0xb8, 0x74, 0x1d, 0xa6, 0x50, 0x3f, 0x9c, 0x2e, 0x7b, 0x41,
];
const NONCE: [u8; 12] = [
    0xb7, 0xe2, 0xc4, 0x91, 0x5a, 0x08, 0xd3, 0x6f, 0x24, 0xc1, 0xe8, 0xb7,
];

const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

fn block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u32; 16] {
    let word =
        |bytes: &[u8]| -> u32 { u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) };
    let mut initial = [0u32; 16];
    initial[..4].copy_from_slice(&CONSTANTS);
    for i in 0..8 {
        initial[4 + i] = word(&key[i * 4..i * 4 + 4]);
    }
    initial[12] = counter;
    for i in 0..3 {
        initial[13 + i] = word(&nonce[i * 4..i * 4 + 4]);
    }
    let mut state = initial;
    for _ in 0..10 {
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }
    for i in 0..16 {
        state[i] = state[i].wrapping_add(initial[i]);
    }
    state
}

fn decrypt(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (index, chunk) in data.chunks(64).enumerate() {
        let words = block(&KEY, &NONCE, 1u32.wrapping_add(index as u32));
        let stream: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.extend(chunk.iter().zip(stream).map(|(b, k)| b ^ k));
    }
    out
}

const MAX_TEXTURE: u32 = 1024;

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
    let plain = decrypt(ASSET);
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
        assert_ne!(&ASSET[..4], b"RIFF");
        let plain = decrypt(ASSET);
        assert_eq!(&plain[..4], b"RIFF");
        assert_eq!(&plain[8..16], b"WEBPVP8L");
        let decoder = WebPDecoder::new(Cursor::new(&plain)).unwrap();
        assert_eq!(decoder.dimensions(), (4493, 4972));
        assert!(decoder.has_alpha());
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
