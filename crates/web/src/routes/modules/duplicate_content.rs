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
    Topic {
        ctx: ResolvedContext,
        topic: canvas_db::discussions_store::TopicRow,
        initial_pos: Option<i32>,
        links: Vec<i64>,
        checkpoints: Vec<mdb::PlainCheckpoint>,
    },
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
            if topic.is_announcement() || topic.require_initial_post || topic.root_topic_id.is_some() {
                return Err(FB);
            }
            // a graded topic copies its assignment (`duplicate_discussion_topic: false`);
            // checkpoints and the assignment's other side tables stay on Rails
            let mut checkpoints = Vec::new();
            if let Some(aid) = topic.assignment_id {
                match canvas_db::assignments_store::duplicate_unsupported(pool, aid).await? {
                    None | Some("assignment duplicate discussion topic") => {}
                    // `checkpoints_parent?`: each checkpoint is recreated by the creator service
                    Some("assignment duplicate sub-assignments") => {
                        checkpoints = mdb::plain_checkpoints(pool, aid).await?.ok_or(FB)?;
                        crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course.id).await?;
                    }
                    Some(_) => return Err(FB),
                }
                if mdb::content_has_estimated_duration(pool, "Assignment", aid).await? {
                    return Err(FB);
                }
            }
            let c = canvas_db::serializer_rows::courses(pool, &[course.id]).await?.pop().ok_or(FB)?;
            // `context.discussion_topics.active.where(pinned: true).maximum(:position) + 1`
            let initial_pos = if topic.pinned {
                Some(mdb::max_active_pinned_topic_position(pool, course.id).await?.ok_or(FB)? + 1)
            } else {
                None
            };
            let links = plan_links(call, course, perm, topic.message.as_deref(), me).await?;
            Ok(DupPlan::Topic { ctx: ResolvedContext::Course(c), topic, initial_pos, links, checkpoints })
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
            // write-safety-reset: each plan arm writes only its own rows
            DupPlan::Page { horizon, ctx, wiki, page, links } => {
                let dup = crate::routes::pages::duplicate_page_rows(call, &ctx, &wiki, &page, now).await?;
                if horizon {
                    mdb::copy_estimated_duration(pool, "wiki_page_id", page.id, dup.id, course.root_account_id, now).await?;
                }
                // `update_attachment_associations` on the copy's save (`saving_user`)
                mdb::insert_attachment_associations(pool, "WikiPage", dup.id, &links, me, course.root_account_id, now).await?;
                if !links.is_empty() {
                    version_with_associations(pool, dup.id)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                }
                Ok(Duplicated { id: dup.id, title: dup.title.unwrap_or_default(), content_type: "WikiPage", table: "wiki_pages" })
            }
            // write-safety-reset: each plan arm writes only its own rows
            DupPlan::Topic { ctx, topic, initial_pos, links, checkpoints } => {
                // `duplicate_base_model`: unpublished, the duplicating user as author;
                // a group set's root holds the author's subscription
                let hold = topic.group_category_id.is_some();
                let id = crate::routes::discussions::duplicate_topic_rows(pool, &ctx, &topic, me, "unpublished", initial_pos, None, hold, now)
                    .await?;
                if let Some(aid) = topic.assignment_id {
                    // `assignment.duplicate(copy_title: result.title, ...)` saved with
                    // the topic: no version or recompute of its own
                    let title = mdb::topic_title(pool, id).await?.unwrap_or_default();
                    let new_aid = canvas_db::assignments_store::insert_duplicate_assignment(pool, aid, &title, now).await?;
                    canvas_db::assignments_store::create_default_post_policy(pool, course.id, new_aid, course.root_account_id, now)
                        .await?;
                    mdb::link_topic_assignment(pool, id, new_aid).await?;
                    if !checkpoints.is_empty() {
                        copy_checkpoints(call, course, aid, new_aid, id, topic.reply_to_entry_required_count, &checkpoints, now).await.map_err(crate::api::Fallback::after_write)?;
                    }
                }
                crate::routes::discussions::schedule_copy_delayed_post(pool, &topic, id, now).await?;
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
/// copy's version lists the associations its save created. They go in as
/// text, so the rest of the version stays as written; where it anchored
/// `Time.zone`, the association times alias that anchor.
async fn version_with_associations(pool: &canvas_db::PgPool, page_id: i64) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, RubyValue as R};
    use chrono::{Datelike, Timelike};
    let bad = || Fallback("page duplicate version associations");
    let (vid, text) = mdb::latest_version(pool, "WikiPage", page_id).await?.ok_or_else(bad)?;
    let head = text.strip_suffix("attachment_associations: []\n").ok_or_else(bad)?;
    let anchor: Option<u32> = head.split("zone: &").nth(1).and_then(|rest| rest.split(' ').next()?.parse().ok());
    let zone = || match anchor {
        Some(a) => R::Alias(a),
        None => R::Object {
            class: "ActiveSupport::TimeZone".into(),
            ivars: vec![(R::Str("name".into()), R::Str("Etc/UTC".into()))],
        },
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
        R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (R::Str("utc".into()), R::Time(t)),
                (R::Str("zone".into()), zone()),
                (R::Str("time".into()), R::Time(t)),
            ],
        }
    };
    let opt = |v: Option<i64>| v.map_or(R::Nil, R::Int);
    let list: Vec<R> = mdb::attachment_associations_for(pool, "WikiPage", page_id)
        .await?
        .into_iter()
        .map(|(att, ctx_id, root, user, created)| {
            R::HashWithIndifferentAccess(vec![
                (R::Str("attachment_id".into()), opt(att)),
                (R::Str("context_concern".into()), R::Nil),
                (R::Str("context_id".into()), opt(ctx_id)),
                (R::Str("context_type".into()), R::Str("WikiPage".into())),
                (R::Str("created_at".into()), time(created)),
                (R::Str("root_account_id".into()), opt(root)),
                (R::Str("user_id".into()), opt(user)),
            ])
        })
        .collect();
    let block = yaml::encode_ruby(&R::Hash(vec![(R::Str("attachment_associations".into()), R::Array(list))]));
    let block = block.strip_prefix("---\n").ok_or_else(bad)?;
    mdb::set_version_yaml(pool, vid, &format!("{head}{block}")).await?;
    Ok(())
}

