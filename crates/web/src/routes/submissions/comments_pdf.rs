//! `GET /submissions/{submission_id}/comments` (`SubmissionCommentsController#index`).
//!
//! Renders the Prawn-compatible PDF 1.3 document of a submission's comments
//! (`app/views/submission_comments/index.pdf.prawn`). Enforces the same
//! `anonymize_students?` guard and `manage_grades | view_all_grades` permission
//! check as Rails.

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
    serve_web(app, req, false, move |call| {
        index_pdf_action(call, submission_id, lang)
    })
    .await
}

fn page_dimensions(page_size: &str) -> Option<(f64, f64)> {
    match page_size.to_ascii_uppercase().as_str() {
        "LETTER" => Some((612.0, 792.0)),
        "A4" => Some((595.28, 841.89)),
        "LEGAL" => Some((612.0, 1008.0)),
        _ => None,
    }
}

fn is_printable_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b) || b == b'\n' || b == b'\r' || b == b'\t')
}

/// Strip simple HTML tags to plain text (matches Canvas `html_to_text` for plain comments).
fn simple_html_to_text(s: &str) -> Option<String> {
    if s.contains('<') || s.contains('&') {
        // Delegate HTML entity/Nokogiri conversion to Rails for exact parity
        return None;
    }
    Some(s.to_string())
}

