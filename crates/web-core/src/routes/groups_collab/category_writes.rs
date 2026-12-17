//! Parameters and model callbacks shared by group set mutations and the
//! GroupCategories controller, including synchronous group distribution.
use super::{ContextObj, random_u64};
use crate::api::{self, Call, Fallback, Params};
use canvas_db::groups_collab_store::{self as gdb, GroupCategoryRow, NewGroup, NewGroupCategory};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::collections::{HashMap, HashSet};

pub use crate::file_store::generate_uuid;

pub struct ParsedCatParams {
    pub name: Option<String>,
    pub self_signup: Option<String>,
    pub self_signup_end_at: Option<NaiveDateTime>,
    pub auto_leader: Option<String>,
    pub group_limit: Option<i32>,
    pub non_collaborative: bool,
    /// `create_group_count=` (`auto_create_groups` after save).
    pub create_group_count: Option<i64>,
    /// `assign_unassigned_members` runs after `create_groups` (synchronously).
    pub assign_unassigned: bool,
    pub create_member_count: Option<i64>,
    pub by_section: bool,
}

pub async fn parse_cat_params(call: &Call, p: &Params, is_course: bool, deadline_enabled: bool, is_web: bool) -> Result<ParsedCatParams, Fallback> {
    let pget = |k: &str| -> Option<&str> {
        if is_web {
            p.get(&format!("category[{k}]"))
        } else {
            p.get(k)
        }
    };
    let phas = |k: &str| -> bool {
        if is_web {
            p.has(&format!("category[{k}]"))
        } else {
            p.has(k)
        }
    };
    let pbool = |k: &str| -> bool {
        if is_web {
            p.boolean(&format!("category[{k}]"))
        } else {
            p.boolean(k)
        }
    };
    let name = pget("name").map(str::to_string);
    let non_collaborative = if is_course {
        pbool("non_collaborative")
    } else {
        false
    };

    // self_signup
    let raw_ss = pget("self_signup").map(str::to_ascii_lowercase);
    let self_signup = match raw_ss.as_deref() {
        Some("enabled") => Some("enabled".to_string()),
        Some("restricted") => Some("restricted".to_string()),
        _ => {
            if pbool("enable_self_signup") {
                if pbool("restrict_self_signup") {
                    Some("restricted".to_string())
                } else {
                    Some("enabled".to_string())
                }
            } else {
                None
            }
        }
    };

    // self_signup_end_at
    let self_signup_end_at = if is_course && deadline_enabled && self_signup.as_deref() == Some("enabled") {
        match pget("self_signup_end_at").filter(|s| !s.is_empty()) {
            Some(raw) => DateTime::parse_from_rfc3339(raw)
                .map(|d| d.with_timezone(&Utc).naive_utc())
                .ok()
                .or_else(|| crate::time_parse::chrono_db_cast(raw).ok().flatten()),
            None => None,
        }
    } else {
        None
    };

    // auto_leader
    let auto_leader = if phas("enable_auto_leader") && !pbool("enable_auto_leader") {
        None
    } else if pbool("enable_auto_leader") {
        match pget("auto_leader_type").map(str::to_ascii_lowercase).as_deref() {
            Some("first") => Some("first".to_string()),
            Some("random") => Some("random".to_string()),
            _ => None,
        }
    } else {
        match pget("auto_leader").map(str::to_ascii_lowercase).as_deref() {
            Some("first") => Some("first".to_string()),
            Some("random") => Some("random".to_string()),
            _ => None,
        }
    };

    let group_limit = match pget("group_limit").filter(|s| !s.is_empty()) {
        Some(s) => Some(api::paginate::ruby_to_i(s) as i32),
        None => None,
    };

    let split_enabled = pget("split_groups") != Some("0");
    let split_by_member = pget("split_groups") == Some("2");
    let split_by_group = pget("split_groups") == Some("1");
    let raw_create_count = pget("create_group_count").map(api::paginate::ruby_to_i).unwrap_or(0);
    let raw_split_count = pget("split_group_count").map(api::paginate::ruby_to_i);
    let raw_member_count = pget("create_group_member_count").map(api::paginate::ruby_to_i).unwrap_or(0);

    let create_group_count = if !is_course {
        None
    } else if self_signup.is_some() {
        (raw_create_count > 0).then_some(raw_create_count)
    } else if !split_enabled || split_by_member {
        None
    } else {
        let c = raw_split_count.unwrap_or(raw_create_count);
        (c > 0).then_some(c)
    };

    let create_member_count = if !is_course || self_signup.is_some() || split_by_group || !split_enabled {
        None
    } else {
        (raw_member_count > 0).then_some(raw_member_count)
    };

    let assign_async = pbool("assign_async");
    // Ruby's `GroupCategories::Params#create_group_count` returns 0 (truthy)
    // unless `split_groups == "2"`, so `assign_unassigned_members` only falls
    // through to `create_group_member_count` when `split_groups == "2"`.
    let assign_unassigned = is_course
        && !assign_async
        && self_signup.is_none()
        && split_enabled
        && if split_by_member {
            create_member_count.is_some()
        } else {
            create_group_count.is_some()
        };

    let create_group_count = if let Some(count) = create_group_count {
        let setting = gdb::setting_get(call.ctx.app.db.default_pool(), "max_groups_in_new_category").await?;
        Some(count.min(setting.as_deref().map(api::paginate::ruby_to_i).unwrap_or(200)))
    } else {
        None
    };

    Ok(ParsedCatParams {
        name,
        self_signup,
        self_signup_end_at,
        auto_leader,
        group_limit,
        non_collaborative,
        create_group_count,
        assign_unassigned,
        create_member_count,
        by_section: is_course && pbool("group_by_section"),
    })
}

