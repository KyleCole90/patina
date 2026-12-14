//! `Redcarpet::Markdown.new(Redcarpet::Render::HTML.new(opts)).render(text)`
//! with no extensions and no render flags, from the gem's own C core.

use std::ffi::CString;

unsafe extern "C" {
    fn rc_render_html(input: *const u8, len: usize, link_attrs: *const std::ffi::c_char, out_len: *mut usize) -> *mut u8;
    fn rc_free(p: *mut u8);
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
