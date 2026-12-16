//! CoursePacePresenter data for the background Word report.
use super::{
    compress::{CompressItem, DateConfig, get_due_dates},
    course_flags,
    presenter::{PaceModel, PaceZones, TagBundle, enrollment_start, pace_start_and_end_dates},
};
use canvas_db::{civil_date::CivilDate, pacing_rows as db};
use canvas_web_core::api::{Call, Fallback};

pub struct Report {
    pub name: String,
    pub course: String,
    pub status: String,
    pub start: CivilDate,
    pub end: CivilDate,
    pub skipped: String,
    pub blackouts: Vec<(String, CivilDate, CivilDate)>,
    pub modules: Vec<(String, Vec<Item>)>,
}
pub struct Item {
    pub title: String,
    pub points: String,
    pub duration: i32,
    pub due: CivilDate,
    pub published: bool,
}

pub async fn load(
    call: &Call,
    course_id: i64,
    id: i64,
    student: bool,
) -> Result<Option<Report>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let course = db::find_course(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let (section_id, enrollment, name, status) = if student {
        let Some(e) = db::find_enrollment(pool, id)
            .await?
            .filter(|e| e.course_id == course_id)
        else {
            return Ok(None);
        };
        let off = !db::off_pace_counts_by_user(pool, course_id, &[e.user_id])
            .await?
            .is_empty();
        let name = canvas_db::users::find(pool, e.user_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?
            .name
            .unwrap_or_default();
        (
            e.course_section_id,
            Some(e),
            name,
            if off { "Off Pace" } else { "On Pace" }.to_string(),
        )
    } else {
        let Some(section) = db::find_section(pool, id)
            .await?
            .filter(|s| s.course_id == course_id)
        else {
            return Ok(None);
        };
        let count = db::section_student_enrollments_counts(pool, &[id])
            .await?
            .first()
            .map_or(0, |(_, n)| *n);
        (
            id,
            None,
            section.name,
            format!("{count} students in this section"),
        )
    };
    let paces = db::course_paces_not_deleted(pool, course_id).await?;
    let pace = paces
        .iter()
        .filter_map(|p| {
            let priority = match (p.user_id, p.course_section_id) {
                (Some(uid), _) if enrollment.as_ref().is_some_and(|e| e.user_id == uid) => 0,
                (None, Some(sid)) if sid == section_id => 1,
                (None, None) => 2,
                _ => return None,
            };
            Some(((priority, p.published_at.is_none()), p))
        })
        .min_by_key(|(key, _)| *key)
        .map(|(_, p)| p)
        .ok_or(Fallback::NOT_FOUND)?;
    let mut model = PaceModel::from_row(pace, db::pace_module_items(pool, pace.id).await?);
    let zones = PaceZones::load(&call.ctx, &course).await?;
    let (pace_start, _, _, _) = pace_start_and_end_dates(
        pool,
        &model,
        &course,
        &term,
        &paces,
        &zones,
        call.ctx.clock.now_naive(),
    )
    .await?;
    let start = enrollment_start(pool, &course, &term, enrollment.as_ref())
        .await?
        .unwrap_or(pace_start);
    let start = zones.request_date(start);
    let mut blackouts: Vec<_> = db::course_blackout_dates(pool, course_id)
        .await?
        .into_iter()
        .map(|b| (b.event_title, b.start_date, b.end_date))
        .collect();
    let mut codes: Vec<_> = db::account_chain(pool, course.account_id)
        .await?
        .iter()
        .map(|a| format!("account_{}", a.id))
        .collect();
    codes.push(format!("course_{course_id}"));
    for event in db::calendar_event_blackout_dates(pool, &codes).await? {
        if let (Some(s), Some(e)) = (event.start_at, event.end_at) {
            blackouts.push((
                event.title.unwrap_or_default(),
                zones.request_date(s),
                zones.request_date(e),
            ));
        }
    }
    let holidays: Vec<_> = blackouts.iter().map(|(_, s, e)| (*s, *e)).collect();
    let flags = course_flags(call, &course).await?;
    let cfg = DateConfig::build(
        flags.skip_selected_days,
        &model.selected_days_to_skip,
        model.exclude_weekends,
        &holidays,
    )?;
    let ids: Vec<_> = model.items.iter().map(|i| i.module_item_id).collect();
    let bundle = TagBundle::load(pool, db::content_tags_by_ids(pool, &ids).await?).await?;
    let module_for = |id: &i64| {
        bundle
            .tags
            .get(id)?
            .context_module_id
            .and_then(|m| bundle.modules.get(&m))
    };
    model.items.sort_by_key(|item| {
        module_for(&item.module_item_id)
            .and_then(|m| m.position)
            .unwrap_or(i32::MAX)
    });
    let items: Vec<_> = model
        .items
        .iter()
        .map(|item| CompressItem {
            id: item.id,
            module_item_id: item.module_item_id,
            duration: item.duration,
            module_position: 0,
            item_position: 0,
        })
        .collect();
    let dates = get_due_dates(&cfg, &items, false, start)?;
    let end = dates.last().ok_or(Fallback::NOT_FOUND)?.1;
    let published_tags: std::collections::HashSet<_> = db::published_pace_tags(pool, &ids)
        .await?
        .into_iter()
        .collect();
    let mut modules: Vec<(String, Vec<Item>)> = vec![];
    let mut last = None;
    for (item, (_, due)) in model.items.iter().zip(dates) {
        let tid = item.module_item_id;
        let module = module_for(&tid).ok_or(Fallback::NOT_FOUND)?;
        if last != Some(module.id) {
            modules.push((module.name.clone().unwrap_or_default(), vec![]));
            last = Some(module.id);
        }
        let tag = &bundle.tags[&tid];
        let published = published_tags.contains(&tid);
        let points = if matches!(
            tag.content_type.as_deref(),
            Some("Assignment" | "Quizzes::Quiz")
        ) {
            let value = bundle.points_possible.get(&tid).copied().flatten();
            format!(
                "{} {}",
                value.map(|v| v.to_string()).unwrap_or_default(),
                if value == Some(1.) { "Point" } else { "Points" }
            )
        } else {
            "[x] Points".into()
        };
        modules.last_mut().unwrap().1.push(Item {
            title: tag.title.clone().unwrap_or_default(),
            points,
            duration: item.duration,
            due,
            published,
        });
    }
    let skipped = model
        .selected_days_to_skip
        .iter()
        .map(|s| {
            let mut chars = s.chars();
            chars
                .next()
                .map(|c| format!("{}{}", c.to_ascii_uppercase(), chars.as_str()))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("/");
    Ok(Some(Report {
        name,
        course: course.name.unwrap_or_default(),
        status,
        start,
        end,
        skipped,
        blackouts,
        modules,
    }))
}
