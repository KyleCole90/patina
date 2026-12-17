//! A SpeedGrader comment's uploaded file (`submissions#update` with
//! `attachments[n][uploaded_data]`): the assignment-context attachment
//! (`@assignment.attachments.new` + `Attachments::Storage.store_for_attachment`)
//! and the comment's `attachment_ids` and `cached_attachments`
//! (`attachments.map(&:attributes)` as YAML).

use canvas_core::yaml::{self, RubyValue as R, Time as YamlTime};
use chrono::{Datelike, NaiveDateTime, Timelike};
use sqlx::{PgPool, Row};

pub struct NewCommentFile<'a> {
    pub assignment_id: i64,
    pub root_account_id: i64,
    pub user_id: i64,
    pub filename: &'a str,
    pub display_name: &'a str,
    pub content_type: &'a str,
    pub uuid: &'a str,
    pub namespace: &'a str,
    pub size: i64,
    pub md5: &'a str,
    pub root_attachment_id: Option<i64>,
    pub now: NaiveDateTime,
}

/// The attachment row: no folder and no position, processed and available.
pub async fn insert(pool: &PgPool, a: &NewCommentFile<'_>) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, a.root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO attachments
            (context_type, context_id, root_account_id, user_id, filename, display_name, content_type, uuid,
             locked, file_state, workflow_state, category, namespace, size, md5, root_attachment_id,
             visibility_level, only_visible_to_overrides, modified_at, created_at, updated_at)
         VALUES ('Assignment', $1, $2, $3, $4, $5, $6, $7, false, 'available', 'processed', 'uncategorized', $8, $9, $10, $11,
                 'inherit', false, $12, $12, $12)
         RETURNING id",
    )
    .bind(scope.stored(a.assignment_id)?)
    .bind(scope.stored(a.root_account_id)?)
    .bind(scope.stored(a.user_id)?)
    .bind(a.filename)
    .bind(a.display_name)
    .bind(a.content_type)
    .bind(a.uuid)
    .bind(a.namespace)
    .bind(a.size)
    .bind(a.md5)
    .bind(scope.stored_opt(a.root_attachment_id)?)
    .bind(a.now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `attributes.to_yaml` for attachment rows, as `cached_attachments` stores
/// them: every column in table order, times as `ActiveSupport::TimeWithZone`s
/// sharing one `Etc/UTC` zone. `None` for a column type this doesn't model.
pub async fn attributes_yaml(pool: &PgPool, ids: &[i64]) -> Result<Option<String>, sqlx::Error> {
    let cols: Vec<(String, String)> = sqlx::query_as(
        "SELECT column_name::text, data_type::text FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'attachments' ORDER BY ordinal_position",
    )
    .fetch_all(pool)
    .await?;
    let select = cols.iter().map(|(c, _)| format!("a.\"{c}\"::text")).collect::<Vec<_>>().join(", ");
    let mut zone_anchor: Option<u32> = None;
    let mut next_anchor = 0;
    let mut items = Vec::new();
    for id in ids {
        let row = sqlx::query(&format!("SELECT {select} FROM public.attachments a WHERE a.id = $1"))
            .bind(id)
            .fetch_one(pool)
            .await?;
        let mut hash = Vec::new();
        for (i, (name, ty)) in cols.iter().enumerate() {
            let v: Option<String> = row.try_get(i)?;
            let value = match (v, ty.as_str()) {
                (None, _) => R::Nil,
                (Some(n), "bigint" | "integer" | "smallint") => match n.parse() {
                    Ok(i) => R::Int(i),
                    Err(_) => return Ok(None),
                },
                (Some(b), "boolean") => R::Bool(b == "true"),
                (Some(s), "character varying" | "text") => R::Str(s),
                (Some(s), "timestamp without time zone") => {
                    let Some(t) = parse_time(&s) else { return Ok(None) };
                    let zone = match zone_anchor {
                        Some(a) => R::Alias(a),
                        None => {
                            next_anchor += 1;
                            zone_anchor = Some(next_anchor);
                            R::Anchor(
                                next_anchor,
                                Box::new(R::Object {
                                    class: "ActiveSupport::TimeZone".into(),
                                    ivars: vec![(R::Str("name".into()), R::Str("Etc/UTC".into()))],
                                }),
                            )
                        }
                    };
                    R::Object {
                        class: "ActiveSupport::TimeWithZone".into(),
                        ivars: vec![
                            (R::Str("utc".into()), R::Time(t)),
                            (R::Str("zone".into()), zone),
                            (R::Str("time".into()), R::Time(t)),
                        ],
                    }
                }
                _ => return Ok(None),
            };
            hash.push((R::Str(name.clone()), value));
        }
        items.push(R::Hash(hash));
    }
    Ok(Some(yaml::encode_ruby(&R::Array(items))))
}

/// A timestamp column as text (`2026-11-23 12:00:00.123456`) as a UTC Ruby `Time`.
fn parse_time(s: &str) -> Option<YamlTime> {
    let t = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").ok()?;
    Some(YamlTime {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    })
}

/// `self["attachment_ids"] = ...` and `cached_attachments` on the new comment.
pub async fn attach(pool: &PgPool, comment_id: i64, ids: &[i64], cached: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    let __res = {
    let joined = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    sqlx::query("UPDATE submission_comments SET attachment_ids = $2, cached_attachments = $3 WHERE id = $1")
        .bind(scope.stored(comment_id)?)
        .bind(joined)
        .bind(cached)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
