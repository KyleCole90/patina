//! Fallback order from submission_comments/index.pdf.prawn. Use Helvetica
//! where possible and embed only the glyphs used from each fallback face.
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::OnceLock;

use subsetter::GlyphRemapper;
use ttf_parser::Face;

use crate::api::Fallback;

const NAMES: [&str; 10] = [
    "NotoSansJP-Regular",
    "NotoSansKR-Regular",
    "NotoSansSC-Regular",
    "NotoSansTC-Regular",
    "NotoSansThai-Regular",
    "NotoSansArabic-Regular",
    "NotoSansHebrew-Regular",
    "NotoSansArmenian-Regular",
    "NotoEmoji-Regular",
    "DejaVuSans",
];

fn font_data(index: usize) -> Result<&'static [u8], Fallback> {
    static FILES: [OnceLock<Vec<u8>>; NAMES.len()] = [const { OnceLock::new() }; NAMES.len()];
    let file = &FILES[index];
    if let Some(data) = file.get() {
        return Ok(data);
    }
    let name = NAMES[index];
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let mut dir = std::path::Path::new(&root).join("app/views/submission_comments/fonts");
    if name.starts_with("NotoSans") {
        dir.push("noto_sans");
    }
    let data = std::fs::read(dir.join(format!("{name}.ttf")))
        .map_err(|e| Fallback::raised("Prawn::Errors::UnknownFont", e.to_string()))?;
    Ok(file.get_or_init(|| data))
}

struct Font {
    data: &'static [u8],
    face: Face<'static>,
    ids: GlyphRemapper,
    chars: BTreeMap<u16, (char, u16)>,
}

#[derive(Default)]
pub(super) struct Fonts {
    loaded: Vec<Font>,
    glyphs: HashMap<char, (usize, u16)>,
}

