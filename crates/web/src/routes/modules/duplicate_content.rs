//! `original_tag.content.duplicate(user:)` and its `save!` for the module
//! duplicates (`context_module_items_api#duplicate`, `ContextModule#duplicate`):
//! a read-only [`plan`] that falls back before anything is written, then
//! [`DupPlan::run`].

use canvas_db::modules_rows as mdb;
use canvas_policy::ids::{CourseId, UserId};

use super::ModPerm;
use crate::user_content::{self, Associations};
use crate::api::{Call, Fallback};
use crate::routes::discussions::ResolvedContext;
use crate::routes::pages::{ContextKind, PageContext};

pub(super) enum DupPlan {
    Assignment { src_id: i64, src_title: String, horizon: bool },
    Page { horizon: bool, ctx: PageContext, wiki: canvas_db::pages_store::WikiRow, page: canvas_db::pages_store::WikiPageRow, links: Associations, source_title: Option<String> },
    Topic {
        ctx: ResolvedContext,
        topic: canvas_db::discussions_store::TopicRow,
        initial_pos: Option<i32>,
        links: Associations,
        checkpoints: Option<Vec<mdb::PlainCheckpoint>>,
        deprioritize_nonactive: bool,
        source_title: Option<String>,
        hold: bool,
        horizon: bool,
    },
}

/// The copy: (content id, title, content type, table).
pub(super) struct Duplicated {
    pub id: i64,
    pub title: String,
    pub content_type: &'static str,
    pub table: &'static str,
}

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
    // Assignment#duplicate also duplicates its linked content, with the
    // assignment's copy title. add_item subsequently uses the linked type,
    // while a whole-module copy retains the assignment tag.
    let (content_type, content_id, source_title) = if content_type == "Assignment" {
        let Some((title, _, has_page, _)) = mdb::assignment_duplicate_source(pool, course.id, content_id).await? else {
            return Err(Fallback::nil_method("duplicate"));
        };
        if !mdb::assignment_can_duplicate(pool, content_id).await? {
            return Err(Fallback::raised(
                "RuntimeError",
                "This assignment can't be duplicated".into(),
            ));
        }
        if has_page {
            let pid = canvas_db::assignments_store::assignment_wiki_page_id(pool, content_id)
                .await?
                .ok_or_else(|| Fallback::nil_method("duplicate"))?;
            ("WikiPage", pid, Some(title))
        } else if let Some(tid) = canvas_db::assignments_submittable::topic_for_assignment(pool, content_id).await? {
            ("DiscussionTopic", tid, Some(title))
        } else {
            ("Assignment", content_id, Some(title))
        }
    } else {
        (content_type, content_id, None)
    };
    match content_type {
        "Assignment" => {
            check_assignment_copy(pool, content_id, false).await?;
            Ok(DupPlan::Assignment {
                src_id: content_id,
                src_title: source_title.unwrap_or_default(),
                horizon,
            })
        }
        "WikiPage" => {
            let ctx = match crate::routes::pages::load_context(call, ContextKind::Course, &course.id.to_string(), lang).await? {
                Ok(c) => c,
                Err(_) => return Err(Fallback::NOT_FOUND),
            };
            let wiki = crate::routes::pages::ensure_wiki(call, &ctx).await?;
            let page = crate::routes::pages::find_wiki_page(pool, wiki.id, &format!("page_id:{content_id}"), false)
                .await?
                .ok_or_else(|| Fallback::nil_method("duplicate"))?;
            if let Some(aid) = page.assignment_id {
                check_assignment_copy(pool, aid, false).await?;
            }
            let links = plan_links(call, course, "WikiPage", page.body.as_deref(), me).await?;
            Ok(DupPlan::Page {
                horizon,
                ctx,
                wiki,
                page,
                links,
                source_title,
            })
        }
        "DiscussionTopic" => {
            let topic = canvas_db::discussions_store::find_topic(pool, "Course", course.id, content_id, true)
                .await?
                .ok_or_else(|| Fallback::nil_method("duplicate"))?;
            let hold = topic.group_category_id.is_some() || (topic.require_initial_post &&
                !perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "moderate_forum")).await?);
            let mut checkpoints = None;
            if let Some(aid) = topic.assignment_id
                && check_assignment_copy(pool, aid, true).await?
                && source_title.is_none()
                && perm
                    .account_feature_enabled(course.account_id, "discussion_checkpoints")
                    .await?
            {
                // Only DiscussionTopic#duplicate passes discussion_topic_for_checkpoints.
                checkpoints = mdb::discussion_checkpoints_to_copy(pool, aid).await?;
                if checkpoints.as_ref().is_some_and(|rows| !rows.is_empty()) {
                    crate::routes::assignments::checkpoints::check_checkpoints_supported(pool, course.id).await?;
                }
            }
            let c = canvas_db::serializer_rows::courses(pool, &[course.id])
                .await?
                .pop()
                .ok_or(Fallback::NOT_FOUND)?;
            let initial_pos = if topic.pinned {
                Some(
                    mdb::max_active_pinned_topic_position(pool, course.id)
                        .await?
                        .ok_or_else(|| Fallback::nil_method("+"))?
                        + 1,
                )
            } else {
                None
            };
            let links = plan_links(call, course, "DiscussionTopic", topic.message.as_deref(), me).await?;
            let deprioritize_nonactive = topic.assignment_id.is_some() && call.ctx.app.test_mode
                && perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments")).await?;
            Ok(DupPlan::Topic {
                ctx: ResolvedContext::Course(c),
                topic,
                initial_pos,
                links,
                checkpoints,
                deprioritize_nonactive,
                hold,
                source_title,
                horizon,
            })
        }
        _ => Err(Fallback::nil_method("duplicate")),
    }
}

