//! `reevaluate_modules_if_locked(@tag)` in `ContextModulesController#item_redirect`:
//! `tag.content.locked_for?(@current_user, context: @context)`, each content
//! type's `low_level_locked_for?` without `check_policies` or
//! `deep_check_if_needed`.

use canvas_db::module_item_locks as ldb;
use canvas_policy::coursework_facts::{self, AvailabilityItem, CourseworkScope};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::module_lock::{ModuleLockOutcome, load_module_locks};
use chrono::NaiveDateTime;

use super::ModPerm;
use crate::api::{Fallback, raised::db_err};

/// What `locked_for?` answered, and the progressions / delayed jobs it triggered on the way.
pub(crate) struct ContentLock {
    pub locked: bool,
    /// Modules whose missing progression `available_for?` created, in order.
    pub created: Vec<i64>,
    /// Assignments whose `touch_on_unlock_if_necessary` schedules a delayed job.
    pub touch_on_unlock: Vec<(i64, NaiveDateTime)>,
}

/// `tag.content.locked_for?(user)` for a tag in `course`. Reads
/// only: the caller creates [`ContentLock::created`] and enqueues [`ContentLock::touch_on_unlock`].
pub(crate) async fn content_locked_for(
    perm: &mut ModPerm<'_>,
    course: &canvas_db::modules_rows::CourseRow,
    content_type: &str,
    content_id: i64,
    user_id: i64,
) -> Result<ContentLock, Fallback> {
    let mut ev = Eval {
        perm,
        course,
        user: UserId(user_id),
        created: Vec::new(),
        touch_on_unlock: Vec::new(),
    };
    let pool = ev.perm.env.pool;
    let now = ev.perm.now;
    let locked = match content_type {
        // `content` is nil, or has no `locked_for?`
        "ContextModuleSubHeader" | "ExternalUrl" | "ContextExternalTool" => false,
        "Assignment" => match ldb::assignment(pool, content_id).await.map_err(db_err)? {
            Some(a) => ev.assignment(content_id, &a, now).await?,
            None => false,
        },
        "Quizzes::Quiz" => match ldb::quiz(pool, content_id, user_id).await.map_err(db_err)? {
            Some(q) => ev.quiz(content_id, &q, false, now).await?,
            None => false,
        },
        "DiscussionTopic" => match ldb::topic(pool, content_id).await.map_err(db_err)? {
            Some(t) => ev.topic(content_id, &t, now).await?,
            None => false,
        },
        "WikiPage" => match ldb::wiki_page(pool, content_id).await.map_err(db_err)? {
            Some(w) => ev.wiki_page(content_id, &w, now).await?,
            None => false,
        },
        "Attachment" => match ldb::attachment(pool, content_id, now).await.map_err(db_err)? {
            Some(f) => ev.attachment(content_id, &f, now).await?,
            None => false,
        },
        _ => false,
    };
    Ok(ContentLock {
        locked,
        created: ev.created,
        touch_on_unlock: ev.touch_on_unlock,
    })
}

/// `locked_for?(nil)` creates and evaluates nothing, but an assignment's
/// `touch_on_unlock_if_necessary` (directly, or a quiz's) still enqueues a job.
pub(super) async fn nobody_touches_on_unlock(
    pool: &canvas_db::PgPool,
    content_type: &str,
    content_id: i64,
    now: NaiveDateTime,
) -> Result<Option<(i64, NaiveDateTime)>, Fallback> {
    let assignment_id = match content_type {
        "Assignment" => Some(content_id),
        "Quizzes::Quiz" => ldb::quiz(pool, content_id, 0).await.map_err(db_err)?.and_then(|q| q.assignment_id),
        _ => None,
    };
    let Some(aid) = assignment_id else {
        return Ok(None);
    };
    let a = ldb::assignment(pool, aid).await.map_err(db_err)?;
    Ok(a.and_then(|a| a.unlock_at.filter(|&u| unlocks_within_the_hour(Some(u), now)).map(|u| (aid, u))))
}