impl Fonts {
    pub(super) fn register(&mut self, text: &str) -> Result<(), Fallback> {
        for c in text.chars() {
            if c.is_ascii()
                || self.glyphs.contains_key(&c)
                || !encoding_rs::WINDOWS_1252
                    .encode(c.encode_utf8(&mut [0; 4]))
                    .2
            {
                continue;
            }
            for i in 0..NAMES.len() {
                if i == self.loaded.len() {
                    let data = font_data(i)?;
                    let face = Face::parse(data, 0).map_err(|e| {
                        Fallback::raised("Prawn::Errors::UnknownFont", e.to_string())
                    })?;
                    self.loaded.push(Font {
                        data,
                        face,
                        ids: GlyphRemapper::new(),
                        chars: BTreeMap::new(),
                    });
                }
                let font = &mut self.loaded[i];
                if let Some(glyph) = font.face.glyph_index(c) {
                    let id = font.ids.remap(glyph.0);
                    let advance = font.face.glyph_hor_advance(glyph).unwrap_or_default();
                    let width = u32::from(advance) * 1000 / u32::from(font.face.units_per_em());
                    font.chars.insert(id, (c, width as u16));
                    self.glyphs.insert(c, (i, id));
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn runs<'a>(
        &'a self,
        mut text: &'a str,
    ) -> impl Iterator<Item = (Option<usize>, &'a str)> {
        std::iter::from_fn(move || {
            let font = |c: char| self.glyphs.get(&c).map(|(i, _)| *i);
            let index = font(text.chars().next()?);
            let len = text.find(|c: char| font(c) != index).unwrap_or(text.len());
            let (head, rest) = text.split_at(len);
            text = rest;
            Some((index, head))
        })
    }

    pub(super) fn measure(&self, text: &str, size: f64, bold: bool) -> f64 {
        if text.is_ascii() {
            return super::measure_afm_width(text, size, bold);
        }
        self.runs(text)
            .map(|(index, run)| match index {
                None => super::measure_afm_width(run, size, bold),
                Some(i) => run
                    .chars()
                    .map(|c| f64::from(self.loaded[i].chars[&self.glyphs[&c].1].1) * size / 1000.0)
                    .sum(),
            })
            .sum()
    }

    pub(super) fn ascender(&self, text: &str) -> f64 {
        self.runs(text)
            .filter_map(|(index, _)| index)
            .map(|i| {
                let face = &self.loaded[i].face;
                (f64::from(face.typographic_ascender().unwrap_or(face.ascender())) * 1000.0
                    / f64::from(face.units_per_em()))
                .floor()
                    / 1000.0
            })
            .fold(super::HELV_ASCENDER_PER_PT, f64::max)
    }

    pub(super) fn tj(&self, text: &str) -> String {
        let mut out = String::from("[<");
        for c in text.chars() {
            let _ = write!(out, "{:04x}", self.glyphs[&c].1);
        }
        out.push_str(">]");
        out
    }

    pub(super) fn resources(&self, mut first: usize) -> String {
        let mut out = String::new();
        for (i, font) in self.loaded.iter().enumerate() {
            if !font.chars.is_empty() {
                let _ = writeln!(out, "/U{i} {first} 0 R");
                first += 5;
            }
        }
        out
    }

    pub(super) fn embed(
        &self,
        pdf: &mut Vec<u8>,
        offsets: &mut Vec<usize>,
    ) -> Result<(), Fallback> {
        for (i, font) in self.loaded.iter().enumerate() {
            if font.chars.is_empty() {
                continue;
            }
            let data = subsetter::subset(font.data, 0, &font.ids)
                .map_err(|e| Fallback::raised("Prawn::Errors::UnknownFont", e.to_string()))?;
            let name = format!("CANVAS+{}", NAMES[i]);
            let base = offsets.len() + 1;
            let mut object = |body: &str, stream: Option<&[u8]>| {
                offsets.push(pdf.len());
                let _ = writeln!(pdf, "{} 0 obj\n{body}", offsets.len());
                if let Some(bytes) = stream {
                    pdf.extend_from_slice(b"stream\n");
                    pdf.extend_from_slice(bytes);
                    pdf.extend_from_slice(b"\nendstream\n");
                }
                pdf.extend_from_slice(b"endobj\n");
            };
            let mut cmap = String::from(
                "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
            );
            let mut widths = String::new();
            for chunk in font.chars.iter().collect::<Vec<_>>().chunks(100) {
                let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
                for &(id, (c, width)) in chunk {
                    let _ = write!(widths, "{id} [{width}] ");
                    let _ = write!(cmap, "<{id:04X}> <");
                    for code in c.encode_utf16(&mut [0; 2]) {
                        let _ = write!(cmap, "{code:04X}");
                    }
                    cmap.push_str(">\n");
                }
                cmap.push_str("endbfchar\n");
            }
            cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
            let face = &font.face;
            let units = |v: i16| i32::from(v) * 1000 / i32::from(face.units_per_em());
            let b = face.global_bounding_box();
            let bbox = [b.x_min, b.y_min, b.x_max, b.y_max]
                .map(units)
                .map(|v| v.to_string())
                .join(" ");
            object(
                &format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
                    base + 1,
                    base + 2
                ),
                None,
            );
            object(
                &format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /CIDToGIDMap /Identity /W [{widths}] /FontDescriptor {} 0 R >>",
                    base + 3
                ),
                None,
            );
            object(
                &format!("<< /Length {} >>", cmap.len()),
                Some(cmap.as_bytes()),
            );
            object(
                &format!(
                    "<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [{bbox}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {} 0 R >>",
                    units(face.typographic_ascender().unwrap_or(face.ascender())),
                    units(face.typographic_descender().unwrap_or(face.descender())),
                    units(face.capital_height().unwrap_or(face.ascender())),
                    base + 4
                ),
                None,
            );
            object(
                &format!("<< /Length {0} /Length1 {0} >>", data.len()),
                Some(&data),
            );
        }
        Ok(())
    }
}