fn format_full_timestamp_utc(dt: NaiveDateTime) -> String {
    // Matches Canvas `datetime_string(dt, :full)` in UTC, e.g. "Jan 15, 2025 at 12pm" or "12:05pm"
    let month = dt.format("%b");
    let day = dt.format("%-d");
    let year = dt.format("%Y");
    let hour12 = dt.format("%-I");
    let ampm = dt.format("%P");
    if dt.format("%M").to_string() == "00" {
        format!("{month} {day}, {year} at {hour12}{ampm}")
    } else {
        let min = dt.format("%M");
        format!("{month} {day}, {year} at {hour12}:{min}{ampm}")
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
    let bytes = s.as_bytes();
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
    let bytes = s.as_bytes();
    let mut total: i64 = 0;
    for i in 0..bytes.len() {
        let b = bytes[i];
        if (32..=126).contains(&b) {
            total += widths[(b - 32) as usize] as i64;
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

struct PdfLine {
    x: f64,
    y: f64,
    size: f64,
    bold_prefix: Option<String>,
    text: String,
    draft: Option<String>,
}

fn build_prawn_pdf(page_w: f64, page_h: f64, lines: &[PdfLine]) -> Vec<u8> {
    let mut stream = String::from("q\n\n");
    let mut uses_bold = false;
    for (idx, l) in lines.iter().enumerate() {
        let ys = fmt_pdf_f(l.y);
        let tail = if idx + 1 == lines.len() && l.draft.is_none() {
            "\n\n"
        } else {
            "\n\n\n"
        };
        if let Some(ref bp) = l.bold_prefix {
            uses_bold = true;
            let _ = write!(
                stream,
                "BT\n{} {ys} Td\n/F2.0 {} Tf\n{} TJ\nET\n\n\n",
                fmt_pdf_f(l.x),
                l.size,
                format_tj(bp, true)
            );
            let adv = measure_afm_width(bp, l.size, true);
            let _ = write!(
                stream,
                "BT\n{} {ys} Td\n/F1.0 {} Tf\n{} TJ\nET{tail}",
                fmt_pdf_f(l.x + adv),
                l.size,
                format_tj(&l.text, false)
            );
        } else {
            let _ = write!(
                stream,
                "BT\n{} {ys} Td\n/F1.0 {} Tf\n{} TJ\nET{tail}",
                fmt_pdf_f(l.x),
                l.size,
                format_tj(&l.text, false)
            );
        }
        if let Some(ref dr) = l.draft {
            let _ = write!(
                stream,
                "1 0 0 rg\nBT\n{} {ys} Td\n/F1.0 {} Tf\n{} TJ\nET\n0 0 0 rg\n\n",
                fmt_pdf_f(l.x + 12.0),
                l.size,
                format_tj(dr, false)
            );
        }
    }
    stream.push_str("Q\n");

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
    push_obj(&mut pdf, &mut offsets, 3, "<< /Count 1\n/Kids [5 0 R]\n/Type /Pages\n>>");
    let obj4 = format!("<< /Length {}\n>>\nstream\n{stream}\nendstream", stream.len());
    push_obj(&mut pdf, &mut offsets, 4, &obj4);

    let font_res = if uses_bold {
        "/F1.0 6 0 R\n/F2.0 7 0 R\n"
    } else {
        "/F1.0 6 0 R\n"
    };
    let box_str = format!("[0 0 {} {}]", page_w as i64, page_h as i64);
    let obj5 = format!(
        "<< /ArtBox {box_str}\n/BleedBox {box_str}\n/Contents 4 0 R\n/CropBox {box_str}\n\
         /MediaBox {box_str}\n/Parent 3 0 R\n/Resources << /Font << {font_res}>>\n\
         /ProcSet [/PDF /Text /ImageB /ImageC /ImageI]\n>>\n/TrimBox {box_str}\n/Type /Page\n>>"
    );
    push_obj(&mut pdf, &mut offsets, 5, &obj5);
    push_obj(
        &mut pdf,
        &mut offsets,
        6,
        "<< /BaseFont /Helvetica\n/Encoding /WinAnsiEncoding\n/Subtype /Type1\n/Type /Font\n>>",
    );
    if uses_bold {
        push_obj(
            &mut pdf,
            &mut offsets,
            7,
            "<< /BaseFont /Helvetica-Bold\n/Encoding /WinAnsiEncoding\n/Subtype /Type1\n/Type /Font\n>>",
        );
    }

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
    pdf
}

async fn index_pdf_action(
    call: Call,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let Some(sub_id) = parse_local_id(&raw_sub_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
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
        return Err(Fallback("submission_comments#index unknown page_size"));
    };

    let comments = sdb::list_submission_comments_for_pdf(pool, sub_id).await?;
    // For multi-page or non-ASCII/HTML comments, let Prawn render with fallback fonts/wrapping
    if comments.len() > 40 {
        return Err(Fallback("submission_comments#index multi-page pdf"));
    }

    let assignment_line = format!("Assignment: {}", info.assignment_title.as_deref().unwrap_or(""));
    let course_line = format!("Course: {}", info.course_name.as_deref().unwrap_or(""));
    let student_line = match info.student_name.as_deref() {
        Some(n) => format!("Student: {n}"),
        None => "Student: N/A".into(),
    };
    let score_line = fmt_score(info.score);
    let account_line = format!("Account: {}", info.account_name.as_deref().unwrap_or(""));

    for s in [&assignment_line, &course_line, &student_line, &score_line, &account_line] {
        if !is_printable_ascii(s) || s.len() > 90 {
            return Err(Fallback("submission_comments#index non-ascii or wrapped header"));
        }
    }

    let mut lines = vec![
        PdfLine { x: 36.0, y: page_h - 49.642, size: 19.0, bold_prefix: None, text: assignment_line, draft: None },
        PdfLine { x: 36.0, y: page_h - 63.708, size: 8.0, bold_prefix: None, text: course_line, draft: None },
        PdfLine { x: 36.0, y: page_h - 72.956, size: 8.0, bold_prefix: None, text: student_line, draft: None },
        PdfLine { x: 36.0, y: page_h - 82.204, size: 8.0, bold_prefix: None, text: score_line, draft: None },
        PdfLine { x: 36.0, y: page_h - 91.452, size: 8.0, bold_prefix: None, text: account_line, draft: None },
    ];

    let mut y = page_h - 105.7;
    let mut current_author: Option<i64> = None;
    for cm in &comments {
        let body_raw = cm.comment.as_deref().unwrap_or("");
        let Some(body_txt) = simple_html_to_text(body_raw) else {
            return Err(Fallback("submission_comments#index html comment"));
        };
        let author_name = cm.author_name.as_deref().unwrap_or("");
        if !is_printable_ascii(&body_txt)
            || !is_printable_ascii(author_name)
            || body_txt.contains('\n')
            || body_txt.len() + author_name.len() > 80
        {
            return Err(Fallback("submission_comments#index wrapped or non-ascii comment"));
        }
        let ts = format!("({})", format_full_timestamp_utc(cm.created_at));
        let full_body = if cm.draft {
            format!("{body_txt} (draft) {ts}")
        } else {
            format!("{body_txt} {ts}")
        };
        if cm.author_id.is_none() || cm.author_id != current_author {
            lines.push(PdfLine {
                x: 36.0,
                y,
                size: 8.0,
                bold_prefix: Some(author_name.to_string()),
                text: format!(": {full_body}"),
                draft: None,
            });
            current_author = cm.author_id;
        } else {
            lines.push(PdfLine {
                x: 46.0,
                y,
                size: 8.0,
                bold_prefix: None,
                text: full_body,
                draft: None,
            });
        }
        y -= 9.52;
        if y < 40.0 {
            return Err(Fallback("submission_comments#index page overflow"));
        }
    }

    let bytes = build_prawn_pdf(page_w, page_h, &lines);
    let mut res = Response::new(axum::body::Body::from(bytes));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf; charset=utf-8"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    Ok(res)
}
