//! `original_tag.content.duplicate(user:)` and its `save!` for the module
//! duplicates (`context_module_items_api#duplicate`, `ContextModule#duplicate`):
//! a read-only [`plan`] that falls back before anything is written, then
//! [`DupPlan::run`].

use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_rows as mdb;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::ids::{CourseId, UserId};

use super::ModPerm;
use crate::api::{Call, Fallback};
use crate::routes::discussions::ResolvedContext;
use crate::routes::pages::{ContextKind, PageContext};

pub(super) enum DupPlan {
    Assignment { src_id: i64, src_title: String, horizon: bool },
    Page { horizon: bool, ctx: PageContext, wiki: canvas_db::pages_store::WikiRow, page: canvas_db::pages_store::WikiPageRow, links: Vec<i64> },
    Topic { ctx: ResolvedContext, topic: canvas_db::discussions_store::TopicRow, initial_pos: Option<i32>, links: Vec<i64> },
}

/// The copy: (content id, title, content type, table).
pub(super) struct Duplicated {
    pub id: i64,
    pub title: String,
    pub content_type: &'static str,
    pub table: &'static str,
}

const FB: Fallback = Fallback("module duplicate deep copy");

pub(super) async fn plan(
    call: &Call,
    course: &mdb::CourseRow,
    perm: &mut ModPerm<'_>,
    content_type: &str,
    content_id: i64,
    me: i64,
    lang: Option<&str>,
) -> Result<DupPlan, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `horizon_course?` copies an assignment's or page's estimated duration
    // (a topic's `duplicate` doesn't)
    let horizon = super::is_horizon_course(perm, course).await?;
    match content_type {
        "Assignment" => {
            let Some((src_title, st, has_page, has_quiz)) = mdb::assignment_duplicate_source(pool, course.id, content_id).await? else {
                return Err(FB);
            };
            // `can_duplicate?` and the copies `duplicate` makes beside the assignment
            let st = st.unwrap_or_default();
            if has_page || has_quiz || st.contains("online_quiz") || st.contains("wiki_page") || st.contains("discussion_topic") {
                return Err(FB);
            }
            Ok(DupPlan::Assignment { src_id: content_id, src_title, horizon })
        }
        "WikiPage" => {
            let ctx = match crate::routes::pages::load_context(call, ContextKind::Course, &course.id.to_string(), lang).await? {
                Ok(c) => c,
                Err(_) => return Err(FB),
            };
            let wiki = crate::routes::pages::ensure_wiki(call, &ctx).await?;
            let page = crate::routes::pages::find_wiki_page(pool, wiki.id, &format!("page_id:{content_id}"), false)
                .await?
                .ok_or(FB)?;
            if page.workflow_state == "deleted" {
                return Err(FB);
            }
            if page.assignment_id.is_some() {
                // the page's assignment copy keeps the plain-assignment limits
                let aid = page.assignment_id.unwrap_or(0);
                if canvas_db::assignments_store::duplicate_unsupported(pool, aid).await?.is_some() {
                    return Err(FB);
                }
            }
            let links = plan_links(call, course, perm, page.body.as_deref(), me).await?;
            Ok(DupPlan::Page { horizon, ctx, wiki, page, links })
        }
        "DiscussionTopic" => {
            let topic = canvas_db::discussions_store::find_topic(pool, "Course", course.id, content_id, true)
                .await?
                .ok_or(FB)?;
            // graded topics copy their assignment with the topic; `require_initial_post`
            // holds the author's subscription by a read right not modeled here
            if topic.assignment_id.is_some() || topic.is_announcement() || topic.require_initial_post || topic.root_topic_id.is_some() {
                return Err(FB);
            }
            let c = canvas_db::serializer_rows::courses(pool, &[course.id]).await?.pop().ok_or(FB)?;
            // `context.discussion_topics.active.where(pinned: true).maximum(:position) + 1`
            let initial_pos = if topic.pinned {
                Some(mdb::max_active_pinned_topic_position(pool, course.id).await?.ok_or(FB)? + 1)
            } else {
                None
            };
            let links = plan_links(call, course, perm, topic.message.as_deref(), me).await?;
            Ok(DupPlan::Topic { ctx: ResolvedContext::Course(c), topic, initial_pos, links })
        }
        _ => Err(FB),
    }
}

