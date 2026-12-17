//! RubricImport#run. Group the repeated rating columns by header occurrence,
//! and reject an entire rubric if one criterion fails validation.
use super::{Call, Env, JobError, R, csv};
use canvas_db::{outcomes_rubrics_rows as db, outcomes_rubrics_writes as writes};
use canvas_web_core::{
    api::Param,
    routes::outcomes_rubrics::{
        common::ContextObj,
        rubrics_writes::{criteria_to_yaml, generate_criteria},
    },
};
use serde_json::{Value, json};

struct Columns {
    name: Option<usize>,
    criterion: Option<usize>,
    description: Option<usize>,
    range: Option<usize>,
    ratings: Vec<(usize, Option<usize>, Option<usize>)>,
}

fn cell(row: &csv::Row, i: Option<usize>) -> Option<&str> {
    row.get(i?)?.as_deref()
}

impl Columns {
    fn new(headers: &csv::Row) -> Self {
        let find = |name: &str| headers.iter().position(|s| s.as_deref() == Some(name));
        let indexes = |name: &str| {
            headers
                .iter()
                .enumerate()
                .filter_map(|(i, h)| h.as_ref()?.to_lowercase().contains(name).then_some(i))
                .collect::<Vec<_>>()
        };
        let descriptions = indexes("rating description");
        let points = indexes("rating points");
        Self {
            name: find("Rubric Name"),
            criterion: find("Criteria Name"),
            description: find("Criteria Description"),
            range: find("Criteria Enable Range"),
            ratings: indexes("rating name")
                .into_iter()
                .enumerate()
                .map(|(k, i)| (i, descriptions.get(k).copied(), points.get(k).copied()))
                .collect(),
        }
    }

    fn criterion(&self, name: &str, row: &csv::Row, enable_range: bool) -> Result<Value, String> {
        let desc = cell(row, self.criterion).unwrap_or_default();
        if desc.trim().is_empty() {
            return Err(format!("Missing 'Criteria Name' for {name}"));
        }
        let mut ratings = Vec::new();
        for &(index, long, points) in &self.ratings {
            let Some(rating) = cell(row, Some(index)) else {
                continue;
            };
            let number = cell(row, points)
                .unwrap_or_default()
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .unwrap_or_default();
            ratings.push(json!({"description":rating,"long_description":cell(row,long),"points":(number*100.0).round()/100.0}));
        }
        if ratings.is_empty() {
            return Err(format!("Missing ratings for {desc}"));
        }
        let range = enable_range
            && cell(row, self.range).is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"));
        Ok(
            json!({"description":desc,"long_description":cell(row,self.description),"criterion_use_range":range,"ratings":ratings}),
        )
    }
}

