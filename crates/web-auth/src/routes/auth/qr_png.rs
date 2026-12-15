//! `RQRCode::QRCode.new(data, level: :l).as_png(module_px_size: 4).to_s`
//! (rqrcode 3.2, rqrcode_core 2.1, chunky_png 1.4), byte for byte.
//!
//! The `qrcode` crate builds the codewords and draws the symbol; the
//! version and mask are picked the way rqrcode_core picks them (its version
//! table is strict, and its mask penalty is Kazuhiko Arase's, scored with
//! the format and version areas blank). The PNG is ChunkyPNG's default
//! encoding of a black and white image: 1-bit grayscale, every scanline
//! filtered `Up`, one IDAT at zlib's default level.

use std::io::Write;

use qrcode::canvas::{Canvas, MaskPattern};
use qrcode::types::{EcLevel, Version};

/// rqrcode_core's `QRMAXBITS[:l]`.
const MAX_BITS_L: [usize; 40] = [
    152, 272, 440, 640, 864, 1088, 1248, 1552, 1856, 2192, 2592, 2960, 3424, 3688, 4184, 4712, 5176, 5768, 6360, 6888,
    7456, 8048, 8752, 9392, 10208, 10960, 11744, 12248, 13048, 13880, 14744, 15640, 16568, 17528, 18448, 19472, 20528,
    21616, 22496, 23648,
];

const MASKS: [MaskPattern; 8] = [
    MaskPattern::Checkerboard,
    MaskPattern::HorizontalLines,
    MaskPattern::VerticalLines,
    MaskPattern::DiagonalLines,
    MaskPattern::LargeCheckerboard,
    MaskPattern::Fields,
    MaskPattern::Diamonds,
    MaskPattern::Meadow,
];

/// The module matrix (`modules[row][col]`, dark is true) for `data` at
/// level L, in rqrcode_core's byte mode (any text with a lowercase letter).
pub fn matrix(data: &[u8]) -> Option<Vec<Vec<bool>>> {
    // `minimum_version`: the first version whose capacity is strictly larger
    let version = (1..=40).find(|&v| {
        let count_bits = if v < 10 { 8 } else { 16 };
        4 + count_bits + 8 * data.len() < MAX_BITS_L[v - 1]
    })?;
    let version = Version::Normal(version as i16);
    let mut bits = qrcode::bits::Bits::new(version);
    bits.push_byte_data(data).ok()?;
    bits.push_terminator(EcLevel::L).ok()?;
    let (dc, ec) = qrcode::ec::construct_codewords(&bits.into_bytes(), version, EcLevel::L).ok()?;
    let mut base = Canvas::new(version, EcLevel::L);
    base.draw_all_functional_patterns();
    base.draw_data(&dc, &ec);
    let n = version.width() as usize;
    let to_rows = |c: &Canvas| -> Vec<Vec<bool>> { c.clone().into_colors().into_iter().map(|m| m == qrcode::Color::Dark).collect::<Vec<_>>().chunks(n).map(<[bool]>::to_vec).collect() };
    // `get_best_mask_pattern`: the first mask with the fewest lost points
    let mut best: Option<(f64, Canvas)> = None;
    for mask in MASKS {
        let mut c = base.clone();
        c.apply_mask(mask);
        let mut test = to_rows(&c);
        blank_format_and_version(&mut test, n);
        let lost = lost_points(&test);
        if best.as_ref().is_none_or(|(min, _)| *min > lost) {
            best = Some((lost, c));
        }
    }
    best.map(|(_, c)| to_rows(&c))
}

/// `make_impl(true, mask)`: the format info, the dark module and (version
/// 7 on) the version info are all light while masks are scored.
fn blank_format_and_version(m: &mut [Vec<bool>], n: usize) {
    for i in 0..15 {
        let row = if i < 6 { i } else if i < 8 { i + 1 } else { n - 15 + i };
        m[row][8] = false;
        let col = if i < 8 { n - i - 1 } else if i < 9 { 15 - i } else { 15 - i - 1 };
        m[8][col] = false;
    }
    m[n - 8][8] = false;
    if n >= 45 {
        for i in 0..18 {
            m[i / 3][i % 3 + n - 11] = false;
            m[i % 3 + n - 11][i / 3] = false;
        }
    }
}

