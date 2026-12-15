//! `GET /submissions/{submission_id}/comments` (`SubmissionCommentsController#index`).
//!
//! Renders the Prawn-compatible PDF 1.3 document of a submission's comments
//! (`app/views/submission_comments/index.pdf.prawn`). Enforces the same
//! `anonymize_students?` guard and `manage_grades | view_all_grades` permission
//! check as Rails.

#[path = "comment_fonts.rs"]
mod fonts;
use fonts::Fonts;
use std::fmt::Write as _;
use std::io::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;

use super::super::courses::{Outcome, accept_language, english, unauthorized};
use super::super::grading_content::serve_web;
use super::{SubPerm, parse_local_id};
use crate::AppState;
use crate::api::{ApiError, Call, Fallback};

pub(super) async fn index_pdf(
    State(app): State<AppState>,
    Path(submission_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let pdf = req.headers().get(header::ACCEPT).is_some_and(|v| v == "application/pdf");
    let mut res = serve_web(app, req, false, move |call| {
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            no_context: true,
            ..Default::default()
        });
        index_pdf_action(call, submission_id, lang)
    }).await;
    if pdf && res.status().is_redirection() {
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf; charset=utf-8"));
    }
    res
}

fn page_dimensions(page_size: &str) -> Option<(f64, f64)> {
    match page_size.to_ascii_uppercase().as_str() {
        "LETTER" => Some((612.0, 792.0)),
        "A4" => Some((595.28, 841.89)),
        "LEGAL" => Some((612.0, 1008.0)),
        "TABLOID" => Some((792.0, 1224.0)),
        "EXECUTIVE" => Some((521.86, 756.0)),
        "A3" => Some((841.89, 1190.55)),
        "A5" => Some((419.53, 595.28)),
        _ => None,
    }
}

fn fmt_score(score: Option<f64>) -> String {
    match score {
        None => "Score: N/A".into(),
        Some(v) => {
            if (v - v.round()).abs() < 1e-9 {
                format!("Score: {:.1}", v)
            } else {
                format!("Score: {v}")
            }
        }
    }
}

fn format_full_timestamp_utc(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    use chrono::Datelike;
    // Matches Canvas `datetime_string(dt, :full)` in UTC, omitting year when same as `now.year()`
    let month = dt.format("%b");
    let day = dt.format("%-d");
    let hour12 = dt.format("%-I");
    let ampm = dt.format("%P");
    let date_part = if dt.year() == now.year() {
        format!("{month} {day}")
    } else {
        format!("{month} {day}, {}", dt.format("%Y"))
    };
    if dt.format("%M").to_string() == "00" {
        format!("{date_part} at {hour12}{ampm}")
    } else {
        let min = dt.format("%M");
        format!("{date_part} at {hour12}:{min}{ampm}")
    }
}

const HELV_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

const HELV_BOLD_WIDTHS: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 278, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 278, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

