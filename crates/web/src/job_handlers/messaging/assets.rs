use super::{Call, Env, JobError, R, Y, record, streams, yaml};
use canvas_db::{
    assignment_versions as attrs, graphql_wave7 as stream, submission_callbacks,
    submissions_grading,
};
use canvas_web_core::routes::graphql;

type Attributes = Vec<(String, Y)>;

fn set(fields: &mut Attributes, key: &str, value: Y) {
    if let Some((_, old)) = fields.iter_mut().find(|(k, _)| k == key) {
        *old = value;
    } else {
        fields.push((key.into(), value));
    }
}

async fn context_name(env: &Env<'_>, kind: &str, id: i64) -> Result<String, JobError> {
    let sql = match kind {
        "Course" => "SELECT course_code FROM courses WHERE id=$1",
        "Group" => "SELECT name FROM groups WHERE id=$1",
        "Account" => "SELECT name FROM accounts WHERE id=$1",
        _ => return Ok(String::new()),
    };
    Ok(sqlx::query_scalar::<_, Option<String>>(sql)
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .flatten()
        .unwrap_or_default())
}

async fn author(env: &Env<'_>, fields: &Attributes) -> Result<Y, JobError> {
    let Some(uid) = fields
        .iter()
        .find(|(k, _)| k == "user_id")
        .and_then(|(_, v)| v.as_i64())
    else {
        return Ok(Y::Nil);
    };
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT COALESCE(short_name,name) FROM users WHERE id=$1",
    )
    .bind(uid)
    .fetch_optional(env.pool)
    .await?
    .flatten()
    .map_or(Y::Nil, Y::Str))
}

async fn fields(env: &Env<'_>, table: &'static str, id: i64) -> Result<Attributes, JobError> {
    Ok(attrs::load_table_attrs(env.pool, table, id)
        .await
        .map_err(|e| JobError::new(format!("stream {table}: {e:?}")))?
        .into_attributes())
}

fn serialize(fields: Attributes) -> String {
    attrs::stream_item_yaml(fields, "Etc/UTC", |t| t)
}