/// `QRUtil.get_lost_points`.
fn lost_points(m: &[Vec<bool>]) -> f64 {
    let n = m.len();
    let mut points = 0usize;
    for row in 0..n {
        for col in 0..n {
            let dark = m[row][col];
            let mut same = 0;
            for r in row.saturating_sub(1)..=(row + 1).min(n - 1) {
                for c in col.saturating_sub(1)..=(col + 1).min(n - 1) {
                    if (r, c) != (row, col) && m[r][c] == dark {
                        same += 1;
                    }
                }
            }
            if same > 5 {
                points += 3 + same - 5;
            }
        }
    }
    for row in 0..n - 1 {
        for col in 0..n - 1 {
            let v = m[row][col];
            if v == m[row + 1][col] && v == m[row][col + 1] && v == m[row + 1][col + 1] {
                points += 3;
            }
        }
    }
    let pattern = |get: &dyn Fn(usize) -> bool| get(0) && !get(1) && get(2) && get(3) && get(4) && !get(5) && get(6);
    for i in 0..n {
        for s in 0..=n - 7 {
            if pattern(&|k| m[i][s + k]) {
                points += 40;
            }
            if pattern(&|k| m[s + k][i]) {
                points += 40;
            }
        }
    }
    let dark = m.iter().map(|r| r.iter().filter(|&&d| d).count()).sum::<usize>();
    let ratio = dark as f64 / (n * n) as f64;
    points as f64 + (100.0 * ratio - 50.0).abs() / 5.0 * 10.0
}