const HELV_KERNS: &[((u8, u8), i16)] = &[
    ((65, 67), -30), ((65, 71), -30), ((65, 79), -30), ((65, 81), -30), ((65, 84), -120),
    ((65, 85), -50), ((65, 86), -70), ((65, 87), -50), ((65, 89), -100), ((65, 117), -30),
    ((65, 118), -40), ((65, 119), -40), ((65, 121), -40), ((66, 85), -10), ((66, 44), -20),
    ((66, 46), -20), ((67, 44), -30), ((67, 46), -30), ((68, 65), -40), ((68, 86), -70),
    ((68, 87), -40), ((68, 89), -90), ((68, 44), -70), ((68, 46), -70), ((70, 65), -80),
    ((70, 97), -50), ((70, 44), -150), ((70, 101), -30), ((70, 111), -30), ((70, 46), -150),
    ((70, 114), -45), ((74, 65), -20), ((74, 97), -20), ((74, 44), -30), ((74, 46), -30),
    ((74, 117), -20), ((75, 79), -50), ((75, 101), -40), ((75, 111), -40), ((75, 117), -30),
    ((75, 121), -50), ((76, 84), -110), ((76, 86), -110), ((76, 87), -70), ((76, 89), -140),
    ((76, 39), -160), ((76, 121), -30), ((79, 65), -20), ((79, 84), -40), ((79, 86), -50),
    ((79, 87), -30), ((79, 88), -60), ((79, 89), -70), ((79, 44), -40), ((79, 46), -40),
    ((80, 65), -120), ((80, 97), -40), ((80, 44), -180), ((80, 101), -50), ((80, 111), -50),
    ((80, 46), -180), ((81, 85), -10), ((82, 79), -20), ((82, 84), -30), ((82, 85), -40),
    ((82, 86), -50), ((82, 87), -30), ((82, 89), -50), ((83, 44), -20), ((83, 46), -20),
    ((84, 65), -120), ((84, 79), -40), ((84, 97), -120), ((84, 58), -20), ((84, 44), -120),
    ((84, 101), -120), ((84, 45), -140), ((84, 111), -120), ((84, 46), -120), ((84, 114), -120),
    ((84, 59), -20), ((84, 117), -120), ((84, 119), -120), ((84, 121), -120), ((85, 65), -40),
    ((85, 44), -40), ((85, 46), -40), ((86, 65), -80), ((86, 71), -40), ((86, 79), -40),
    ((86, 97), -70), ((86, 58), -40), ((86, 44), -125), ((86, 101), -80), ((86, 45), -80),
    ((86, 111), -80), ((86, 46), -125), ((86, 59), -40), ((86, 117), -70), ((87, 65), -50),
    ((87, 79), -20), ((87, 97), -40), ((87, 44), -80), ((87, 101), -30), ((87, 45), -40),
    ((87, 111), -30), ((87, 46), -80), ((87, 117), -30), ((87, 121), -20), ((89, 65), -110),
    ((89, 79), -85), ((89, 97), -140), ((89, 58), -60), ((89, 44), -140), ((89, 101), -140),
    ((89, 45), -140), ((89, 105), -20), ((89, 111), -140), ((89, 46), -140), ((89, 59), -60),
    ((89, 117), -110), ((97, 118), -20), ((97, 119), -20), ((97, 121), -30), ((98, 98), -10),
    ((98, 44), -40), ((98, 108), -20), ((98, 46), -40), ((98, 117), -20), ((98, 118), -20),
    ((98, 121), -20), ((99, 44), -15), ((99, 107), -20), ((44, 39), -100), ((101, 44), -15),
    ((101, 46), -15), ((101, 118), -30), ((101, 119), -20), ((101, 120), -30), ((101, 121), -20),
    ((102, 97), -30), ((102, 44), -30), ((102, 101), -30), ((102, 111), -30), ((102, 46), -30),
    ((102, 39), 50), ((103, 114), -10), ((104, 121), -30), ((107, 101), -20), ((107, 111), -20),
    ((109, 117), -10), ((109, 121), -15), ((110, 117), -10), ((110, 118), -20), ((110, 121), -15),
    ((111, 44), -40), ((111, 46), -40), ((111, 118), -15), ((111, 119), -15), ((111, 120), -30),
    ((111, 121), -30), ((112, 44), -35), ((112, 46), -35), ((112, 121), -30), ((46, 39), -100),
    ((96, 96), -57), ((39, 100), -50), ((39, 39), -57), ((39, 114), -50), ((39, 115), -50),
    ((114, 97), -10), ((114, 58), 30), ((114, 44), -50), ((114, 105), 15), ((114, 107), 15),
    ((114, 108), 15), ((114, 109), 25), ((114, 110), 25), ((114, 112), 30), ((114, 46), -50),
    ((114, 59), 30), ((114, 116), 40), ((114, 117), 15), ((114, 118), 30), ((114, 121), 30),
    ((115, 44), -15), ((115, 46), -15), ((115, 119), -30), ((118, 97), -25), ((118, 44), -80),
    ((118, 101), -25), ((118, 111), -25), ((118, 46), -80), ((119, 97), -15), ((119, 44), -60),
    ((119, 101), -10), ((119, 111), -10), ((119, 46), -60), ((120, 101), -30), ((121, 97), -20),
    ((121, 44), -100), ((121, 101), -20), ((121, 111), -20), ((121, 46), -100), ((122, 101), -15),
    ((122, 111), -15),
];