impl ParsedCatParams {
    // GroupCategory#auto_create_groups computes a member-based count after
    // validation. Unlike the explicitly requested count this has no cap.
    pub async fn group_count(
        &self,
        pool: &canvas_db::PgPool,
        course_id: i64,
        category: Option<&GroupCategoryRow>,
    ) -> Result<Option<i64>, Fallback> {
        let Some(size) = self.create_member_count else {
            return Ok(self.create_group_count);
        };
        let count = if self.by_section {
            gdb::groups_needed_by_section(pool, course_id, size).await?
        } else {
            let exclude = category.filter(|c| !matches!(c.role.as_deref(), Some("student_organized" | "communities")));
            let n = gdb::course_students_not_in_category_groups(pool, course_id, exclude.map(|c| c.id)).await?;
            n / size + i64::from(n % size != 0)
        };
        Ok(Some(count))
    }
}

/// `distribute_members_among_groups(unassigned_users, groups.active)`. Members are shuffled (rule 3: only counts, sizes
/// and each member placed once are comparable with Rails).
/// `GroupBySectionCalculator#determine_group_distribution`. Preserve the
/// first enrollment order, including the first section of multi-section users.
pub fn section_allocation(students: &[(i64, i64)], group_count: usize) -> Vec<Vec<i64>> {
    let mut seen = HashSet::new();
    let mut sections: Vec<(i64, Vec<i64>)> = Vec::new();
    let mut indices = HashMap::new();
    for &(uid, sid) in students {
        if seen.insert(uid) {
            let index = *indices.entry(sid).or_insert_with(|| {
                sections.push((sid, Vec::new()));
                sections.len() - 1
            });
            sections[index].1.push(uid);
        }
    }
    if sections.is_empty() || sections.len() > group_count {
        return vec![];
    }
    let goal = ((seen.len() + group_count / 2) / group_count).max(1);
    let mut counts: Vec<usize> = sections.iter().map(|(_, ids)| (ids.len() / goal).max(1)).collect();
    let mut extra = vec![0; counts.len()];
    let mut total: usize = counts.iter().sum();
    while total > group_count {
        let i = (0..counts.len()).filter(|&i| counts[i] > 1)
            .max_by_key(|&i| (counts[i], std::cmp::Reverse(sections[i].1.len()), std::cmp::Reverse(i)))
            .expect("more groups than sections");
        counts[i] -= 1;
        total -= 1;
    }
    while total < group_count {
        let i = (0..counts.len()).max_by(|&i, &j| {
            extra[j].cmp(&extra[i])
                .then_with(|| (sections[i].1.len() * (counts[j] + 1)).cmp(&(sections[j].1.len() * (counts[i] + 1))))
                .then_with(|| sections[i].0.cmp(&sections[j].0))
        }).expect("nonempty sections");
        counts[i] += 1;
        extra[i] += 1;
        total += 1;
    }
    let mut result = Vec::with_capacity(group_count);
    for ((_, mut users), n) in sections.into_iter().zip(counts) {
        shuffle(&mut users);
        let len = users.len();
        for i in 0..n {
            let take = len / n + usize::from(i < len % n);
            result.push(users.split_off(users.len() - take));
        }
    }
    result
}