/// `as_png(module_px_size: 4)` (a 4-module border) as ChunkyPNG writes it.
pub fn png(m: &[Vec<bool>]) -> Vec<u8> {
    const PX: usize = 4;
    let size = (m.len() + 8) * PX;
    let line = size.div_ceil(8);
    let mut raw = Vec::with_capacity((line + 1) * size);
    let mut prev = vec![0u8; line];
    for y in 0..size {
        let mut row = vec![0u8; line];
        for x in 0..size {
            let (r, c) = ((y / PX).wrapping_sub(4), (x / PX).wrapping_sub(4));
            let dark = m.get(r).and_then(|row| row.get(c)).copied().unwrap_or(false);
            if !dark {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        raw.push(2);
        raw.extend(row.iter().zip(&prev).map(|(b, p)| b.wrapping_sub(*p)));
        prev = row;
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    z.write_all(&raw).expect("in-memory write");
    let idat = z.finish().expect("in-memory write");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend((size as u32).to_be_bytes());
    ihdr.extend((size as u32).to_be_bytes());
    ihdr.extend([1, 0, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(&b"IHDR"[..], &ihdr[..]), (b"IDAT", &idat), (b"IEND", &[])] {
        out.extend((data.len() as u32).to_be_bytes());
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        crc.update(data);
        out.extend(kind);
        out.extend(data);
        out.extend(crc.finalize().to_be_bytes());
    }
    out
}

/// `Base64.encode64(png).strip`: 60-character lines.
pub fn base64_lines(bytes: &[u8]) -> String {
    use base64::Engine;
    let s = base64::engine::general_purpose::STANDARD.encode(bytes);
    let lines: Vec<&str> = s.as_bytes().chunks(60).map(|c| std::str::from_utf8(c).expect("base64 is ASCII")).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    /// `RQRCode::QRCode.new(url, level: :l)`, `Base64.encode64(as_png(module_px_size: 4).to_s).strip` in the Rails image
    #[test]
    fn matches_rqrcode() {
        for (url, want) in [
            ("otpauth://totp/Default%20Account%20Canvas-%20user%40example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP", "iVBORw0KGgoAAAANSUhEUgAAALQAAAC0AQAAAAAVtjufAAAB20lEQVR4nO2W\nsZUDMQhEkRuADui/LDqACriPfKF9gY/QG+gtBEgahtE8+uWXD3n9ffPr+XOO\nmZSw8HvD1fraLVJmGabZz3D1Xpy3VONYlJ8b7uNm6a0ukf+s8yafYmxx1/36\nnbdqlnCFnHC1fkEa5dccBolNuFp/5CAroyIkMyfc5f8wRktnAAiqtvlfnTYt\n6I5K0+nzZv3wYnKhph2BocKyWt9hpqTqk5nc5sM67/IhaoH+aIiXzjDv4o/w\nsIVUOCw60ia7+DfapnBec2a4K/SzOu/yJdmW6qdS2z+v8y7vnL684vY1Bvxd\n/GsYnzTZlerOFXbxVx4WRuBIHvNMi2V9k6Md3ggDB/cTsqxvhYK6VKsmx09g\n2sWfwo1IEDBmx7pqF39Yf2quIbN06fL7Hhw4Ga5hpjYCvYw/rXVDdnhWAKmt\nl/kvvF3YE3Sn65QhQbv4Uw1lY5cZAYRi3V8pLWB84b+Oxt13ctV/4hwa/s+5\nFfuwzM8xDEjyoINHZJdlfMYwR2nNJPCGPS3csn+2afMBfMRTt/k59geR4/yK\nSTx3krf9Lb5Tx/+gRqG7/Z2Px/0pQWWl2/r/659jcHKeyW39H/+M/7z8n04s\n9/f650v61rGe2/75m/8j/wMwFxZSkrR+MwAAAABJRU5ErkJggg=="),
            ("otpauth://totp/A%20very%20long%20institution%20name%20for%20testing%20purposes%20University%20of%20Somewhere%20Canvas-%20some.really.long.login.name%40example.edu?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP", "iVBORw0KGgoAAAANSUhEUgAAAPQAAAD0AQAAAACEVDZTAAADhUlEQVR4nO2Z\n3a1cMQiETRqADui/LDqACpxvvPc59+WKKFI2UfasLR3M38zg/Lp//PSv8+fP\n//1/ft/M4hjfcYYHO2Mn4rO8Yd/vPeExZyYquieP9bzlnfjgZ03ncb9RGd7d\n0W95LT+JRT9xmj9kwTnGj77/u/0i6dVtEebnEH2dY8v+bTx3sm3Xr89khH+W\nV+wPJe95gsyHDqJC4EHLK/YFs32IflV/wl4985aX+j9wNc84sbeprjzNI2dY\nsY/z7TXjNBw+E/4anSB9B3/y4PC5fvyt1JjnFJUQO/EfJ+vCP9y2iXw1QBX2\nUv07kaf+aACvGz0eQSFObdW/YC+Uhaqcq7CXoICU7OSfA0RbUW7Yi+sdlN41\nGmIn/y2+ofhoN+gPErwwgPm0/8z7v9uPnKxL/x0RLsU4JkCSBtipf7xOyyvm\nOTaUI9/R12sp/0H4L3WP5gD6RUZm1/i1k39vGaLeVAIViCAJopu1hb+Q/hHu\nocLwPUnGIAVqLf89KrnkK0RBXkSCJhAqrNQ/sSYDFXeQgQ0NOQJMGmQn/xf4\nLVLwug/vHSEgCK6l/pf0zybyMh96VDgCPbQT/5b28w//PxVIKUr+nyX+g3lj\n5ov/Uf83yD0BmCX+v9I/bvM0R8v9Pq/46mfe/93+G/gIOF6jfbQIA5tU0I59\nF/pC9tJ+T4f4Fw7PUv3B+CP2DYEfgTdVQYmXd/inmDoJ9mgKy2nDMDowzpL+\nRXqF4B/sGUDHO2NAYx9b8r8h30FxYR7Tpro3JEks+c/8A9uY7CKBcBwJeglE\nL+F/Xw3crpq3hzk0gm5gYon/HAGWmniMMNS7hmEMv32X+F/hR2rnvVCwYEi9\naDHxQ+//bp9Bm6hfkY5EIL84wxX77uQff1X3Jz8DaNjV/J+2xX/0XtD9CA/i\nPho7880evTT/Ufl10NtuOVIdTIIOAMBLO/U/Y+m6/LiT6sUy9F+rAZb6Pyn8\nU3YMq8D/u4Z5nLzU/6UJKMS7tJ2uAmhFnnPr/hPUZeLULRjAg1kOJAian3r/\nN/tf99+fKejDhPamwK35j3EP0oFxKHpUT/rT5L02/+J+gv40gEv/lRltwFMu\n8f/Rlfd9/I/XmNUMRh8u6d/3eRJQ+Av2gv9AcGzpj89FN46Dv9ddygsIQhYs\n3T+9i25N/vqPl0e+ar7UldwW/7amfd1366/rl/5Z4r//+39x/zeIjDrZvDGj\nBAAAAABJRU5ErkJggg=="),
        ] {
            let m = super::matrix(url.as_bytes()).unwrap();
            assert_eq!(super::base64_lines(&super::png(&m)), want, "{url}");
        }
    }
}