pub(super) fn recipients(args: &[R]) -> Result<Vec<i64>, JobError> {
    let [R::Array(users)] = args else {
        return Err(JobError::new("expected stream recipient list"));
    };
    let mut ids = Vec::new();
    for user in users {
        match user {
            R::Nil => continue,
            R::Int(id) => ids.push(*id),
            R::Str(id) => ids.push(
                id.parse()
                    .map_err(|_| JobError::new("invalid stream user"))?,
            ),
            _ => ids.push(record(user, "User")?),
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub(super) async fn assessment(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(&call.receiver, "AssessmentRequest")?;
    let row: Option<(i64, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT ar.assessor_id,c.id,c.course_code FROM assessment_requests ar
         LEFT JOIN submissions s ON ar.asset_type='Submission' AND s.id=ar.asset_id
         LEFT JOIN courses c ON c.id=s.course_id WHERE ar.id=$1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    let (assessor, course, code) = row.ok_or_else(|| JobError::not_found("AssessmentRequest"))?;
    let users = if call.method == "create_stream_items" {
        vec![assessor]
    } else {
        recipients(&call.args)?
    };
    let mut data = fields(env, "assessment_requests", id).await?;
    if course.is_some() {
        set(
            &mut data,
            "context_short_name",
            Y::Str(code.unwrap_or_default()),
        );
    }
    let name = author(env, &data).await?;
    set(&mut data, "type", Y::Str("AssessmentRequest".into()));
    set(&mut data, "user_short_name", name);
    let encoded = serialize(data);
    for user in &users {
        canvas_db::rubric_assessments_extra::upsert_assessment_request_stream_item(
            env.pool,
            id,
            course,
            *user,
            &encoded,
            env.now(),
        )
        .await?;
    }
    streams::invalidate(env.local, users, course.map(|_| "Course".into()), course).await
}

pub(super) async fn shared(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let (class, table, serialized, query) = if call.tag == "Collaboration#create_stream_items" {
        (
            "Collaboration",
            "collaborations",
            "data",
            "SELECT u.id,u.name,COALESCE(u.short_name,u.name) FROM collaborators p JOIN users u ON p.user_id=u.id WHERE p.collaboration_id=$1 ORDER BY p.id",
        )
    } else {
        (
            "WebConference",
            "web_conferences",
            "settings",
            "SELECT u.id,u.name,COALESCE(u.short_name,u.name) FROM web_conference_participants p JOIN users u ON p.user_id=u.id WHERE p.web_conference_id=$1 ORDER BY p.id",
        )
    };
    let id = record(&call.receiver, class)?;
    let mut data = fields(env, table, id).await?;
    let get = |key: &str| data.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    if get("workflow_state").and_then(Y::as_str) == Some("deleted") {
        return Ok(());
    }
    let ctx = get("context_type")
        .and_then(Y::as_str)
        .unwrap_or_default()
        .to_owned();
    let cid = get("context_id")
        .and_then(Y::as_i64)
        .ok_or_else(|| JobError::new("missing stream context"))?;
    let mut ids: Vec<_> = get("user_id").and_then(Y::as_i64).into_iter().collect();
    let subtype = get("type").and_then(Y::as_str).unwrap_or(class).to_owned();
    if let Some(raw) = get(serialized).and_then(Y::as_str) {
        let value =
            yaml::decode(raw).map_err(|e| JobError::new(format!("stream {class}: {e:?}")))?;
        set(&mut data, serialized, value);
    }
    let people: Vec<(i64, Option<String>, Option<String>)> =
        sqlx::query_as(query).bind(id).fetch_all(env.pool).await?;
    let users = people
        .into_iter()
        .map(|(uid, name, short)| {
            ids.push(uid);
            Y::Hash(vec![
                (Y::Str("id".into()), Y::Int(uid)),
                (Y::Str("name".into()), name.map_or(Y::Nil, Y::Str)),
                (Y::Str("short_name".into()), short.map_or(Y::Nil, Y::Str)),
            ])
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let name = author(env, &data).await?;
    set(&mut data, "users", Y::Array(users));
    set(
        &mut data,
        "context_short_name",
        Y::Str(context_name(env, &ctx, cid).await?),
    );
    set(&mut data, "type", Y::Str(subtype));
    set(&mut data, "user_short_name", name);
    save(env, class, id, Some(ctx), Some(cid), data, ids).await
}

async fn save(
    env: &Env<'_>,
    class: &str,
    id: i64,
    ctx: Option<String>,
    cid: Option<i64>,
    data: Attributes,
    ids: Vec<i64>,
) -> Result<(), JobError> {
    let item = stream::save_stream_item(
        env.pool,
        class,
        id,
        ctx.as_deref(),
        cid,
        &serialize(data),
        env.now(),
    )
    .await?;
    let mut tx = env.pool.begin().await?;
    sqlx::query("DELETE FROM stream_item_instances WHERE stream_item_id=$1 AND user_id=ANY($2)")
        .bind(item)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO stream_item_instances(stream_item_id,user_id,hidden,workflow_state,context_type,context_id)
       SELECT $1,uid,false,NULL,$3,$4 FROM unnest($2::bigint[]) uid")
       .bind(item).bind(&ids).bind(&ctx).bind(cid).execute(&mut *tx).await?;
    sqlx::query("UPDATE users SET updated_at=$1 WHERE id IN (SELECT id FROM users WHERE id=ANY($2) ORDER BY id FOR NO KEY UPDATE SKIP LOCKED)")
        .bind(env.now()).bind(&ids).execute(&mut *tx).await?;
    tx.commit().await?;
    streams::invalidate(env.local, ids, ctx, cid).await
}

pub(super) async fn submission(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(&call.receiver, "Submission")?;
    let users = recipients(&call.args)?;
    if users.is_empty() {
        return Ok(());
    }
    let sub = submissions_grading::load_submission_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Submission"))?;
    submission_callbacks::generate_for_recipients(env.pool, &sub, &[], &users, None, env.now())
        .await?;
    streams::invalidate(env.local, users, Some("Course".into()), Some(sub.course_id)).await
}

pub(super) async fn mention(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row:Option<(i64,i64)>=sqlx::query_as("SELECT discussion_entry_id,user_id FROM mentions WHERE id=$1 AND workflow_state IS DISTINCT FROM 'deleted'").bind(id).fetch_optional(env.pool).await?;
    let Some((entry, user)) = row else {
        return Ok(());
    };
    entry_data(env, entry, Some(user)).await
}

async fn entry_data(env: &Env<'_>, id: i64, recipient: Option<i64>) -> Result<(), JobError> {
    let (topic,title,initial,kind,ctx):(i64,Option<String>,bool,String,i64)=sqlx::query_as(
      "SELECT t.id,t.title,COALESCE(t.require_initial_post OR root.require_initial_post,false),t.context_type,t.context_id FROM discussion_entries e
       JOIN discussion_topics t ON t.id=e.discussion_topic_id LEFT JOIN discussion_topics root ON root.id=t.root_topic_id WHERE e.id=$1")
       .bind(id).fetch_one(env.pool).await?;
    let mut data = fields(env, "discussion_entries", id).await?;
    if initial {
        let users = stream::topic_user_ids_who_have_posted_and_admins(
            env.pool,
            topic,
            (kind == "Course").then_some(ctx),
        )
        .await?;
        set(
            &mut data,
            "user_ids_that_can_see_responses",
            Y::Array(users.into_iter().map(Y::Int).collect()),
        );
    }
    if let Some((_, Y::Str(body))) = data.iter_mut().find(|(key, _)| key == "message") {
        if let Some((offset, _)) = body.char_indices().nth(4096) {
            body.truncate(offset);
        }
    }
    set(&mut data, "title", title.map_or(Y::Nil, Y::Str));
    let name = author(env, &data).await?;
    if !matches!(name, Y::Nil) {
        set(&mut data, "user_short_name", name.clone());
    }
    set(
        &mut data,
        "context_short_name",
        Y::Str(context_name(env, &kind, ctx).await?),
    );
    set(&mut data, "type", Y::Str("DiscussionEntry".into()));
    set(&mut data, "user_short_name", name);
    let encoded = serialize(data);
    if let Some(user) = recipient {
        let state:Option<String>=sqlx::query_scalar("SELECT workflow_state FROM discussion_entry_participants WHERE discussion_entry_id=$1 AND user_id=$2 ORDER BY id LIMIT 1")
            .bind(id).bind(user).fetch_optional(env.pool).await?;
        let states =
            std::collections::HashMap::from([(user, state.unwrap_or_else(|| "unread".into()))]);
        stream::upsert_discussion_entry_stream_item(
            env.pool,
            id,
            &kind,
            ctx,
            &encoded,
            &[user],
            &states,
            env.now(),
        )
        .await?;
        streams::invalidate(env.local, vec![user], Some(kind), Some(ctx)).await?;
    } else {
        update(env, id, "DiscussionEntry", &encoded).await?;
    }
    Ok(())
}

async fn update(env: &Env<'_>, id: i64, kind: &str, data: &str) -> Result<(), JobError> {
    sqlx::query("UPDATE stream_items SET data=$3,updated_at=$4 WHERE asset_id=$1 AND asset_type=$2 AND data IS DISTINCT FROM $3")
        .bind(id).bind(kind).bind(data).bind(env.now()).execute(env.pool).await?;
    Ok(())
}

pub(super) async fn delete(
    env: &Env<'_>,
    call: &Call,
    root: &[R],
    asset: &[R],
) -> Result<(), JobError> {
    let [R::Str(kind), R::Int(id)] = root else {
        return Err(JobError::new("invalid root stream asset"));
    };
    let row:Option<(i64,Option<String>,Option<i64>)>=sqlx::query_as("SELECT id,context_type,context_id FROM stream_items WHERE asset_type=$1 AND asset_id=$2 ORDER BY id LIMIT 1")
        .bind(kind).bind(id).fetch_optional(env.pool).await?;
    let Some((item, context, cid)) = row else {
        return Ok(());
    };
    // A removed child changes the root's summary. Its existing recipients
    // and read states must survive that refresh.
    if root != asset {
        let exists = match kind.as_str() {
            "Conversation" => "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=$1)",
            "DiscussionTopic" => {
                "SELECT EXISTS(SELECT 1 FROM discussion_topics WHERE id=$1 AND workflow_state<>'deleted')"
            }
            "DiscussionEntry" => {
                "SELECT EXISTS(SELECT 1 FROM discussion_entries WHERE id=$1 AND workflow_state IS DISTINCT FROM 'deleted')"
            }
            "Submission" => {
                "SELECT EXISTS(SELECT 1 FROM submissions WHERE id=$1 AND workflow_state<>'deleted')"
            }
            _ => return Err(JobError::new("unknown stream parent")),
        };
        if sqlx::query_scalar::<_, bool>(exists)
            .bind(id)
            .fetch_one(env.pool)
            .await?
        {
            match kind.as_str() {
                "Conversation" => return super::regenerate(env, *id).await,
                "DiscussionEntry" => return entry_data(env, *id, None).await,
                "DiscussionTopic" => {
                    let short = context_name(
                        env,
                        context.as_deref().unwrap_or_default(),
                        cid.unwrap_or_default(),
                    )
                    .await?;
                    graphql::regenerate_topic_stream_item(
                        env.pool,
                        *id,
                        &short,
                        // The job loads the topic from the database.
                        graphql::StreamTimes::Loaded,
                        env.now(),
                    )
                    .await?;
                    return Ok(());
                }
                _ => {
                    let sub = submissions_grading::load_submission_by_id(env.pool, *id)
                        .await?
                        .ok_or_else(|| JobError::not_found("Submission"))?;
                    let (data, _) =
                        submission_callbacks::stream_data(env.pool, &sub, &[], sub.course_id)
                            .await?;
                    return update(env, *id, kind, &data).await;
                }
            }
        }
    }
    let mut tx = env.pool.begin().await?;
    let users: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM stream_item_instances WHERE stream_item_id=$1 RETURNING user_id",
    )
    .bind(item)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM stream_items WHERE id=$1")
        .bind(item)
        .execute(&mut *tx)
        .await?;
    invalidate_removed(env, call, tx, users, context, cid, false).await
}

pub(super) async fn invalidate_removed(
    env: &Env<'_>,
    call: &Call,
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    users: Vec<i64>,
    context: Option<String>,
    cid: Option<i64>,
    always_queue: bool,
) -> Result<(), JobError> {
    if (always_queue || users.len() > 100) && !env.local {
        let job = super::RubyJob::PerformableMethod(
            super::PerformableMethod::on_class(
                "StreamItemCache",
                "invalidate_all_recent_stream_items",
            )
            .args(vec![
                R::Array(users.into_iter().map(R::Int).collect()),
                context.map_or(R::Nil, R::Str),
                cid.map_or(R::Nil, R::Int),
            ]),
        );
        let opts = super::RubyOptions {
            priority: canvas_jobs::queue::priority::LOW,
            shard_id: call.shard_id,
            ..Default::default()
        };
        super::ruby::enqueue(&mut tx, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("invalidate stream: {e:?}")))?;
        tx.commit().await?;
        Ok(())
    } else {
        tx.commit().await?;
        streams::invalidate(env.local, users, context, cid).await
    }
}

pub(super) async fn message(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    use canvas_db::notify_store;
    let mut data = fields(env, "messages", id).await?;
    let get = |name: &str| data.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    if get("to").and_then(Y::as_str) != Some("dashboard")
        || !get("notification_name")
            .and_then(Y::as_str)
            .is_some_and(|v| notify_store::FEED_TYPES.contains(&v))
        || get("workflow_state").and_then(Y::as_str) == Some("deleted")
    {
        return Ok(());
    }
    let Some(uid) = get("user_id").and_then(Y::as_i64) else {
        return Ok(());
    };
    let category = if let Some(n) = get("notification_id").and_then(Y::as_i64) {
        sqlx::query_scalar::<_, Option<String>>("SELECT category FROM notifications WHERE id=$1")
            .bind(n)
            .fetch_optional(env.pool)
            .await?
            .flatten()
    } else {
        None
    };
    // StreamItem#generate_data only assigns the enclosing context when
    // Message.context isn't itself a context (e.g. a course).
    let query = match get("context_type").and_then(Y::as_str) {
        Some("Assignment") => Some("SELECT context_type,context_id FROM assignments WHERE id=$1"),
        Some("Submission") => Some("SELECT 'Course',course_id FROM submissions WHERE id=$1"),
        Some("DiscussionEntry") => Some(
            "SELECT t.context_type,t.context_id FROM discussion_entries e JOIN discussion_topics t ON e.discussion_topic_id=t.id WHERE e.id=$1",
        ),
        Some("DiscussionTopic") => {
            Some("SELECT context_type,context_id FROM discussion_topics WHERE id=$1")
        }
        Some("Mention") => Some(
            "SELECT t.context_type,t.context_id FROM mentions m JOIN discussion_entries e ON m.discussion_entry_id=e.id JOIN discussion_topics t ON e.discussion_topic_id=t.id WHERE m.id=$1",
        ),
        Some("AssignmentOverride") => Some(
            "SELECT a.context_type,a.context_id FROM assignment_overrides o JOIN assignments a ON o.assignment_id=a.id WHERE o.id=$1",
        ),
        _ => None,
    };
    let context = if let Some(sql) = query {
        sqlx::query_as::<_, (String, i64)>(sql)
            .bind(get("context_id").and_then(Y::as_i64))
            .fetch_optional(env.pool)
            .await?
    } else {
        None
    };
    set(
        &mut data,
        "notification_category",
        category
            .as_deref()
            .map_or(Y::Nil, |s| Y::Str(notify_store::display_category(s).into())),
    );
    if let Some((kind, cid)) = &context {
        set(
            &mut data,
            "context_short_name",
            Y::Str(context_name(env, kind, *cid).await?),
        );
    }
    let name = author(env, &data).await?;
    set(&mut data, "type", Y::Str("Message".into()));
    set(&mut data, "user_short_name", name);
    let (ctx, cid) = context.unzip();
    save(env, "Message", id, ctx, cid, data, vec![uid]).await
}