// Preflight the assignment owner's side tables before any module copy
// writes. A graded topic recreates its discussion checkpoints itself.
async fn check_assignment_copy(pool: &canvas_db::PgPool, id: i64, topic: bool) -> Result<bool, Fallback> {
    match canvas_db::assignments_store::duplicate_unsupported_except_rubric(pool, id).await? {
        None | Some("assignment duplicate estimated duration") => Ok(false),
        Some("assignment duplicate discussion topic") if topic => Ok(false),
        Some("assignment duplicate sub-assignments" | "assignment duplicate checkpoints") if topic => Ok(true),
        Some("assignment duplicate sub-assignments") if !mdb::peer_review_duplicate_blocked(pool, id).await? => Ok(false),
        Some(why) => Err(Fallback(why)),
    }
}

impl DupPlan {
    pub(super) async fn run(
        self,
        call: &Call,
        course: &mdb::CourseRow,
        me: i64,
        keep_assignment: bool,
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
            DupPlan::Page {
                horizon,
                ctx,
                wiki,
                page,
                links,
                source_title,
            } => {
                let from_assignment = source_title.is_some();
                let title = match source_title {
                    Some(title) => Some(super::api_items::assignment_copy_title(pool, course.id, &title).await?),
                    None => None,
                };
                let dup = crate::routes::pages::duplicate_page_rows(call, &ctx, &wiki, &page, title, now).await?;
                if horizon {
                    mdb::copy_estimated_duration(pool, "wiki_page_id", page.id, dup.id, course.root_account_id, now).await?;
                }
                // `update_attachment_associations` on the copy's save (`saving_user`)
                links
                    .apply(&user_content::Req::from(call), dup.id)
                    .await
                    .map_err(Fallback::after_write)?;
                if !links.is_empty() {
                    version_with_associations(pool, dup.id)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                }
                if let Some(id) = dup.assignment_id.filter(|_| from_assignment) {
                    canvas_db::assignments_store::touch_assignment_group_of(pool, id, now).await?;
                }
                if let Some(id) = dup.assignment_id.filter(|_| keep_assignment) {
                    return Ok(Duplicated {
                        id,
                        title: dup.title.unwrap_or_default(),
                        content_type: "Assignment",
                        table: "assignments",
                    });
                }
                Ok(Duplicated { id: dup.id, title: dup.title.unwrap_or_default(), content_type: "WikiPage", table: "wiki_pages" })
            }
            // write-safety-reset: each plan arm writes only its own rows
            DupPlan::Topic {
                ctx,
                topic,
                initial_pos,
                links,
                checkpoints,
                deprioritize_nonactive,
                hold,
                source_title,
                horizon,
            } => {
                let title = match source_title {
                    Some(title) => Some(super::api_items::assignment_copy_title(pool, course.id, &title).await?),
                    None => None,
                };
                let mut new_assignment = None;
                let id = crate::routes::discussions::duplicate_topic_rows(pool, &ctx, &topic, me, "unpublished", initial_pos, None, hold, title, now)
                    .await?;
                if let Some(aid) = topic.assignment_id {
                    // `assignment.duplicate(copy_title: result.title, ...)` saved with
                    // the topic: no version or recompute of its own
                    let title = mdb::topic_title(pool, id).await?.unwrap_or_default();
                    let new_aid = canvas_db::assignments_store::insert_duplicate_assignment(pool, aid, &title, now).await?;
                    canvas_db::outcomes_rubrics_writes::duplicate_assignment_rubric(pool, aid, new_aid, now).await?;
                    canvas_db::assignments_store::create_default_post_policy(pool, course.id, new_aid, course.root_account_id, now)
                        .await?;
                    mdb::link_topic_assignment(pool, id, new_aid).await?;
                    canvas_db::assignments_store::touch_assignment_group_of(pool, new_aid, now).await?;
                    new_assignment = Some(new_aid);
                    if horizon {
                        mdb::copy_estimated_duration(pool, "assignment_id", aid, new_aid, course.root_account_id, now)
                            .await?;
                    }
                    if let Some(checkpoints) = checkpoints.filter(|rows| !rows.is_empty()) {
                        copy_checkpoints(call, course, aid, new_aid, id, topic.reply_to_entry_required_count, &checkpoints, now).await.map_err(crate::api::Fallback::after_write)?;
                    } else if canvas_db::assignments_store::course_has_student_enrollments(pool, course.id).await? {
                        use crate::routes::assignments::{enqueue_slm_recompute, slm};
                        if call.ctx.app.test_mode {
                            slm::recompute(
                                pool,
                                &slm::SlmRun {
                                    course_id: course.id,
                                    root_account_id: course.root_account_id,
                                    assignment_ids: &[new_aid],
                                    update_grades: true,
                                    deprioritize_nonactive,
                                    checkpoints: false,
                                    executing_user: None,
                                    late_policy: true,
                                },
                                now,
                            )
                            .await?;
                        } else {
                            enqueue_slm_recompute(
                                pool,
                                course.id,
                                vec![new_aid],
                                false,
                                Some(me),
                                "rust:assignment#duplicate",
                                now,
                            )
                            .await?;
                        }
                    }
                }
                crate::routes::discussions::schedule_copy_delayed_post(pool, &topic, id, now).await?;
                links
                    .apply(&user_content::Req::from(call), id)
                    .await
                    .map_err(Fallback::after_write)?;
                let title = mdb::topic_title(pool, id).await?.unwrap_or_default();
                if let Some(id) = new_assignment.filter(|_| keep_assignment) {
                    return Ok(Duplicated {
                        id,
                        title,
                        content_type: "Assignment",
                        table: "assignments",
                    });
                }
                Ok(Duplicated { id, title, content_type: "DiscussionTopic", table: "discussion_topics" })
            }
        }
    }
}