impl DupPlan {
    pub(super) async fn run(
        self,
        call: &Call,
        course: &mdb::CourseRow,
        me: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<Duplicated, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        match self {
            DupPlan::Assignment { src_id, src_title, horizon } => {
                let title = super::api_items::assignment_copy_title(pool, course.id, &src_title).await?;
                let id = crate::routes::assignments::duplicate_assignment_in(
                    call, course.id, course.root_account_id, src_id, &title, Some(horizon), now,
                )
                .await?;
                Ok(Duplicated { id, title, content_type: "Assignment", table: "assignments" })
            }
            DupPlan::Page { horizon, ctx, wiki, page, links } => {
                let dup = crate::routes::pages::duplicate_page_rows(call, &ctx, &wiki, &page, now).await?;
                if horizon {
                    mdb::copy_estimated_duration(pool, "wiki_page_id", page.id, dup.id, course.root_account_id, now).await?;
                }
                // `update_attachment_associations` on the copy's save (`saving_user`)
                mdb::insert_attachment_associations(pool, "WikiPage", dup.id, &links, me, course.root_account_id, now).await?;
                if !links.is_empty() {
                    version_with_associations(pool, dup.id).await?;
                }
                Ok(Duplicated { id: dup.id, title: dup.title.unwrap_or_default(), content_type: "WikiPage", table: "wiki_pages" })
            }
            DupPlan::Topic { ctx, topic, initial_pos, links } => {
                // `duplicate_base_model`: unpublished, the duplicating user as author;
                // a group set's root holds the author's subscription
                let hold = topic.group_category_id.is_some();
                let id = crate::routes::discussions::duplicate_topic_rows(pool, &ctx, &topic, me, "unpublished", initial_pos, None, hold, now)
                    .await?;
                mdb::insert_attachment_associations(pool, "DiscussionTopic", id, &links, me, course.root_account_id, now).await?;
                let title = mdb::topic_title(pool, id).await?.unwrap_or_default();
                Ok(Duplicated { id, title, content_type: "DiscussionTopic", table: "discussion_topics" })
            }
        }
    }
}

/// `associate_attachments_to_rce_object(html, user)` for a new record: the
/// attachment ids the copy links to (`Api::Html::Content.collect_attachment_ids`),
/// when the root account creates attachment associations.
async fn plan_links(
    call: &Call,
    course: &mdb::CourseRow,
    perm: &mut ModPerm<'_>,
    html: Option<&str>,
    me: i64,
) -> Result<Vec<i64>, Fallback> {
    let Some(html) = html.filter(|h| !h.is_empty()) else {
        return Ok(vec![]);
    };
    if !html.contains("/files/") && !html.contains("/media_attachments_iframe/") {
        return Ok(vec![]);
    }
    if !root_flag(call, course.root_account_id, "allow_attachment_association_creation").await? {
        return Ok(vec![]);
    }
    let ids = collect_attachment_ids(html).ok_or(FB)?;
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let rows = mdb::attachment_contexts(pool, &ids).await?;
    // course files only, live, and `grants_right?(user, :update)` by the course's file rights
    if rows.len() != ids.len()
        || rows.iter().any(|(_, ct, cid, state)| ct != "Course" || *cid != course.id || state == "deleted")
    {
        return Err(FB);
    }
    let can = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "manage_files_edit"))
        .await?;
    if !can {
        return Err(FB);
    }
    let mut out: Vec<i64> = rows.iter().map(|(id, ..)| *id).collect();
    out.sort_unstable();
    Ok(out)
}

