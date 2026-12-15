//! The part of `routes::outcomes_rubrics::outcomes_api` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/outcomes_api.rs.



pub fn ruby_to_f(s: &str) -> f64 {
    let s = s.trim();
    if s.is_empty() {
        return 0.0;
    }
    if let Ok(v) = s.parse::<f64>() {
        return v;
    }
    // Prefix float parse similar to Ruby String#to_f
    let mut end = 0;
    let bytes = s.as_bytes();
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end += 1;
    }
    let mut dot = false;
    while end < bytes.len() {
        match bytes[end] {
            b'0'..=b'9' => end += 1,
            b'.' if !dot => {
                dot = true;
                end += 1;
            }
            _ => break,
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}