async fn plan_links(
    call: &Call,
    course: &mdb::CourseRow,
    class: &'static str,
    html: Option<&str>,
    me: i64,
) -> Result<Associations, Fallback> {
    user_content::plan_associations(
        &user_content::Req::from(call),
        html,
        &user_content::Owner {
            class,
            id: None,
            context: Some(("Course", course.id)),
            root_account_id: Some(course.root_account_id),
            concern: None,
        },
        Some(me),
    )
    .await
}

/// `simply_versioned versioned_associations: [:attachment_associations]`: the
/// copy's version lists the associations its save created. They go in as
/// text, so the rest of the version stays as written; where it anchored
/// `Time.zone`, the association times alias that anchor.
async fn version_with_associations(pool: &canvas_db::PgPool, page_id: i64) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, RubyValue as R};
    use chrono::{Datelike, Timelike};
    let bad = || Fallback::AFTER_WRITE;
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
    let _ = src_parent;
    // The parent is saved once to attach the checkpoints and again when
    // the topic syncs its unpublished state to the duplicate.
    crate::routes::assignments::refresh_participation_counts(pool, course.id, 2, now).await?;
    let final_attrs = av::load_attrs(pool, new_parent).await.map_err(Fallback::after_write)?;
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
        .await.map_err(Fallback::after_write)?;
        mdb::set_assignment_duplicate_of(pool, sub, c.id, now).await?;
        let attrs = av::load_attrs(pool, sub).await.map_err(Fallback::after_write)?;
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, sub, &attrs.version_yaml(&[]), now).await?;
        tx.commit().await?;
    }
    let attrs = av::load_attrs(pool, new_parent).await.map_err(Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, new_parent, &attrs.version_yaml(&[]), now).await?;
    tx.commit().await?;
    Ok(())
}