const HELV_BOLD_KERNS: &[((u8, u8), i16)] = &[
    ((65, 67), -40), ((65, 71), -50), ((65, 79), -40), ((65, 81), -40), ((65, 84), -90),
    ((65, 85), -50), ((65, 86), -80), ((65, 87), -60), ((65, 89), -110), ((65, 117), -30),
    ((65, 118), -40), ((65, 119), -30), ((65, 121), -30), ((66, 65), -30), ((66, 85), -10),
    ((68, 65), -40), ((68, 86), -40), ((68, 87), -40), ((68, 89), -70), ((68, 44), -30),
    ((68, 46), -30), ((70, 65), -80), ((70, 97), -20), ((70, 44), -100), ((70, 46), -100),
    ((74, 65), -20), ((74, 44), -20), ((74, 46), -20), ((74, 117), -20), ((75, 79), -30),
    ((75, 101), -15), ((75, 111), -35), ((75, 117), -30), ((75, 121), -40), ((76, 84), -90),
    ((76, 86), -110), ((76, 87), -80), ((76, 89), -120), ((76, 39), -140), ((76, 121), -30),
    ((79, 65), -50), ((79, 84), -40), ((79, 86), -50), ((79, 87), -50), ((79, 88), -50),
    ((79, 89), -70), ((79, 44), -40), ((79, 46), -40), ((80, 65), -100), ((80, 97), -30),
    ((80, 44), -120), ((80, 101), -30), ((80, 111), -40), ((80, 46), -120), ((81, 85), -10),
    ((81, 44), 20), ((81, 46), 20), ((82, 79), -20), ((82, 84), -20), ((82, 85), -20),
    ((82, 86), -50), ((82, 87), -40), ((82, 89), -50), ((84, 65), -90), ((84, 79), -40),
    ((84, 97), -80), ((84, 58), -40), ((84, 44), -80), ((84, 101), -60), ((84, 45), -120),
    ((84, 111), -80), ((84, 46), -80), ((84, 114), -80), ((84, 59), -40), ((84, 117), -90),
    ((84, 119), -60), ((84, 121), -60), ((85, 65), -50), ((85, 44), -30), ((85, 46), -30),
    ((86, 65), -80), ((86, 71), -50), ((86, 79), -50), ((86, 97), -60), ((86, 58), -40),
    ((86, 44), -120), ((86, 101), -50), ((86, 45), -80), ((86, 111), -90), ((86, 46), -120),
    ((86, 59), -40), ((86, 117), -60), ((87, 65), -60), ((87, 79), -20), ((87, 97), -40),
    ((87, 58), -10), ((87, 44), -80), ((87, 101), -35), ((87, 45), -40), ((87, 111), -60),
    ((87, 46), -80), ((87, 59), -10), ((87, 117), -45), ((87, 121), -20), ((89, 65), -110),
    ((89, 79), -70), ((89, 97), -90), ((89, 58), -50), ((89, 44), -100), ((89, 101), -80),
    ((89, 111), -100), ((89, 46), -100), ((89, 59), -50), ((89, 117), -100), ((97, 103), -10),
    ((97, 118), -15), ((97, 119), -15), ((97, 121), -20), ((98, 108), -10), ((98, 117), -20),
    ((98, 118), -20), ((98, 121), -20), ((99, 104), -10), ((99, 107), -20), ((99, 108), -20),
    ((99, 121), -10), ((44, 39), -120), ((100, 100), -10), ((100, 118), -15), ((100, 119), -15),
    ((100, 121), -15), ((101, 44), 10), ((101, 46), 20), ((101, 118), -15), ((101, 119), -15),
    ((101, 120), -15), ((101, 121), -15), ((102, 44), -10), ((102, 101), -10), ((102, 111), -20),
    ((102, 46), -10), ((102, 39), 30), ((103, 101), 10), ((103, 103), -10), ((104, 121), -20),
    ((107, 111), -15), ((108, 119), -15), ((108, 121), -15), ((109, 117), -20), ((109, 121), -30),
    ((110, 117), -10), ((110, 118), -40), ((110, 121), -20), ((111, 118), -20), ((111, 119), -15),
    ((111, 120), -30), ((111, 121), -20), ((112, 121), -15), ((46, 39), -120), ((96, 96), -46),
    ((39, 100), -80), ((39, 108), -20), ((39, 39), -46), ((39, 114), -40), ((39, 115), -60),
    ((39, 118), -20), ((114, 99), -20), ((114, 44), -60), ((114, 100), -20), ((114, 103), -15),
    ((114, 45), -20), ((114, 111), -20), ((114, 46), -60), ((114, 113), -20), ((114, 115), -15),
    ((114, 116), 20), ((114, 118), 10), ((114, 121), 10), ((115, 119), -15), ((118, 97), -20),
    ((118, 44), -80), ((118, 111), -30), ((118, 46), -80), ((119, 44), -40), ((119, 111), -20),
    ((119, 46), -40), ((120, 101), -10), ((121, 97), -30), ((121, 44), -80), ((121, 101), -10),
    ((121, 111), -25), ((121, 46), -80), ((122, 101), 10),
];

