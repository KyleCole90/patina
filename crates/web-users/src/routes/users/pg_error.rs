//! `ActiveRecord::StatementInvalid` from a query Postgres rejects: the
//! `PG::Error#message` libpq builds (severity, message, and the `LINE n:`
//! context with its cursor, `reportErrorPosition` in `fe-protocol3.c`).

/// `PG::<Class>` for the SQLSTATEs the port issues on purpose.
pub use canvas_web_core::routes::users::pg_error::*;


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
