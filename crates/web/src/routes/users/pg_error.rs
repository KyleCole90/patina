//! `ActiveRecord::StatementInvalid` from a query Postgres rejects: the
//! `PG::Error#message` libpq builds (severity, message, and the `LINE n:`
//! context with its cursor, `reportErrorPosition` in `fe-protocol3.c`).

/// `PG::<Class>` for the SQLSTATEs the port issues on purpose.
pub(crate) fn pg_class(code: &str) -> Option<&'static str> {
    match code {
        "42703" => Some("PG::UndefinedColumn"),
        "42P01" => Some("PG::UndefinedTable"),
        _ => None,
    }
}

/// libpq's message for an error at 1-based character `position` of `query`.
pub(crate) fn libpq_message(severity: &str, message: &str, query: &str, position: Option<usize>) -> String {
    let mut out = format!("{severity}:  {message}\n");
    if let Some(pos) = position {
        out.push_str(&error_position(query, pos));
    }
    out
}

const DISPLAY_SIZE: usize = 60;
const MIN_RIGHT_CUT: usize = 10;

/// `reportErrorPosition` for single-width characters.
fn error_position(query: &str, position: usize) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_libpq_for_the_account_users_count() {
        let sql = r#"WITH "user_scope" AS (WITH inner_user_scope AS MATERIALIZED ( SELECT "user_account_associations"."user_id" FROM "public"."user_account_associations" WHERE "user_account_associations"."account_id" = 19221 UNION SELECT "pseudonyms"."user_id" FROM "public"."pseudonyms" WHERE "pseudonyms"."account_id" = 19221 ) SELECT user_id FROM inner_user_scope) SELECT COUNT(*) FROM "public"."users" INNER JOIN user_scope ON users.id = user_scope.user_id WHERE "users"."delete_me_frd" != TRUE"#;
        let pos = sql.find(r#""users"."delete_me_frd""#).unwrap() + 1;
        assert_eq!(
            libpq_message("ERROR", "column users.delete_me_frd does not exist", sql, Some(pos)),
            "ERROR:  column users.delete_me_frd does not exist\nLINE 1: ...user_scope ON users.id = user_scope.user_id WHERE \"users\".\"d...\n                                                             ^\n"
        );
    }
}