fn shuffle(members: &mut [i64]) {
    for i in (1..members.len()).rev() {
        members.swap(i, (random_u64() % (i as u64 + 1)) as usize);
    }
}

pub async fn distribute_unassigned(
    tx: &mut canvas_db::PgConnection,
    ctx: &ContextObj,
    cat_id: i64,
    allows_multiple: bool,
    by_section: bool,
    call: &Call,
    auto_leader: Option<&str>,
    serial: bool,
) -> Result<Distribution, Fallback> {
    use canvas_jobs::ruby;
    let clock = &call.ctx.clock;
    let groups = gdb::category_active_groups_with_sizes(tx, cat_id).await?;
    let mut assigned = Vec::new();
    let mut errors = Vec::new();
    if by_section {
        // `distribute_members_among_groups_by_section`: Rails records errors on
        // the category and still runs finish_group_member_assignment.
        if groups.iter().any(|g| g.2 > 0) {
            errors.push("Group by section Groups must be empty to assign by section");
        } else if groups.iter().any(|g| g.1.is_some()) {
            errors.push("Group by section Groups cannot have size restrictions to assign by section");
        } else {
            // `context.enrollments.active_or_pending`: an account's are its root account's
            let section_count = gdb::student_section_count(tx, ctx.kind(), ctx.id()).await?;
            if !groups.is_empty() && section_count > 0 {
                if (groups.len() as i64) < section_count {
                    errors.push("Create group count Must have at least as many groups as sections to assign by section");
                } else {
                    // `where(enrollments: { course_id: @category.context })`, an account's id too
                    let students = gdb::students_by_section(tx, ctx.id()).await?;
                    let allocation = section_allocation(&students, groups.len());
                    for (g, members) in groups.iter().rev().zip(allocation) {
                        assigned.push((g.0, members));
                    }
                }
            }
        }
    } else {
        let scope: Vec<_> = if allows_multiple { vec![] } else { groups.iter().map(|g| g.0).collect() };
        let mut members = match ctx {
            ContextObj::Course(_) => gdb::course_users_not_in_groups(tx, ctx.id(), &scope).await?,
            ContextObj::Account(_) => gdb::account_users_not_in_groups(tx, ctx.id(), &scope).await?,
        };
        if groups.is_empty() || members.is_empty() {
            return Ok(Distribution { assigned, errors, finished: false, raised: false });
        }
        let allocation = water_allocation(members.len() as i64, &groups);
        shuffle(&mut members);
        for (gid, _, _) in &groups {
            let count = allocation[gid] as usize;
            if count > 0 {
                assigned.push((*gid, members.split_off(members.len() - count)));
            }
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let now = clock.now_naive();
    let available = crate::notifications_w21::group_context_available(pool, ctx.kind(), ctx.id(), now).await?;
    let notification = canvas_db::notify_store::notification_by_name(pool, "New Context Group Membership").await?;
    let shard = ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let mut jobs = Vec::new();
    // `account.users_not_in_groups` selects only `users.id, users.name`, so the
    // first group's `bulk_add_users_to_group` raises MissingAttributeError on
    // `updated_at` right after its insert; `assign_unassigned_members` rescues it.
    let raises = !by_section && matches!(ctx, ContextObj::Account(_));
    for (gid, members) in &mut assigned {
        let mut inserted = Vec::with_capacity(members.len());
        for &uid in members.iter() {
            let m = gdb::insert_group_membership(tx, *gid, uid, "accepted", false, ctx.root_account_id(), &generate_uuid(), now).await?;
            inserted.push((uid, m.id));
        }
        if raises {
            return Ok(Distribution { assigned: Vec::new(), errors, finished: false, raised: true });
        }
        members.sort_unstable();
        if available {
            inserted.sort_unstable();
            for (uid, id) in inserted {
                jobs.push(ruby::group_membership_notification(
                    id, uid, ctx.id(), ctx.root_account_id(), notification.as_ref().map(|n| n.id), shard,
                ));
            }
        }
    }
    // Inside the category save Rails flushes each delayed job after commit.
    // The standalone action instead enters Delayed::Batch.serial_batch.
    if serial {
        ruby::enqueue_serial_batch(tx, jobs, None, now, shard).await.map_err(Fallback::after_write)?;
    } else {
        for job in jobs {
            ruby::enqueue(tx, &job.job, &job.opts, now).await.map_err(Fallback::after_write)?;
        }
    }
    if auto_leader.is_some() {
        for &(gid, _, _) in &groups {
            gdb::sync_group_leadership(tx, gid, auto_leader, super::random_u64(), now).await?;
        }
    }
    gdb::touch_category_groups(tx, cat_id, clock.now_naive()).await?;
    Ok(Distribution { assigned, errors, finished: true, raised: false })
}

/// What `distribute_unassigned` did.
pub struct Distribution {
    /// The new members of each group.
    pub assigned: Vec<(i64, Vec<i64>)>,
    /// `errors.full_messages` the by-section distribution recorded.
    pub errors: Vec<&'static str>,
    /// `finish_group_member_assignment` ran (Rails skips it with no groups or
    /// nobody to place), so the category's assignments get recomputed.
    pub finished: bool,
    /// The distribution raised partway; `assign_unassigned_members` returned nil.
    pub raised: bool,
}
/// `reserve_space_for_members_in_groups`: fill the emptiest groups level by
/// level, capped by `max_membership`.
pub fn water_allocation(member_count: i64, groups: &[(i64, Option<i32>, i64)]) -> HashMap<i64, i64> {
    let mut alloc: HashMap<i64, i64> = groups.iter().map(|g| (g.0, 0)).collect();
    let mut available: Vec<&(i64, Option<i32>, i64)> = groups.iter().collect();
    available.sort_by_key(|g| g.2);
    let level = |g: &(i64, Option<i32>, i64), a: &HashMap<i64, i64>| g.2 + a[&g.0];
    let mut remaining = member_count;
    while remaining > 0 {
        available.retain(|g| g.1.is_none_or(|m| level(g, &alloc) < m as i64));
        if available.is_empty() {
            break;
        }
        let low = level(available[0], &alloc);
        let lowest: Vec<i64> = available.iter().take_while(|g| level(g, &alloc) == low).map(|g| g.0).collect();
        let mut height = available.get(lowest.len()).map_or(i64::MAX, |g| level(g, &alloc) - low);
        for g in available.iter().take(lowest.len()) {
            if let Some(m) = g.1 {
                height = height.min(m as i64 - level(g, &alloc));
            }
        }
        if height == 0 {
            break;
        }
        let n = lowest.len() as i64;
        if height != i64::MAX && n * height < remaining {
            for id in &lowest {
                *alloc.get_mut(id).unwrap() += height;
            }
            remaining -= n * height;
        } else {
            for (i, id) in lowest.iter().enumerate() {
                *alloc.get_mut(id).unwrap() += remaining / n + i64::from((i as i64) < remaining % n);
            }
            remaining = 0;
        }
    }
    alloc
}

/// `GroupCategory#create_groups(num)` from the `auto_create_groups` after_save hook:
/// `groups.create(name: "#{name.singularize} #{idx + 1}", context:)`.
#[allow(clippy::too_many_arguments)]
pub async fn create_groups(
    tx: &mut canvas_db::PgConnection,
    ctx: &ContextObj,
    category_id: i64,
    category_name: &str,
    group_limit: Option<i32>,
    count: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let base = super::inflect::singularize(category_name);
    let mut ids = Vec::with_capacity(count.max(0) as usize);
    for idx in 0..count {
        let name = format!("{base} {}", idx + 1);
        let uuid = generate_uuid();
        let group = gdb::insert_group(
            tx,
            &NewGroup {
                name: &name,
                description: None,
                context_type: ctx.kind(),
                context_id: ctx.id(),
                account_id: ctx.account_id(),
                root_account_id: ctx.root_account_id(),
                group_category_id: Some(category_id),
                join_level: "invitation_only",
                is_public: false,
                max_membership: group_limit,
                storage_quota: None,
                sis_source_id: None,
                non_collaborative: false,
                uuid: &uuid,
                now,
            },
        )
        .await?;
        ids.push(group.id);
        gdb::touch_context(tx, ctx.kind(), ctx.id(), now).await?;
    }
    Ok(ids)
}

/// `Group#refresh_group_discussion_topics` (`after_create`) for `new_groups`,
/// created in id order: `group_category.discussion_topics.active` each
/// `refresh_subtopics` (inline in test mode) with the groups that existed
/// when that group was created. Child topics refresh to nothing.
pub async fn refresh_group_discussion_topics(
    pool: &canvas_db::PgPool,
    category_id: i64,
    new_groups: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::discussions_store as ddb;
    for &gid in new_groups {
        for tid in gdb::category_active_topic_ids(pool, category_id).await.map_err(Fallback::after_write)? {
            let plan: Vec<(i64, String)> = ddb::subtopic_titles(pool, tid, None, None)
                .await
                .map_err(Fallback::after_write)?
                .into_iter()
                .filter(|(g, _)| *g <= gid)
                .map(|(g, title)| (g, crate::routes::inbox::serialize::truncate_text(&title, 250)))
                .collect();
            ddb::refresh_subtopics(pool, tid, &plan, now).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

/// The name validation's `max_len -= create_group_count.to_s.length + 1`.
pub fn name_fits(name: &str, count: Option<i64>) -> bool {
    let max = 255 - count.map_or(0, |c| c.to_string().len() + 1);
    name.chars().count() <= max
}

pub const GROUP_LIMIT_ERROR: &str = "Must be greater than 1";
pub const SELF_SIGNUP_ERROR: &str = "Self-signup may only be enabled for course groups or communities";

/// `validates_each :name` for a changed (or blank) name; `exclude_id` is the
/// category itself (`other_than`), 0 for a new one.
pub async fn name_error(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    name: &str,
    non_collaborative: bool,
    create_group_count: Option<i64>,
    exclude_id: i64,
) -> Result<Option<String>, Fallback> {
    if name.trim().is_empty() {
        return Ok(Some("Name is required".into()));
    }
    if !non_collaborative {
        let reserved = match ctx {
            ContextObj::Course(_) => matches!(name, "Student Groups" | "Imported Groups"),
            ContextObj::Account(_) => matches!(name, "Communities" | "Imported Groups"),
        };
        if reserved {
            return Ok(Some(format!("{name} is a reserved name.")));
        }
        if gdb::category_name_in_use(pool, ctx.kind(), ctx.id(), name, exclude_id).await? {
            return Ok(Some(format!("{name} is already in use.")));
        }
    }
    if !name_fits(name, create_group_count) {
        return Ok(Some("Enter a shorter category name".into()));
    }
    Ok(None)
}


pub async fn category_errors(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    parsed: &ParsedCatParams,
) -> Result<Vec<(&'static str, String)>, Fallback> {
    // Validations of `app/models/group_category.rb`, in its order
    let name = parsed.name.as_deref().unwrap_or("");
    let mut errors = vec![];
    if parsed.non_collaborative && gdb::count_course_diff_tags(pool, ctx.id()).await? >= 40 {
        errors.push(("base", "You have reached the tag limit for this course".to_string()));
    }
    if let Some(e) = name_error(pool, ctx, name, parsed.non_collaborative, parsed.create_group_count, 0).await? {
        errors.push(("name", e));
    }
    if parsed.group_limit.is_some_and(|l| l <= 1) {
        errors.push(("group_limit", GROUP_LIMIT_ERROR.to_string()));
    }
    if parsed.self_signup.is_some() && ctx.as_course().is_none() {
        errors.push(("enable_self_signup", SELF_SIGNUP_ERROR.to_string()));
    }
    Ok(errors)
}

pub async fn save_category(
    call: &Call,
    ctx: &ContextObj,
    parsed: &ParsedCatParams,
    sis_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(GroupCategoryRow, Option<i64>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let name = parsed.name.as_deref().unwrap_or("");
    let group_count = parsed.group_count(pool, ctx.id(), None).await?;
    let mut tx = canvas_db::shards::begin_translated(pool, ctx.id()).await?;
    let cat = gdb::insert_group_category(
        &mut tx,
        &NewGroupCategory {
            context_type: ctx.kind(),
            context_id: ctx.id(),
            name,
            role: None,
            self_signup: parsed.self_signup.as_deref(),
            self_signup_end_at: parsed.self_signup_end_at,
            group_limit: parsed.group_limit,
            auto_leader: parsed.auto_leader.as_deref(),
            root_account_id: ctx.root_account_id(),
            sis_source_id: sis_id,
            non_collaborative: parsed.non_collaborative,
            now,
        },
    )
    .await?;
    if let Some(count) = group_count {
        // a new category has no discussion topics to refresh
        create_groups(&mut tx, ctx, cat.id, name, parsed.group_limit, count, now).await?;
        if parsed.assign_unassigned {
            distribute_unassigned(&mut tx, ctx, cat.id, false, parsed.by_section, call, cat.auto_leader.as_deref(), false).await?;
        }
    }
    tx.commit().await?;
    Ok((cat, group_count))
}
