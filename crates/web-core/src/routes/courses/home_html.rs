//! The part of `routes::courses::home_html` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/home_html.rs.



/// Ruby `Float#to_s` for scores: a whole number keeps one decimal.
pub fn ruby_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { format!("{f}") }
}
