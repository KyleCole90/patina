//! The part of `routes::courses::w16_b2_more` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/w16_b2_more.rs.



pub fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}
