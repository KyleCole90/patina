//! AccountReports::OutcomeExport. Groups precede outcomes and root groups
//! are implicit. An outcome may be linked into several different groups.
use super::{Result, row};
use canvas_db as db;
use canvas_flags::{Env, Target};
use canvas_web_core::routes::outcomes_rubrics::common::OutcomeCriterion;
use sqlx::{PgPool, Row};

pub(super) async fn scales(pool: &PgPool, root: i64, registry: &canvas_flags::Registry) -> Result<bool> {
    let env = Env {
        pool,
        registry,
        site_admin_id: db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        domain_root_account_id: Some(root),
        local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
    };
    let target = Target::load(&env, db::feature_flags::ContextRef::Account(root))
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?
        .ok_or("unknown root")?;
    Ok(env
        .feature_enabled(&target, "account_level_mastery_scales")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?)
}
pub(super) async fn export(
    pool: &PgPool,
    account: i64,
    root: i64,
    registry: &canvas_flags::Registry,
) -> Result<(String, i64)> {
    let scores = !scales(pool, root, registry).await?;
    let mut csv=if scores{
        "vendor_guid,object_type,title,description,friendly_description,display_name,calculation_method,calculation_int,parent_guids,workflow_state,mastery_points,ratings\n"
    }else{
        "vendor_guid,object_type,title,description,friendly_description,display_name,parent_guids,workflow_state\n"
    }.to_owned();
    let groups=sqlx::query("WITH RECURSIVE tree AS (
        SELECT id,title,description,workflow_state,coalesce(vendor_guid,'canvas_outcome_group:'||id)::text guid,
          NULL::text parent,0 depth FROM learning_outcome_groups
        WHERE context_type='Account' AND context_id=$1 AND learning_outcome_group_id IS NULL AND workflow_state<>'deleted'
        UNION ALL SELECT g.id,g.title,g.description,g.workflow_state,coalesce(g.vendor_guid,'canvas_outcome_group:'||g.id)::text,
          CASE WHEN tree.depth>0 THEN tree.guid END,tree.depth+1
        FROM learning_outcome_groups g JOIN tree ON g.learning_outcome_group_id=tree.id WHERE g.workflow_state<>'deleted')
        SELECT * FROM tree WHERE depth>0 ORDER BY depth,id").bind(account).fetch_all(pool).await?;
    for g in &groups {
        let mut fields = vec![
            g.try_get("guid")?,
            "group",
            g.try_get::<Option<&str>, _>("title")?.unwrap_or_default(),
            g.try_get::<Option<&str>, _>("description")?.unwrap_or_default(),
            "",
            "",
        ];
        if scores {
            fields.extend(["", ""])
        }
        fields.extend([
            g.try_get::<Option<&str>, _>("parent")?.unwrap_or_default(),
            g.try_get("workflow_state")?,
        ]);
        if scores {
            fields.push("")
        }
        row(&mut csv, &fields);
    }
    let outcomes=sqlx::query("SELECT o.id,coalesce(o.vendor_guid,'canvas_outcome:'||o.id) guid,o.short_description,o.description,
        o.display_name,o.calculation_method,o.calculation_int::text,o.workflow_state,o.data,
        string_agg(CASE WHEN g.learning_outcome_group_id IS NOT NULL THEN coalesce(g.vendor_guid,'canvas_outcome_group:'||g.id) END,' ' ORDER BY g.id) parents
        FROM content_tags t JOIN learning_outcomes o ON o.id=t.content_id AND t.content_type='LearningOutcome'
        JOIN learning_outcome_groups g ON g.id=t.associated_asset_id
        WHERE t.context_type='Account' AND t.context_id=$1 AND t.tag_type='learning_outcome_association'
          AND t.workflow_state<>'deleted' AND o.workflow_state<>'deleted' GROUP BY o.id ORDER BY o.id")
        .bind(account).fetch_all(pool).await?;
    let ids = outcomes
        .iter()
        .map(|r| r.try_get::<i64, _>("id"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let chain = db::dev_keys_store::account_chain(pool, account).await?;
    let friendly = db::outcomes_rubrics_rows::friendly_descriptions_for_outcomes(pool, &chain, None, &ids).await?;
    for (o, id) in outcomes.iter().zip(ids) {
        let field = |key: &str| o.try_get::<Option<String>, _>(key).map(Option::unwrap_or_default);
        let mut fields = vec![
            field("guid")?,
            "outcome".into(),
            field("short_description")?,
            field("description")?,
            friendly.get(&id).cloned().unwrap_or_default(),
            field("display_name")?,
        ];
        if scores {
            fields.extend([field("calculation_method")?, field("calculation_int")?])
        }
        fields.extend([field("parents")?, field("workflow_state")?]);
        if scores {
            let criterion =
                OutcomeCriterion::from_yaml(o.try_get("data")?).map_err(|e| format!("outcome criterion: {e:?}"))?;
            let fmt_f = |v: f64| {
                if v.fract() == 0.0 && v.is_finite() {
                    format!("{v:.1}")
                } else {
                    v.to_string()
                }
            };
            fields.push(criterion.mastery_points.map(fmt_f).unwrap_or_default());
            for rating in criterion.ratings {
                fields.extend([fmt_f(rating.points), rating.description])
            }
        }
        row(&mut csv, &fields.iter().map(String::as_str).collect::<Vec<_>>());
    }
    Ok((csv, (groups.len() + outcomes.len()) as i64))
}