fn afm_kern(table: &[((u8, u8), i16)], a: u8, b: u8) -> i16 {
    table.iter().find(|&&(p, _)| p == (a, b)).map_or(0, |&(_, k)| k)
}

fn format_tj(s: &str, bold: bool) -> String {
    let kerns = if bold { HELV_BOLD_KERNS } else { HELV_KERNS };
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(s);
    let mut out = String::from("[<");
    for i in 0..bytes.len() {
        let _ = write!(out, "{:02x}", bytes[i]);
        if i + 1 < bytes.len() {
            let k = afm_kern(kerns, bytes[i], bytes[i + 1]);
            if k != 0 {
                let _ = write!(out, "> {} <", -k);
            }
        }
    }
    out.push_str(">]");
    out
}

fn measure_afm_width(s: &str, size: f64, bold: bool) -> f64 {
    let widths = if bold { &HELV_BOLD_WIDTHS } else { &HELV_WIDTHS };
    let kerns = if bold { HELV_BOLD_KERNS } else { HELV_KERNS };
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(s);
    let mut total: i64 = 0;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if (32..=126).contains(&b) {
            total += widths[(b - 32) as usize] as i64;
        } else if b >= 128 {
            total += match b {
                0x85 | 0x89 | 0x97 => 1000,
                0x91 | 0x92 => if bold { 278 } else { 222 },
                0x93 | 0x94 => if bold { 500 } else { 333 },
                0xa0 => 278,
                0xc0..=0xc5 | 0xc8..=0xcb | 0xd1 => if bold { 722 } else { 667 },
                0xcc..=0xcf => 278,
                0xd2..=0xd6 => 778,
                0xec..=0xef => if bold { 278 } else { 222 },
                0xf1..=0xf6 | 0xf9..=0xfc if bold => 611,
                _ => 556,
            };
        }
        if i + 1 < bytes.len() {
            total += afm_kern(kerns, b, bytes[i + 1]) as i64;
        }
    }
    (total as f64) * size / 1000.0
}