async fn save(
    env: &Env<'_>,
    ctx: &ContextObj,
    import: &db::RubricImportRow,
    name: &str,
    criteria: Vec<Value>,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let (kind, cid) = ctx
        .context_pair()
        .ok_or_else(|| JobError::new("Missing rubric context"))?;
    let code = format!("{}_{cid}", kind.to_lowercase());
    let root = import.root_account_id;
    let user = import.user_id;
    let shell = writes::insert_rubric(
        pool,
        &writes::NewRubric {
            user_id: user,
            rubric_id: None,
            context_id: cid,
            context_type: kind,
            context_code: &code,
            root_account_id: root,
            title: name,
            data: None,
            points_possible: None,
            free_form_criterion_comments: None,
            hide_score_total: None,
            hide_points: false,
            rating_order: "descending",
            button_display: "numeric",
            workflow_state: "draft",
            now,
        },
    )
    .await?;
    sqlx::query("UPDATE rubrics SET rubric_imports_id=$2 WHERE id=$1")
        .bind(shell.id)
        .bind(import.id)
        .execute(pool)
        .await?;
    let params = Param::from_json(json!({"title":name,"criteria":criteria}));
    let generated = generate_criteria(pool, &params, ctx, shell.id)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let data = criteria_to_yaml(&generated.criteria);
    writes::update_rubric(
        pool,
        &writes::UpdateRubric {
            user_id: user,
            creating: true,
            id: shell.id,
            title: &generated.title,
            data: &data,
            points_possible: Some(generated.points_possible),
            free_form_criterion_comments: None,
            hide_score_total: None,
            hide_points: false,
            rating_order: "descending",
            button_display: "numeric",
            workflow_state: "draft",
            now,
        },
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    writes::upsert_rubric_association(
        pool,
        &writes::UpsertRubricAssociation {
            existing_id: None,
            rubric_id: shell.id,
            association_type: kind,
            association_id: cid,
            context_type: kind,
            context_id: cid,
            context_code: &code,
            root_account_id: root,
            purpose: "unknown",
            title: Some(ctx.name()),
            url: None,
            use_for_grading: Some(false),
            hide_score_total: None,
            hide_points: Some(false),
            hide_outcome_results: Some(false),
            bookmarked: Some(true),
            now,
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected rubric import"));
    };
    let pool = env.pool;
    let (account, course): (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT account_id,course_id FROM rubric_imports WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found("RubricImport"))?;
    let ctx = match (account, course) {
        (Some(a), None) => ContextObj::Account(
            db::find_account(pool, a)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?,
        ),
        (None, Some(c)) => ContextObj::Course(
            db::find_course(pool, c)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?,
        ),
        _ => return Err(JobError::new("Invalid rubric context")),
    };
    let (kind, cid) = ctx
        .context_pair()
        .ok_or_else(|| JobError::new("Missing rubric context"))?;
    let import = db::find_rubric_import(pool, kind, cid, Some(*id))
        .await?
        .ok_or_else(|| JobError::not_found("RubricImport"))?;
    let flags = canvas_flags::Env {
        pool,
        registry: env.flags,
        site_admin_id: canvas_db::accounts::special(pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: None,
        local: env.local,
    };
    let root = canvas_flags::Target::existing(
        &flags,
        canvas_db::feature_flags::ContextRef::Account(import.root_account_id),
    )
    .await?;
    let range = flags
        .feature_enabled(&root, "rubric_criterion_range")
        .await?;
    let data = csv::load(
        env,
        import
            .attachment_id
            .ok_or_else(|| JobError::not_found("Attachment"))?,
    )
    .await?;
    sqlx::query("UPDATE rubric_imports SET workflow_state='importing',updated_at=$2 WHERE id=$1")
        .bind(id)
        .bind(env.now())
        .execute(pool)
        .await?;
    let mut errors = Vec::new();
    let state = if data.len() < 2 {
        errors.push(json!({"message":"The file is empty or does not contain valid rubric data."}));
        "failed"
    } else {
        let cols = Columns::new(&data[0]);
        let mut groups = indexmap::IndexMap::new();
        for row in &data[1..] {
            groups
                .entry(cell(row, cols.name).unwrap_or_default())
                .or_insert_with(Vec::new)
                .push(row);
        }
        let total = groups.len();
        for (idx, (name, rows)) in groups.into_iter().enumerate() {
            if name.trim().is_empty() {
                errors.push(json!({"message":"Missing 'Rubric Name' in some rows."}));
                continue;
            }
            let criteria = rows
                .into_iter()
                .map(|row| cols.criterion(name, row, range))
                .collect::<Result<Vec<_>, _>>();
            match criteria {
                Err(message) => errors.push(json!({"message":message})),
                Ok(criteria) => {
                    save(env, &ctx, &import, name, criteria).await?;
                    sqlx::query("UPDATE rubric_imports SET progress=$2,updated_at=$3 WHERE id=$1")
                        .bind(id)
                        .bind(((idx + 1) * 100 / total) as i32)
                        .bind(env.now())
                        .execute(pool)
                        .await?;
                }
            }
        }
        if errors.is_empty() {
            "succeeded"
        } else {
            "succeeded_with_errors"
        }
    };
    sqlx::query("UPDATE rubric_imports SET workflow_state=$2,progress=CASE WHEN $2='failed' THEN progress ELSE 100 END,error_count=$3,error_data=$4::text::json,updated_at=$5 WHERE id=$1").bind(id).bind(state).bind(errors.len() as i32).bind(Value::Array(errors).to_string()).bind(env.now()).execute(pool).await?;
    Ok(())
}
