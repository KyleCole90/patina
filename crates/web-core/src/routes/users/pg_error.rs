//! The part of `routes::users::pg_error` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/pg_error.rs.

pub fn pg_class(code: &str) -> Option<&'static str> {
    match code {
        "42703" => Some("PG::UndefinedColumn"),
        "42P01" => Some("PG::UndefinedTable"),
        _ => None,
    }
}

/// libpq's message for an error at 1-based character `position` of `query`.
pub fn libpq_message(severity: &str, message: &str, query: &str, position: Option<usize>) -> String {
    let mut out = format!("{severity}:  {message}\n");
    if let Some(pos) = position {
        out.push_str(&error_position(query, pos));
    }
    out
}

pub const DISPLAY_SIZE: usize = 60;
pub const MIN_RIGHT_CUT: usize = 10;

/// `reportErrorPosition` for single-width characters.
pub fn error_position(query: &str, position: usize) -> String {
    let chars: Vec<char> = query.chars().map(|c| if c == '\t' { ' ' } else { c }).collect();
    let cno = chars.len();
    let loc = position.saturating_sub(1).min(cno);
    // screen index of each char, and the line holding loc
    let mut line = 1;
    let mut ibeg = 0;
    let mut iend = cno;
    let mut i = 0;
    while i < cno {
        if chars[i] == '\n' || chars[i] == '\r' {
            if i < loc {
                line += 1;
                let crlf = chars[i] == '\r' && i + 1 < cno && chars[i + 1] == '\n';
                ibeg = i + 1 + usize::from(crlf);
                if crlf {
                    i += 1;
                }
            } else {
                iend = i;
                break;
            }
        }
        i += 1;
    }
    let (mut beg_trunc, mut end_is_partial) = (false, false);
    if iend - ibeg > DISPLAY_SIZE {
        if ibeg + DISPLAY_SIZE >= loc + MIN_RIGHT_CUT {
            while iend - ibeg > DISPLAY_SIZE {
                iend -= 1;
            }
            end_is_partial = true;
        } else {
            while loc + MIN_RIGHT_CUT < iend {
                iend -= 1;
                end_is_partial = true;
            }
            while iend - ibeg > DISPLAY_SIZE {
                ibeg += 1;
                beg_trunc = true;
            }
        }
    }
    let mut prefix = format!("LINE {line}: ");
    if beg_trunc {
        prefix.push_str("...");
    }
    let mut out = prefix.clone();
    out.extend(&chars[ibeg..iend]);
    if end_is_partial {
        out.push_str("...");
    }
    out.push('\n');
    out.push_str(&" ".repeat(prefix.chars().count() + loc - ibeg));
    out.push_str("^\n");
    out
}