fn fmt_pdf_f(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0');
    if s.ends_with('.') {
        format!("{s}0")
    } else {
        s.to_string()
    }
}

fn html_to_text_simple(raw: &str) -> String {
    // Strip tags & decode common HTML entities, matching Canvas `html_to_text`
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Preserve `<` followed by whitespace (index.pdf.prawn placeholder)
            if i + 1 < bytes.len() && bytes[i + 1].is_ascii_whitespace() {
                out.push('<');
                i += 1;
                continue;
            }
            if let Some(rel_end) = raw[i + 1..].find('>') {
                let tag = raw[i + 1..i + 1 + rel_end].trim().to_ascii_lowercase();
                if tag == "br" || tag == "br/" || tag == "br /" || tag == "/p" || tag == "/div" || tag == "/li" {
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\n');
                    }
                }
                i += 1 + rel_end + 1;
                continue;
            }
        }
        if bytes[i] == b'&' {
            if let Some(rel_semi) = raw[i + 1..].find(';') {
                if rel_semi <= 10 {
                    let ent = &raw[i + 1..i + 1 + rel_semi];
                    let decoded = match ent {
                        "amp" => Some("&"),
                        "lt" => Some("<"),
                        "gt" => Some(">"),
                        "quot" => Some("\""),
                        "apos" | "#39" | "#x27" => Some("'"),
                        "nbsp" => Some(" "),
                        _ => None,
                    };
                    if let Some(d) = decoded {
                        out.push_str(d);
                        i += 1 + rel_semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim_end_matches('\n').to_string()
}

#[derive(Clone, Debug)]
struct PdfSpan {
    text: String,
    bold: bool,
    red: bool,
}

#[derive(Clone, Debug)]
struct PdfLine {
    x: f64,
    y: f64,
    size: f64,
    spans: Vec<PdfSpan>,
}

const HELV_LINE_HEIGHT_PER_PT: f64 = 1.156;
const HELV_ASCENDER_PER_PT: f64 = 0.718;

fn layout_wrapped_spans(
    fonts: &Fonts,
    spans: &[PdfSpan],
    x: f64,
    max_width: f64,
    size: f64,
    page_h: f64,
    y: &mut f64,
    pages: &mut Vec<Vec<PdfLine>>,
) {
    let line_h = size * HELV_LINE_HEIGHT_PER_PT;
    let margin_bottom = 36.0;
    let top_baseline = page_h - 36.0 - size * HELV_ASCENDER_PER_PT;

    // Flatten spans into words/newlines keeping style
    let mut tokens: Vec<(String, bool, bool)> = Vec::new();
    for sp in spans {
        for (pi, para) in sp.text.split('\n').enumerate() {
            if pi > 0 {
                tokens.push(("\n".into(), sp.bold, sp.red));
            }
            let mut cur = String::new();
            for ch in para.chars() {
                if ch == ' ' {
                    if !cur.is_empty() {
                        tokens.push((std::mem::take(&mut cur), sp.bold, sp.red));
                    }
                    tokens.push((" ".into(), sp.bold, sp.red));
                } else {
                    cur.push(ch);
                }
            }
            if !cur.is_empty() {
                tokens.push((cur, sp.bold, sp.red));
            }
        }
    }

    let mut cur_spans: Vec<PdfSpan> = Vec::new();
    let mut cur_w: f64 = 0.0;

    let flush_line = |cur_spans: &mut Vec<PdfSpan>,
                      cur_w: &mut f64,
                      y: &mut f64,
                      pages: &mut Vec<Vec<PdfLine>>| {
        // Trim trailing spaces on the last span
        while let Some(last) = cur_spans.last_mut() {
            let trimmed = last.text.trim_end_matches(' ');
            if trimmed.is_empty() {
                cur_spans.pop();
            } else {
                if trimmed.len() != last.text.len() {
                    last.text = trimmed.to_string();
                }
                break;
            }
        }
        let ascent = cur_spans.iter().map(|sp| fonts.ascender(&sp.text)).fold(HELV_ASCENDER_PER_PT, f64::max);
        let extra = size * (ascent - HELV_ASCENDER_PER_PT);
        *y -= extra;
        if *y < margin_bottom {
            pages.push(Vec::new());
            *y = top_baseline - extra;
        }
        if !cur_spans.is_empty() {
            pages.last_mut().unwrap().push(PdfLine {
                x,
                y: *y,
                size,
                spans: std::mem::take(cur_spans),
            });
        }
        *y -= line_h;
        *cur_w = 0.0;
    };

    for (tok, bold, red) in tokens {
        if tok == "\n" {
            flush_line(&mut cur_spans, &mut cur_w, y, pages);
            continue;
        }
        if tok == " " && cur_spans.is_empty() {
            continue;
        }
        let add_w = if let Some(last) = cur_spans.last() {
            if last.bold == bold && last.red == red {
                let mut combined = last.text.clone();
                combined.push_str(&tok);
                fonts.measure(&combined, size, bold) - fonts.measure(&last.text, size, bold)
            } else {
                fonts.measure(&tok, size, bold)
            }
        } else {
            fonts.measure(&tok, size, bold)
        };

        if cur_w + add_w > max_width + 1e-6 && !cur_spans.is_empty() && tok != " " {
            flush_line(&mut cur_spans, &mut cur_w, y, pages);
        }
        if tok == " " && cur_spans.is_empty() {
            continue;
        }
        if let Some(last) = cur_spans.last_mut() {
            if last.bold == bold && last.red == red {
                let prev_w = fonts.measure(&last.text, size, bold);
                last.text.push_str(&tok);
                let new_w = fonts.measure(&last.text, size, bold);
                cur_w += new_w - prev_w;
                continue;
            }
        }
        cur_w += fonts.measure(&tok, size, bold);
        cur_spans.push(PdfSpan { text: tok, bold, red });
    }
    if !cur_spans.is_empty() {
        flush_line(&mut cur_spans, &mut cur_w, y, pages);
    }
}

fn build_prawn_pdf_pages(fonts: &Fonts, page_w: f64, page_h: f64, pages: &[Vec<PdfLine>]) -> Result<Vec<u8>, Fallback> {
    let mut uses_bold = false;
    let mut streams: Vec<String> = Vec::with_capacity(pages.len());
    for page_lines in pages {
        let mut stream = String::from("q\n\n");
        for (idx, l) in page_lines.iter().enumerate() {
            let ys = fmt_pdf_f(l.y);
            let mut x_cur = l.x;
            for (sidx, sp) in l.spans.iter().enumerate() {
                if sp.bold {
                    uses_bold = true;
                }
                let is_very_last = idx + 1 == page_lines.len() && sidx + 1 == l.spans.len();
                let tail = if is_very_last { "\n\n" } else { "\n\n\n" };
                if sp.red {
                    stream.push_str("1 0 0 rg\n");
                }
                let mut runs = fonts.runs(&sp.text).peekable();
                while let Some((index, text)) = runs.next() {
                    let (font, tj) = match index {
                        Some(i) => (format!("/U{i}"), fonts.tj(text)),
                        None => (if sp.bold { "/F2.0" } else { "/F1.0" }.to_owned(), format_tj(text, sp.bold)),
                    };
                    let _ = write!(stream, "BT\n{} {ys} Td\n{font} {} Tf\n{tj} TJ\nET", fmt_pdf_f(x_cur), l.size);
                    x_cur += fonts.measure(text, l.size, sp.bold);
                    if runs.peek().is_some() {
                        stream.push_str("\n\n\n");
                    }
                }
                if sp.red {
                    stream.push_str("\n0 0 0 rg");
                }
                stream.push_str(tail);
            }
        }
        stream.push_str("Q\n");
        streams.push(stream);
    }

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.3\n%\xff\xff\xff\xff\n");
    let mut offsets: Vec<usize> = Vec::new();
    let push_obj = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, num: usize, body: &str| {
        offs.push(buf.len());
        let _ = write!(buf, "{num} 0 obj\n{body}\nendobj\n");
    };

    push_obj(
        &mut pdf,
        &mut offsets,
        1,
        "<< /Creator <feff0050007200610077006e>\n/Producer <feff0050007200610077006e>\n>>",
    );
    push_obj(&mut pdf, &mut offsets, 2, "<< /Pages 3 0 R\n/Type /Catalog\n>>");

    // Layout: for 1 page, match exact object numbering 4=content, 5=page, 6=F1, 7=F2
    let n_pages = pages.len();
    let f1_num = 4 + 2 * n_pages;
    let f2_num = f1_num + 1;
    let kids: Vec<String> = (0..n_pages).map(|i| format!("{} 0 R", 4 + 2 * i + 1)).collect();
    push_obj(
        &mut pdf,
        &mut offsets,
        3,
        &format!("<< /Count {n_pages}\n/Kids [{}]\n/Type /Pages\n>>", kids.join(" ")),
    );

    let mut font_res = if uses_bold {
        format!("/F1.0 {f1_num} 0 R\n/F2.0 {f2_num} 0 R\n")
    } else {
        format!("/F1.0 {f1_num} 0 R\n")
    };
    font_res.push_str(&fonts.resources(f2_num + usize::from(uses_bold)));
    let box_str = format!("[0 0 {} {}]", page_w as i64, page_h as i64);

    for (i, stream) in streams.iter().enumerate() {
        let content_num = 4 + 2 * i;
        let page_num = content_num + 1;
        let cobj = format!("<< /Length {}\n>>\nstream\n{stream}\nendstream", stream.len());
        push_obj(&mut pdf, &mut offsets, content_num, &cobj);
        let pobj = format!(
            "<< /ArtBox {box_str}\n/BleedBox {box_str}\n/Contents {content_num} 0 R\n/CropBox {box_str}\n\
             /MediaBox {box_str}\n/Parent 3 0 R\n/Resources << /Font << {font_res}>>\n\
             /ProcSet [/PDF /Text /ImageB /ImageC /ImageI]\n>>\n/TrimBox {box_str}\n/Type /Page\n>>"
        );
        push_obj(&mut pdf, &mut offsets, page_num, &pobj);
    }

    push_obj(
        &mut pdf,
        &mut offsets,
        f1_num,
        "<< /BaseFont /Helvetica\n/Encoding /WinAnsiEncoding\n/Subtype /Type1\n/Type /Font\n>>",
    );
    if uses_bold {
        push_obj(
            &mut pdf,
            &mut offsets,
            f2_num,
            "<< /BaseFont /Helvetica-Bold\n/Encoding /WinAnsiEncoding\n/Subtype /Type1\n/Type /Font\n>>",
        );
    }

    fonts.embed(&mut pdf, &mut offsets)?;
    let xref_pos = pdf.len();
    let size = offsets.len() + 1;
    let _ = writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ");
    for off in &offsets {
        let _ = writeln!(pdf, "{off:010} 00000 n ");
    }
    let _ = write!(
        pdf,
        "trailer\n<< /Info 1 0 R\n/Root 2 0 R\n/Size {size}\n>>\nstartxref\n{xref_pos}\n%%EOF\n"
    );
    Ok(pdf)
}

async fn index_pdf_action(call: Call, raw_sub_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let Some(viewer) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let pool = call.ctx.app.db.default_pool();
    let sub_id = parse_local_id(&raw_sub_id)?;
    let Some(info) = sdb::find_submission_comments_pdf_info(pool, sub_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if info.anonymize_students {
        return Ok(unauthorized(&call));
    }

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(info.course_id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(info.course_id)];
            let me = Some(UserId(viewer));
            p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let page_size = call.params.get("page_size").filter(|s| !s.is_empty()).unwrap_or("LETTER");
    let Some((page_w, page_h)) = page_dimensions(page_size) else {
        return Err(Fallback::raised(
            "PDF::Core::Errors::UnknownPageSize",
            format!("Unknown page size: {page_size}"),
        ));
    };

    let comments = sdb::list_submission_comments_for_pdf(pool, sub_id).await?;

    let assignment_line = format!("Assignment: {}", info.assignment_title.as_deref().unwrap_or(""));
    let course_line = format!("Course: {}", info.course_name.as_deref().unwrap_or(""));
    let student_line = match info.student_name.as_deref() {
        Some(n) => format!("Student: {n}"),
        None => "Student: N/A".into(),
    };
    let score_line = fmt_score(info.score);
    let account_line = format!("Account: {}", info.account_name.as_deref().unwrap_or(""));

    let mut prepared: Vec<(Option<i64>, String, String, bool, NaiveDateTime)> = Vec::with_capacity(comments.len());
    let mut fonts = Fonts::default();
    for line in [&assignment_line, &course_line, &student_line, &score_line, &account_line] {
        fonts.register(line)?;
    }
    for cm in &comments {
        let body_txt = html_to_text_simple(cm.comment.as_deref().unwrap_or(""));
        let author_name = cm.author_name.as_deref().unwrap_or("").to_string();
        fonts.register(&body_txt)?;
        fonts.register(&author_name)?;
        prepared.push((cm.author_id, author_name, body_txt, cm.draft, cm.created_at));
    }

    let max_w = page_w - 72.0;
    let mut pages: Vec<Vec<PdfLine>> = vec![Vec::new()];
    let mut y = page_h - 36.0 - 19.0 * HELV_ASCENDER_PER_PT;
    layout_wrapped_spans(
        &fonts,
        &[PdfSpan { text: assignment_line, bold: false, red: false }],
        36.0,
        max_w,
        19.0,
        page_h,
        &mut y,
        &mut pages,
    );
    // Match Prawn cursor transition from 19pt heading line to 8pt metadata block
    // (`layout_wrapped_spans` already advanced `y` down by `19.0 * HELV_LINE_HEIGHT_PER_PT`).
    y = y + (19.0 * HELV_ASCENDER_PER_PT) - (8.0 * HELV_ASCENDER_PER_PT);
    for hdr in [course_line, student_line, score_line, account_line] {
        layout_wrapped_spans(
            &fonts,
            &[PdfSpan { text: hdr, bold: false, red: false }],
            36.0,
            max_w,
            8.0,
            page_h,
            &mut y,
            &mut pages,
        );
    }
    y -= 5.0;

    let now_pdf = call.ctx.clock.now_naive();
    let mut current_author: Option<i64> = None;
    for (author_id, author_name, body_txt, draft, created_at) in prepared {
        let ts = format!("({})", format_full_timestamp_utc(created_at, now_pdf));
        let mut spans = Vec::new();
        let x = if author_id.is_none() || author_id != current_author {
            current_author = author_id;
            spans.push(PdfSpan { text: author_name, bold: true, red: false });
            spans.push(PdfSpan { text: format!(": {body_txt}"), bold: false, red: false });
            36.0
        } else {
            spans.push(PdfSpan { text: body_txt, bold: false, red: false });
            46.0
        };
        if draft {
            spans.push(PdfSpan { text: " (draft)".into(), bold: false, red: true });
        }
        spans.push(PdfSpan { text: format!(" {ts}"), bold: false, red: false });
        layout_wrapped_spans(&fonts, &spans, x, page_w - 36.0 - x, 8.0, page_h, &mut y, &mut pages);
    }

    let bytes = build_prawn_pdf_pages(&fonts, page_w, page_h, &pages)?;
    let mut res = Response::new(axum::body::Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf; charset=utf-8"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    Ok(res)
}