/// Enqueues `assignment.delay(run_at: unlock_at, singleton: ...).touch_assignment_and_submittable`.
pub(crate) async fn enqueue_touch_on_unlock(
    call: &crate::api::Call,
    jobs: &[(i64, NaiveDateTime)],
) -> Result<(), Fallback> {
    if jobs.is_empty() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let gid = |id: i64| {
        if default_shard == 0 {
            id
        } else {
            default_shard * 10_000_000_000_000 + id
        }
    };
    let now = call.ctx.clock.now_naive();
    let mut conn = pool.acquire().await?;
    for &(aid, unlock_at) in jobs {
        let unlock_str = crate::time_parse::twz_to_s(&zone, unlock_at);
        let singleton = format!("touch_on_unlock_assignment_{}_{}", gid(aid), unlock_str);
        let sender = if call.ctx.app.test_mode {
            canvas_jobs::ruby::Sender::SelfObject
        } else {
            canvas_jobs::ruby::Sender::Bypass
        };
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record(
                "Assignment",
                aid,
                "touch_assignment_and_submittable",
            )
            .sender(sender),
        );
        let opts = canvas_jobs::ruby::RubyOptions {
            run_at: Some(unlock_at),
            singleton: Some(singleton),
            shard_id,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `touch_on_unlock_if_necessary`'s window.
fn unlocks_within_the_hour(unlock_at: Option<NaiveDateTime>, now: NaiveDateTime) -> bool {
    unlock_at.is_some_and(|u| now < u && u < now + chrono::Duration::hours(1))
}

struct Eval<'p, 'a> {
    perm: &'p mut ModPerm<'a>,
    course: &'p canvas_db::modules_rows::CourseRow,
    user: UserId,
    created: Vec<i64>,
    touch_on_unlock: Vec<(i64, NaiveDateTime)>,
}

impl Eval<'_, '_> {
    /// `context.enable_course_paces?`
    fn paced(&self) -> bool {
        self.perm
            .facts
            .courses
            .get(&CourseId(self.course.id))
            .is_some_and(|c| c.settings.truthy("enable_course_paces"))
    }

    /// `locked_by_module_item?(user)`: every module tag of the content locked.
    async fn module_locked(&mut self, content_type: &str, id: i64) -> Result<bool, Fallback> {
        let locks = load_module_locks(self.perm.env.pool, &[(content_type, id)], &[self.user]).await.map_err(db_err)?;
        let user = Some(self.user);
        let (outcome, missing) = self
            .perm
            .ask(|p| {
                (
                    p.item_locked_by_module(&locks, content_type, id, user, false),
                    p.item_lock_missing_progressions(&locks, content_type, id, user),
                )
            })
            .await?;
        for m in missing {
            if !self.created.contains(&m) {
                self.created.push(m);
            }
        }
        // With deep_check_if_needed=false, unavailable tags are locked without evaluation.
        Ok(!matches!(outcome, ModuleLockOutcome::Unlocked))
    }

    async fn assignment_dates(&mut self, id: i64) -> Result<(Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
        if !self.perm.facts.coursework.assignments.contains_key(&id) {
            let scope = CourseworkScope {
                assignments: vec![id],
                ..Default::default()
            };
            coursework_facts::load(self.perm.env.pool, &mut self.perm.facts, &scope)
                .await
                .map_err(db_err)?;
        }
        let user = self.user;
        self.perm
            .ask(|p| {
                let a = p.facts.coursework.assignments.get(&id)?;
                p.facts.courses.get(&a.course_id)?;
                let (unlock, lock, _) = p.assignment_overridden_dates(a, Some(user));
                Some((unlock, lock))
            })
            .await?
            .ok_or(Fallback::NOT_FOUND)
    }

    async fn item_dates(
        &mut self,
        item: AvailabilityItem,
        unlock_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        only_visible_to_overrides: bool,
    ) -> Result<(Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
        coursework_facts::load_availability(self.perm.env.pool, &mut self.perm.facts, item)
            .await
            .map_err(db_err)?;
        let (course, user) = (CourseId(self.course.id), self.user);
        self.perm
            .ask(|p| p.item_availability(item, course, user, unlock_at, lock_at, only_visible_to_overrides))
            .await
    }

    /// `AbstractAssignment#low_level_locked_for?`
    async fn assignment(&mut self, id: i64, a: &ldb::AssignmentLock, now: NaiveDateTime) -> Result<bool, Fallback> {
        let (unlock_at, lock_at) = if a.overridden {
            self.assignment_dates(id).await?
        } else {
            (a.unlock_at, a.lock_at)
        };
        // `touch_on_unlock_if_necessary` enqueues a job
        if let Some(u) = unlock_at.filter(|&u| unlocks_within_the_hour(Some(u), now)) {
            self.touch_on_unlock.push((id, u));
        }
        let paced = self.paced();
        if unlock_at.is_some_and(|u| u > now) && !paced {
            return Ok(true);
        }
        if a.could_be_locked && self.module_locked("Assignment", id).await? {
            return Ok(true);
        }
        if lock_at.is_some_and(|l| l < now) && !paced {
            return Ok(true);
        }
        // `each_submission_type`: the submittable's own lock, `skip_assignment`
        let pool = self.perm.env.pool;
        match a.submission_types.as_deref() {
            Some("discussion_topic") => match a.topic_id {
                Some(tid) => match ldb::topic(pool, tid).await.map_err(db_err)? {
                    Some(t) => self.topic(tid, &t, now).await,
                    None => Ok(false),
                },
                None => Ok(false),
            },
            Some("online_quiz") => match a.quiz_id {
                Some(qid) => match ldb::quiz(pool, qid, self.user.0).await.map_err(db_err)? {
                    Some(q) => self.quiz(qid, &q, true, now).await,
                    None => Ok(false),
                },
                None => Ok(false),
            },
            Some("wiki_page") => {
                if let Some(wid) = a.wiki_page_id
                    && super::course_conditional_release_enabled(self.perm, self.course).await?
                    && let Some(w) = ldb::wiki_page(pool, wid).await.map_err(db_err)?
                {
                    return self.wiki_page(wid, &w, now).await;
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// `Quizzes::Quiz#low_level_locked_for?`
    async fn quiz(&mut self, id: i64, q: &ldb::QuizLock, skip_assignment: bool, now: NaiveDateTime) -> Result<bool, Fallback> {
        if q.manually_unlocked {
            return Ok(false);
        }
        let (unlock_at, lock_at) = if q.overridden {
            self.item_dates(
                AvailabilityItem::Quiz(id),
                q.unlock_at,
                q.lock_at,
                q.only_visible_to_overrides,
            )
            .await?
        } else {
            (q.unlock_at, q.lock_at)
        };
        let paced = self.paced();
        if unlock_at.is_some_and(|u| u > now) && !paced {
            return Ok(true);
        }
        if lock_at.is_some_and(|l| l <= now) && !paced {
            return Ok(true);
        }
        if let Some(aid) = q.assignment_id.filter(|_| !skip_assignment) {
            let pool = self.perm.env.pool;
            if let Some(a) = ldb::assignment(pool, aid).await.map_err(db_err)? {
                if Box::pin(self.assignment(aid, &a, now)).await? {
                    return Ok(true);
                }
            }
        }
        if self.module_locked("Quizzes::Quiz", id).await? {
            return Ok(true);
        }
        let cid = CourseId(self.course.id);
        let user = Some(self.user);
        self.perm
            .ask(|p| {
                let c = &p.facts.courses[&cid];
                !c.is_public && !p.grants(c, user, "participate_as_student")
            })
            .await
    }

    /// `DiscussionTopic#low_level_locked_for?`
    async fn topic(&mut self, id: i64, t: &ldb::TopicLock, now: NaiveDateTime) -> Result<bool, Fallback> {
        let (unlock_at, lock_at) = if t.overridden {
            if !self.perm.facts.coursework.discussion_topics.contains_key(&id) {
                let scope = CourseworkScope {
                    discussion_topics: vec![id],
                    ..Default::default()
                };
                coursework_facts::load(self.perm.env.pool, &mut self.perm.facts, &scope)
                    .await
                    .map_err(db_err)?;
            }
            let user = self.user;
            self.perm
                .ask(|p| {
                    let topic = p.facts.coursework.discussion_topics.get(&id)?;
                    if let Some(aid) = topic.assignment_id {
                        let assignment = p.facts.coursework.assignments.get(&aid)?;
                        p.facts.courses.get(&assignment.course_id)?;
                    } else if let coursework_facts::TopicContext::Course(cid) = topic.context {
                        p.facts.courses.get(&cid)?;
                    }
                    Some(p.topic_overridden_dates(topic, Some(user)))
                })
                .await?
                .ok_or(Fallback::NOT_FOUND)?
        } else {
            (t.unlock_at, t.lock_at)
        };
        let paced = t.in_course && self.paced();
        if unlock_at.is_some_and(|u| u > now) && !paced {
            return Ok(true);
        }
        if lock_at.is_some_and(|l| l < now) && !paced {
            return Ok(true);
        }
        if t.could_be_locked && self.module_locked("DiscussionTopic", id).await? {
            return Ok(true);
        }
        if t.locked {
            return Ok(true);
        }
        if let Some(root_id) = t.root_topic_id {
            let pool = self.perm.env.pool;
            if let Some(rt) = ldb::topic(pool, root_id).await.map_err(db_err)? {
                return Box::pin(self.topic(root_id, &rt, now)).await;
            }
        }
        Ok(false)
    }

    /// `WikiPage#low_level_locked_for?`
    async fn wiki_page(&mut self, id: i64, w: &ldb::PageLock, now: NaiveDateTime) -> Result<bool, Fallback> {
        let (unlock_at, lock_at) = if w.overridden {
            if let Some(aid) = w.assignment_id {
                self.assignment_dates(aid).await?
            } else {
                self.item_dates(
                    AvailabilityItem::WikiPage(id),
                    w.unlock_at,
                    w.lock_at,
                    w.only_visible_to_overrides,
                )
                .await?
            }
        } else {
            (w.unlock_at, w.lock_at)
        };
        let paced = self.paced();
        if unlock_at.is_some_and(|u| u > now) && !paced {
            return Ok(true);
        }
        if w.could_be_locked && self.module_locked("WikiPage", id).await? {
            return Ok(true);
        }
        Ok(lock_at.is_some_and(|l| l < now) && !paced)
    }

    /// `Attachment#locked_for?`
    async fn attachment(&mut self, id: i64, f: &ldb::AttachmentLock, now: NaiveDateTime) -> Result<bool, Fallback> {
        if f.manually_locked || f.unlock_at.is_some_and(|u| now < u) || f.lock_at.is_some_and(|l| now > l) {
            return Ok(true);
        }
        Ok(f.could_be_locked && self.module_locked("Attachment", id).await?)
    }
}