/// Relative `/files/:id` and `/media_attachments_iframe/:id` links in `href`,
/// `src`, `data` and `srcset` attributes. `None` when the HTML holds a link
/// form this scan doesn't read (an absolute URL, an unquoted attribute, `~` ids).
fn collect_attachment_ids(html: &str) -> Option<Vec<i64>> {
    let mut ids = Vec::new();
    let mut seen_links = 0usize;
    let bytes = html.as_bytes();
    for attr in ["href=\"", "src=\"", "data=\"", "srcset=\""] {
        let mut from = 0;
        while let Some(i) = html[from..].find(attr) {
            let start = from + i + attr.len();
            // a whole attribute name: preceded by whitespace
            let pre = from + i;
            from = start;
            if pre == 0 || !bytes[pre - 1].is_ascii_whitespace() {
                continue;
            }
            let end = start + html[start..].find('"')?;
            let link = &html[start..end];
            for kind in ["/files/", "/media_attachments_iframe/"] {
                if let Some(k) = link.find(kind) {
                    if !link.starts_with('/') {
                        return None;
                    }
                    seen_links += 1;
                    let digits: String = link[k + kind.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '~').collect();
                    if digits.is_empty() || digits.contains('~') {
                        return None;
                    }
                    ids.push(digits.parse().ok()?);
                    break;
                }
            }
        }
    }
    // every associable path in the text came from an attribute read above
    let total = html.matches("/files/").count() + html.matches("/media_attachments_iframe/").count();
    if total != seen_links {
        return None;
    }
    ids.sort_unstable();
    ids.dedup();
    Some(ids)
}

async fn root_flag(call: &Call, root_account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback("no site admin account"))?.id;
    let fenv = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::load(&fenv, ContextRef::Account(root_account_id))
        .await?
        .ok_or(Fallback("feature flag target missing"))?;
    Ok(fenv.feature_enabled(&target, flag).await?)
}

/// `simply_versioned versioned_associations: [:attachment_associations]`: the
/// copy's version lists the associations its save created.
async fn version_with_associations(pool: &canvas_db::PgPool, page_id: i64) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    use chrono::{Datelike, Timelike};
    let bad = || Fallback("page duplicate version associations");
    let (vid, text) = mdb::latest_version(pool, "WikiPage", page_id).await?.ok_or_else(bad)?;
    let Y::Hash(mut pairs) = yaml::decode(&text).map_err(|_| bad())? else {
        return Err(bad());
    };
    let time = |dt: chrono::NaiveDateTime| {
        let t = yaml::Time {
            year: dt.year(),
            month: dt.month() as u8,
            day: dt.day() as u8,
            hour: dt.hour() as u8,
            min: dt.minute() as u8,
            sec: dt.second() as u8,
            nsec: dt.nanosecond(),
            utc: true,
            utc_offset: 0,
        };
        Y::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (Y::Str("utc".into()), Y::Time(t)),
                (
                    Y::Str("zone".into()),
                    Y::Object {
                        class: "ActiveSupport::TimeZone".into(),
                        ivars: vec![(Y::Str("name".into()), Y::Str("Etc/UTC".into()))],
                    },
                ),
                (Y::Str("time".into()), Y::Time(t)),
            ],
        }
    };
    let opt = |v: Option<i64>| v.map_or(Y::Nil, Y::Int);
    let list: Vec<Y> = mdb::attachment_associations_for(pool, "WikiPage", page_id)
        .await?
        .into_iter()
        .map(|(att, ctx_id, root, user, created)| {
            Y::HashWithIndifferentAccess(vec![
                (Y::Str("attachment_id".into()), opt(att)),
                (Y::Str("context_concern".into()), Y::Nil),
                (Y::Str("context_id".into()), opt(ctx_id)),
                (Y::Str("context_type".into()), Y::Str("WikiPage".into())),
                (Y::Str("created_at".into()), time(created)),
                (Y::Str("root_account_id".into()), opt(root)),
                (Y::Str("user_id".into()), opt(user)),
            ])
        })
        .collect();
    let slot = pairs
        .iter_mut()
        .find(|(k, _)| matches!(k, Y::Str(s) if s == "attachment_associations"))
        .ok_or_else(bad)?;
    slot.1 = Y::Array(list);
    mdb::set_version_yaml(pool, vid, &yaml::encode(&Y::Hash(pairs))).await?;
    Ok(())
}
