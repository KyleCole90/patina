//! `Redcarpet::Markdown.new(Redcarpet::Render::HTML.new(opts)).render(text)`
//! with no extensions and no render flags, from the gem's own C core.

use std::ffi::CString;

unsafe extern "C" {
    fn rc_render_html(input: *const u8, len: usize, link_attrs: *const std::ffi::c_char, out_len: *mut usize) -> *mut u8;
    fn rc_render_html_flags(
        input: *const u8,
        len: usize,
        extensions: u32,
        render_flags: u32,
        link_attrs: *const std::ffi::c_char,
        out_len: *mut usize,
    ) -> *mut u8;
    fn rc_free(p: *mut u8);
}

pub const EXT_NO_INTRA_EMPHASIS: u32 = 1 << 0;
pub const EXT_TABLES: u32 = 1 << 1;
pub const EXT_FENCED_CODE: u32 = 1 << 2;
pub const EXT_AUTOLINK: u32 = 1 << 3;
pub const EXT_STRIKETHROUGH: u32 = 1 << 4;
pub const EXT_LAX_SPACING: u32 = 1 << 8;

pub const HTML_TOC: u32 = 1 << 6;

/// Renders `text` with Redcarpet markdown extensions and HTML render flags.
pub fn render_html_with_flags(
    text: &str,
    extensions: u32,
    render_flags: u32,
    link_attrs: &str,
) -> String {
    let attrs = CString::new(link_attrs).unwrap_or_default();
    let mut len = 0usize;
    unsafe {
        let p = rc_render_html_flags(
            text.as_ptr(),
            text.len(),
            extensions,
            render_flags,
            attrs.as_ptr(),
            &mut len,
        );
        if p.is_null() {
            return String::new();
        }
        let out = String::from_utf8_lossy(std::slice::from_raw_parts(p, len)).into_owned();
        rc_free(p);
        out
    }
}

/// Renders `text` using YARD's RedcarpetCompat options.
pub fn render_yard_markdown(text: &str) -> String {
    render_html_with_flags(
        text,
        EXT_AUTOLINK | EXT_FENCED_CODE | EXT_LAX_SPACING | EXT_TABLES | EXT_NO_INTRA_EMPHASIS,
        HTML_TOC,
        "",
    )
}

/// Renders `text`. Every link gets `link_attrs` appended verbatim, as
/// `link_attributes: { target: "_blank" }` writes ` target="_blank"`.
pub fn render_html(text: &str, link_attrs: &str) -> String {
    let attrs = CString::new(link_attrs).unwrap_or_default();
    let mut len = 0usize;
    // SAFETY: the shim reads `text` for `len` bytes and returns a malloc'd
    // buffer of `len` bytes (or NULL), which is freed below.
    unsafe {
        let p = rc_render_html(text.as_ptr(), text.len(), attrs.as_ptr(), &mut len);
        if p.is_null() {
            return String::new();
        }
        let out = String::from_utf8_lossy(std::slice::from_raw_parts(p, len)).into_owned();
        rc_free(p);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::render_html;

    #[test]
    fn renders_like_the_gem() {
        assert_eq!(render_html("Hello *there*", ""), "<p>Hello <em>there</em></p>\n");
        assert_eq!(
            render_html("[x](http://a.b)", " target=\"_blank\""),
            "<p><a href=\"http://a.b\" target=\"_blank\">x</a></p>\n"
        );
    }
}