/// `duplicate` with `discussion_topic_for_checkpoints`: the copy saves (version
/// 1, the topic's sync already unpublished it), each checkpoint comes from
/// `DiscussionCheckpointCreatorService` and then saves `duplicate_of` (its
/// version 2), and the copy's own `duplicate_of` save is its version 2.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn copy_checkpoints(
    call: &Call,
    course: &mdb::CourseRow,
    src_parent: i64,
    new_parent: i64,
    topic_id: i64,
    required_replies: i32,
    checkpoints: &[mdb::PlainCheckpoint],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use crate::routes::assignments::checkpoints::{self as cp, CheckpointInput};
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let bad = |_| Fallback("checkpoint duplicate version yaml");
    let _ = src_parent;
    let final_attrs = av::load_attrs(pool, new_parent).await.map_err(bad)?;
    let mut early = final_attrs.clone();
    early.set("duplicate_of_id", canvas_core::yaml::Value::Nil);
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, new_parent, &early.version_yaml(&[]), now).await?;
    tx.commit().await?;
    for c in checkpoints {
        let tag = match c.tag.as_str() {
            "reply_to_topic" => cp::REPLY_TO_TOPIC,
            "reply_to_entry" => cp::REPLY_TO_ENTRY,
            _ => return Err(crate::api::Fallback::AFTER_WRITE),
        };
        // `dates:` is one "everyone" date when the checkpoint has a due date
        let (due_at, unlock_at, lock_at) = if c.due_at.is_some() { (c.due_at, c.unlock_at, c.lock_at) } else { (None, None, None) };
        let input = CheckpointInput {
            tag,
            points_possible: c.points_possible,
            due_at,
            unlock_at,
            lock_at,
            replies_required: required_replies,
            only_visible: false,
            overrides: vec![],
        };
        let sub = cp::create_discussion_checkpoint(
            call,
            course.id,
            course.root_account_id,
            new_parent,
            topic_id,
            required_replies,
            &input,
            now,
        )
        .await?;
        mdb::set_assignment_duplicate_of(pool, sub, c.id, now).await?;
        let attrs = av::load_attrs(pool, sub).await.map_err(bad)?;
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, sub, &attrs.version_yaml(&[]), now).await?;
        tx.commit().await?;
    }
    let attrs = av::load_attrs(pool, new_parent).await.map_err(bad)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, new_parent, &attrs.version_yaml(&[]), now).await?;
    tx.commit().await?;
    Ok(())
}
