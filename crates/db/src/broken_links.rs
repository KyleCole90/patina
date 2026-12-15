//! Body-bearing context assets used by BrokenLinkHelper.
use sqlx::{FromRow, PgPool};

#[derive(FromRow)]
pub struct LinkAsset {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub context_name: String,
    pub root_id: i64,
}

pub async fn asset(pool: &PgPool, group: bool, context: i64, kind: &str, key: &str) -> Result<Option<LinkAsset>, sqlx::Error> {
    let (table, typ) = if group { ("groups", "Group") } else { ("courses", "Course") };
    let (source, body, mut condition) = match kind {
        "WikiPage" => ("wiki_pages a JOIN public.wikis w ON a.wiki_id=w.id", "body", "w.id=c.wiki_id AND (a.url=$2 OR a.id::text=$2)".to_owned()),
        "Assignment" if !group => ("assignments a", "description", "a.context_type='Course' AND a.context_id=c.id AND a.id::text=$2".into()),
        "Quizzes::Quiz" if !group => ("quizzes a", "description", "a.context_type='Course' AND a.context_id=c.id AND a.id::text=$2".into()),
        "DiscussionTopic" => ("discussion_topics a", "message", format!("a.context_type='{typ}' AND a.context_id=c.id AND a.id::text=$2")),
        _ => return Ok(None),
    };
    if key.is_empty() && !group && kind == "WikiPage" {
        condition = "w.id=c.wiki_id AND c.default_view='wiki' AND a.url=w.front_page_url AND a.workflow_state <> 'deleted' AND $2::text=''".into();
    }
    let sql = format!("SELECT a.id, COALESCE(a.title,'') title, COALESCE(a.{body},'') body, a.workflow_state state,
        COALESCE(c.name,'') context_name, c.root_account_id root_id
        FROM public.{table} c CROSS JOIN public.{source} WHERE c.id=$1 AND {condition} LIMIT 1");
    sqlx::query_as(&sql).bind(context).bind(key).fetch_optional(pool).await
}

pub async fn group_participants(pool: &PgPool, id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM public.group_memberships WHERE group_id=$1 AND workflow_state='accepted'")
        .bind(id).fetch_all(pool).await
}
