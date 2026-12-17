//! GroupAndMembershipImporter groups rows in CSV order, even when an
//! unresolvable user causes only the group or tag set to be created.
use super::{
    Call, Env, JobError, R,
    csv::{self, Row},
};
use canvas_db::groups_collab_store as db;
use canvas_jobs::{progress, ruby};
use chrono::NaiveDateTime;
use std::collections::{HashMap, HashSet};

struct Import {
    context: String,
    context_id: i64,
    account: i64,
    root: i64,
    category: Option<i64>,
    now: NaiveDateTime,
}

struct Line<'a> {
    headers: &'a Row,
    cells: &'a Row,
}
impl<'a> Line<'a> {
    fn get(&self, name: &str) -> Option<&'a str> {
        let i = self
            .headers
            .iter()
            .position(|h| h.as_deref() == Some(name))?;
        self.cells.get(i)?.as_deref()
    }
    fn id(&self, name: &str) -> Option<i64> {
        self.get(name)?.parse().ok()
    }
}

impl Import {
    async fn group(
        &self,
        tx: &mut sqlx::PgConnection,
        line: &Line<'_>,
    ) -> Result<Option<(i64, i64)>, JobError> {
        let id = line
            .id("canvas_group_id")
            .or_else(|| line.id("canvas_tag_id"));
        let sis = line.get("group_id").or_else(|| line.get("tag_id"));
        let name = line.get("group_name").or_else(|| line.get("tag_name"));
        if id.is_none() && sis.is_none() && name.is_none() {
            return Ok(None);
        }
        let tags = self.category.is_none();
        let group: Option<(i64, Option<i64>, String)> = sqlx::query_as(
            "SELECT id,group_category_id,workflow_state FROM groups
             WHERE (($1::bigint IS NOT NULL AND group_category_id=$1)
                OR ($1 IS NULL AND context_type='Course' AND context_id=$2 AND non_collaborative))
               AND (id=$3 OR sis_source_id=$4 OR (name=$5 AND ($1 IS NULL OR workflow_state<>'deleted')))
             ORDER BY (id=$3) DESC NULLS LAST,(sis_source_id=$4) DESC NULLS LAST,id LIMIT 1")
            .bind(self.category).bind(self.context_id).bind(id).bind(sis).bind(name)
            .fetch_optional(&mut *tx).await?;
        let mut category = self.category;
        let set_name = line.get("tag_set_name");
        if tags {
            category = sqlx::query_scalar(
                "SELECT id FROM group_categories WHERE context_type='Course' AND context_id=$1 AND non_collaborative
                 AND (id=$2 OR sis_source_id=$3 OR name=$4)
                 ORDER BY (id=$2) DESC NULLS LAST,(sis_source_id=$3) DESC NULLS LAST,id LIMIT 1")
                .bind(self.context_id).bind(line.id("canvas_tag_set_id")).bind(line.get("tag_set_id"))
                .bind(set_name).fetch_optional(&mut *tx).await?;
            category = category.or_else(|| group.as_ref().and_then(|g| g.1));
            if let Some(cat) = category {
                sqlx::query("UPDATE group_categories SET deleted_at=NULL,name=coalesce($2,name),updated_at=$3
                    WHERE id=$1 AND (deleted_at IS NOT NULL OR ($2 IS NOT NULL AND name IS DISTINCT FROM $2))")
                    .bind(cat).bind(set_name).bind(self.now).execute(&mut *tx).await?;
            } else if let Some(set) = if group.is_some() { set_name } else { name } {
                category = Some(
                    db::insert_group_category(
                        tx,
                        &db::NewGroupCategory {
                            context_type: "Course",
                            context_id: self.context_id,
                            name: set,
                            role: None,
                            self_signup: None,
                            self_signup_end_at: None,
                            group_limit: None,
                            auto_leader: None,
                            root_account_id: self.root,
                            sis_source_id: None,
                            non_collaborative: true,
                            now: self.now,
                        },
                    )
                    .await?
                    .id,
                );
            }
        }
        let Some(category) = category else {
            return Ok(None);
        };
        if let Some((gid, old, state)) = group {
            if state == "deleted" || old != Some(category) {
                sqlx::query("UPDATE groups SET workflow_state='available',group_category_id=$2,updated_at=$3 WHERE id=$1")
                    .bind(gid).bind(category).bind(self.now).execute(&mut *tx).await?;
                db::touch_context(tx, &self.context, self.context_id, self.now).await?;
            }
            return Ok(Some((gid, category)));
        }
        let Some(name) = name else {
            return Ok(None);
        };
        let group = db::insert_group(
            tx,
            &db::NewGroup {
                name,
                description: None,
                context_type: &self.context,
                context_id: self.context_id,
                account_id: self.account,
                root_account_id: self.root,
                group_category_id: Some(category),
                join_level: "invitation_only",
                is_public: false,
                max_membership: None,
                storage_quota: None,
                sis_source_id: None,
                non_collaborative: tags,
                uuid: &canvas_web_core::file_store::generate_uuid(),
                now: self.now,
            },
        )
        .await?;
        db::touch_context(tx, &self.context, self.context_id, self.now).await?;
        Ok(Some((group.id, category)))
    }

    async fn student(
        &self,
        tx: &mut sqlx::PgConnection,
        line: &Line<'_>,
    ) -> Result<Option<i64>, JobError> {
        Ok(sqlx::query_scalar(
            "WITH candidates AS (
                SELECT $1::bigint AS uid, 1 AS priority
                UNION ALL (SELECT user_id,2 FROM pseudonyms WHERE account_id=$2 AND workflow_state='active' AND sis_user_id=$3 ORDER BY id LIMIT 1)
                UNION ALL (SELECT user_id,3 FROM pseudonyms WHERE account_id=$2 AND workflow_state='active' AND lower(unique_id)=lower($4) ORDER BY id LIMIT 1)
            ) SELECT uid FROM candidates WHERE EXISTS (
                SELECT 1 FROM enrollments e JOIN courses c ON e.course_id=c.id
                WHERE e.user_id=uid AND e.type='StudentEnrollment' AND e.workflow_state NOT IN ('deleted','rejected')
                AND CASE WHEN $5='Course' THEN e.course_id=$6 ELSE c.account_id=$6 END
            ) ORDER BY priority LIMIT 1")
            .bind(line.id("canvas_user_id")).bind(self.root).bind(line.get("user_id")).bind(line.get("login_id"))
            .bind(&self.context).bind(self.context_id).fetch_optional(tx).await?)
    }

    async fn persist(
        &self,
        env: &Env<'_>,
        tx: &mut sqlx::PgConnection,
        members: &mut Vec<(i64, Vec<i64>)>,
    ) -> Result<(), JobError> {
        let available = canvas_web_core::notifications_w21::group_context_available(
            env.pool,
            &self.context,
            self.context_id,
            self.now,
        )
        .await?;
        let notification =
            canvas_db::notify_store::notification_by_name(env.pool, "New Context Group Membership")
                .await?;
        let shard = ruby::shard_id_from_default(canvas_db::default_shard_id(env.pool).await?);
        for (group, users) in members.drain(..) {
            let mut inserted = Vec::with_capacity(users.len());
            for uid in users {
                let uuid = canvas_web_core::file_store::generate_uuid();
                let row = db::insert_group_membership(
                    tx, group, uid, "accepted", false, self.root, &uuid, self.now,
                )
                .await?;
                inserted.push((uid, row.id));
            }
            if available {
                inserted.sort_unstable();
                for (uid, id) in inserted {
                    let job = ruby::group_membership_notification(
                        id,
                        uid,
                        self.context_id,
                        self.root,
                        notification.as_ref().map(|n| n.id),
                        shard,
                    );
                    ruby::enqueue(tx, &job.job, &job.opts, self.now)
                        .await
                        .map_err(|e| JobError::new(format!("{e:?}")))?;
                }
            }
        }
        Ok(())
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Missing group import"));
    };
    let [R::ActiveRecord { id: pid, .. }] = call.args.as_slice() else {
        return Err(JobError::new("Missing group import progress"));
    };
    let (file,category,context,context_id,account,root):(i64,Option<i64>,String,i64,i64,i64)=sqlx::query_as(
        "SELECT i.attachment_id,i.group_category_id,coalesce(g.context_type,'Course'),coalesce(g.context_id,i.course_id),
                coalesce(c.account_id,g.context_id),coalesce(c.root_account_id,g.root_account_id)
         FROM group_and_membership_importers i LEFT JOIN group_categories g ON g.id=i.group_category_id
         LEFT JOIN courses c ON c.id=coalesce(i.course_id,g.context_id) AND coalesce(g.context_type,'Course')='Course'
         WHERE i.id=$1")
        .bind(id).fetch_one(env.pool).await?;
    let now = env.now();
    let import = Import {
        context,
        context_id,
        account,
        root,
        category,
        now,
    };
    let rows = csv::load(env, file).await;
    let mut tx = env.pool.begin().await?;
    let mut users = HashSet::new();
    let mut members: Vec<(i64, Vec<i64>)> = Vec::new();
    let mut indices: HashMap<i64, usize> = HashMap::new();
    let mut count = 0;
    let mut error = None;
    match rows {
        Ok(rows) if !rows.is_empty() => {
            for (i, cells) in rows.iter().skip(1).enumerate() {
                let line = Line {
                    headers: &rows[0],
                    cells,
                };
                let Some((group, cat)) = import.group(&mut tx, &line).await? else {
                    continue;
                };
                let Some(uid) = import.student(&mut tx, &line).await? else {
                    continue;
                };
                if !users.insert(uid) {
                    continue;
                }
                let old:Vec<i64>=sqlx::query_scalar(
                    "UPDATE group_memberships SET workflow_state='deleted',updated_at=$3 WHERE user_id=$1
                     AND group_id IN (SELECT id FROM groups WHERE group_category_id=$2)
                     AND workflow_state<>'deleted' RETURNING group_id")
                    .bind(uid).bind(cat).bind(now).fetch_all(&mut *tx).await?;
                db::touch_groups(&mut tx, &old, now).await?;
                if !old.is_empty() {
                    sqlx::query("UPDATE users SET updated_at=$2 WHERE id=$1")
                        .bind(uid)
                        .bind(now)
                        .execute(&mut *tx)
                        .await?;
                }
                let idx = *indices.entry(group).or_insert_with(|| {
                    members.push((group, Vec::new()));
                    members.len() - 1
                });
                members[idx].1.push(uid);
                if i != 0 && i % 1000 == 0 {
                    count += members.len();
                    import.persist(env, &mut tx, &mut members).await?;
                    indices.clear();
                }
            }
            count += members.len();
            import.persist(env, &mut tx, &mut members).await?;
        }
        Err(e) => {
            error = Some(if e.message.contains("utf-8") {
                "Invalid UTF-8"
            } else {
                "Malformed CSV"
            })
        }
        _ => {}
    }
    let message=serde_json::json!({"type":"import_groups","groups":count,"users":users.len(),"error":error}).to_string();
    progress::set_message(&mut tx, *pid, &message, now).await?;
    if error.is_some() {
        progress::fire(&mut tx, *pid, progress::Event::Fail, now).await?;
    }
    sqlx::query(
        "UPDATE group_and_membership_importers SET workflow_state=$2,updated_at=$3 WHERE id=$1",
    )
    .bind(id)
    .bind(if error.is_some() {
        "failed"
    } else {
        "completed"
    })
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
