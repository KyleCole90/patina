//! The part of `routes::submissions::canvadoc_links` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/canvadoc_links.rs.

use canvas_db::canvadoc_rows::CanvadocAttachment;
use minijinja::context;

/// `Canvadoc::DEFAULT_MIME_TYPES`.
pub const MIME_TYPES: &[&str] = &[
    "application/excel", "application/msword", "application/pdf", "application/postscript", "application/rtf",
    "application/mspowerpoint", "application/vnd.ms-excel", "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    "application/vnd.openxmlformats-officedocument.presentationml.template",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "application/vnd.oasis.opendocument.graphics", "application/vnd.oasis.opendocument.formula",
    "application/vnd.oasis.opendocument.presentation", "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.text", "application/vnd.sun.xml.writer", "application/vnd.sun.xml.impress",
    "application/vnd.sun.xml.calc", "text/rtf", "text/plain",
];

/// `Canvadoc::DEFAULT_SUBMISSION_MIME_TYPES`.
pub const SUBMISSION_MIME_TYPES: &[&str] = &[
    "application/excel", "application/msword", "application/pdf", "application/postscript", "application/rtf",
    "application/mspowerpoint", "application/vnd.ms-excel", "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    "application/vnd.openxmlformats-officedocument.presentationml.template",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "application/vnd.oasis.opendocument.graphics", "application/vnd.oasis.opendocument.formula",
    "application/vnd.oasis.opendocument.presentation", "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.text", "application/vnd.sun.xml.writer", "application/vnd.sun.xml.impress",
    "application/vnd.sun.xml.calc", "image/bmp", "image/jpeg", "image/jpg", "image/png", "image/tif", "image/tiff",
    "text/rtf", "text/plain",
];

/// `Canvadoc::IWORK_MIME_TYPES` (with `docviewer_enable_iwork_files`).
pub const IWORK_MIME_TYPES: &[&str] = &[
    "application/vnd.apple.pages", "application/vnd.apple.keynote", "application/vnd.apple.numbers",
    "application/x-iwork-keynote-sffkey", "application/x-iwork-pages-sffpages", "application/x-iwork-numbers-sffnumbers",
];

/// `URI::DEFAULT_PARSER.escape`: everything outside RFC 2396's unreserved and
/// reserved characters.
pub fn uri_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,[]".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `attachment.canvadocable?` once `Canvadocs.enabled?`; `iwork` is
/// `docviewer_enable_iwork_files`.
pub fn canvadocable(a: &CanvadocAttachment, iwork: bool) -> bool {
    let ct = a.content_type.as_deref().unwrap_or("");
    // `content_type_with_text_match`
    let ct = if ct.starts_with("text/") && ct != "text/html" { "text/plain" } else { ct };
    let list = if a.submission_folder { SUBMISSION_MIME_TYPES } else { MIME_TYPES };
    list.contains(&ct) || (iwork && IWORK_MIME_TYPES.contains(&ct))
}
