//! `DataFixup::PopulateRootAccountIdOnModels.*` (6 tags) driven by schema + model metadata.
use super::populate_root_account_meta::{
    self as meta, AssocKind, AssocMeta, DONE_TABLES, MODELS, ModelMeta, RESOLVED_ACCOUNT_SQL,
};
use crate::job_handlers::Call;
use canvas_core::id::IDS_PER_SHARD;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
use canvas_jobs::worker::{Env, JobError};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

const MODULE: &str = "DataFixup::PopulateRootAccountIdOnModels";
const RUN_BATCH_SIZE: i64 = 100_000;
const INNER_BATCH_SIZE: i64 = 1_000;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "DataFixup::PopulateRootAccountIdOnModels.run" => run(env, call).await,
        "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids" => {
            perform_populate_root_account_ids(env, call).await
        }
        "DataFixup::PopulateRootAccountIdOnModels.fill_with_zeros" => {
            perform_fill_with_zeros(env, call).await
        }
        "DataFixup::PopulateRootAccountIdOnModels.fill_nonexistent_associations_with_zeros" => {
            perform_fill_nonexistent_associations_with_zeros(env, call).await
        }
        "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override" => {
            perform_populate_override(env, call).await
        }
        "DataFixup::PopulateRootAccountIdOnModels.populate_root_account_ids_override_table" => {
            perform_populate_override_table(env, call).await
        }
        _ => Err(JobError::new(format!(
            "Unhandled populate_root_account job: {}",
            call.tag
        ))),
    }
}

fn class_arg(val: Option<&R>, label: &str) -> Result<String, JobError> {
    match val {
        Some(R::Class(name) | R::Module(name) | R::Str(name)) => Ok(name.clone()),
        _ => Err(JobError::new(format!("Expected {label} class/module"))),
    }
}

fn int_arg(val: Option<&R>, label: &str) -> Result<i64, JobError> {
    match val {
        Some(R::Int(n)) => Ok(*n),
        Some(R::Str(s)) => s
            .parse()
            .map_err(|_| JobError::new(format!("Invalid {label} integer"))),
        _ => Err(JobError::new(format!("Expected {label} integer"))),
    }
}

#[derive(Clone, Debug)]
enum ColSpec {
    RawSql(String),
    Cols(Vec<String>),
}

impl ColSpec {
    fn from_ruby(v: &R) -> Self {
        match v {
            R::Str(s) if s.contains('(') || s.contains('.') || s.contains(' ') => {
                Self::RawSql(s.clone())
            }
            R::Str(s) | R::Symbol(s) => Self::Cols(vec![s.clone()]),
            R::Array(items) => {
                let cols: Vec<String> = items
                    .iter()
                    .filter_map(|i| match i {
                        R::Str(s) | R::Symbol(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                if cols.is_empty() {
                    Self::Cols(vec!["root_account_id".to_string()])
                } else {
                    Self::Cols(cols)
                }
            }
            _ => Self::Cols(vec!["root_account_id".to_string()]),
        }
    }

    fn from_default(s: &str) -> Self {
        if s.contains('(') || s.contains('.') || s.contains(' ') {
            Self::RawSql(s.to_string())
        } else {
            Self::Cols(vec![s.to_string()])
        }
    }

    fn to_ruby(&self) -> R {
        match self {
            Self::RawSql(s) => R::Str(s.clone()),
            Self::Cols(cols) if cols.len() == 1 => R::Symbol(cols[0].clone()),
            Self::Cols(cols) => R::Array(cols.iter().map(|c| R::Symbol(c.clone())).collect()),
        }
    }

    fn sql_expr(&self, target_table: &str) -> String {
        match self {
            Self::RawSql(sql) => sql.clone(),
            Self::Cols(cols) => {
                let names: Vec<String> = cols
                    .iter()
                    .map(|c| format!("{target_table}.{c}"))
                    .collect();
                if names.len() == 1 {
                    names[0].clone()
                } else {
                    format!("COALESCE({})", names.join(", "))
                }
            }
        }
    }
}

fn parse_associations_arg(val: Option<&R>) -> Result<Vec<(String, ColSpec)>, JobError> {
    let Some(R::Hash(entries) | R::HashWithIndifferentAccess(entries)) = val else {
        return Err(JobError::new("Expected associations hash"));
    };
    let mut out = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        let name = match k {
            R::Symbol(s) | R::Str(s) => s.clone(),
            _ => continue,
        };
        out.push((name, ColSpec::from_ruby(v)));
    }
    Ok(out)
}

async fn current_shard_id(env: &Env<'_>, call: &Call) -> Result<i64, sqlx::Error> {
    if let Some(sid) = env.shard_id().or(call.shard_id) {
        return Ok(sid);
    }
    canvas_db::default_shard_id(env.pool).await
}

async fn current_db_server_id(env: &Env<'_>, call: &Call) -> Result<String, sqlx::Error> {
    let login = env.login_pool();
    let sid = current_shard_id(env, call).await?;
    let db_srv: Option<String> = sqlx::query_scalar(
        "SELECT database_server_id FROM public.switchman_shards WHERE id = $1",
    )
    .bind(sid)
    .fetch_optional(&login)
    .await?
    .flatten();
    Ok(db_srv
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if env.local { "test".into() } else { "production".into() }))
}

async fn schema_root_columns(pool: &canvas_db::PgPool) -> Result<HashSet<(String, String)>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name, column_name
         FROM information_schema.columns
         WHERE table_schema = 'public'
           AND column_name IN ('root_account_id', 'root_account_ids')",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

async fn table_has_column(
    pool: &canvas_db::PgPool,
    table: &str,
    col: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM information_schema.columns
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = $2
         )",
    )
    .bind(table)
    .bind(col)
    .fetch_one(pool)
    .await
}

fn root_col(multi_root: bool) -> &'static str {
    if multi_root {
        "root_account_ids"
    } else {
        "root_account_id"
    }
}

fn empty_root_predicate(table: &str, multi_root: bool, unfillable_where: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(u) = unfillable_where {
        parts.push(format!("NOT ({u})"));
    }
    if multi_root {
        parts.push(format!(
            "ARRAY_LENGTH(\"public\".\"{table}\".root_account_ids, 1) IS NULL"
        ));
    } else {
        parts.push(format!("\"public\".\"{table}\".root_account_id IS NULL"));
    }
    parts.join(" AND ")
}

async fn empty_root_none(
    pool: &canvas_db::PgPool,
    table: &str,
    multi_root: bool,
    unfillable_where: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let pred = empty_root_predicate(table, multi_root, unfillable_where);
    let sql = format!("SELECT NOT EXISTS(SELECT 1 FROM \"public\".\"{table}\" WHERE {pred})");
    sqlx::query_scalar(&sql).fetch_one(pool).await
}

async fn find_ids_in_ranges(
    pool: &canvas_db::PgPool,
    table: &str,
    pk: &str,
    batch_size: i64,
    start_at: Option<i64>,
    end_at: Option<i64>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let mut ranges = Vec::new();
    let mut lower = start_at;
    let mut strict_gt = false;
    loop {
        let mut conds = Vec::new();
        if let Some(lo) = lower {
            let op = if strict_gt { ">" } else { ">=" };
            conds.push(format!("\"{pk}\" {op} {lo}"));
        }
        if let Some(hi) = end_at {
            conds.push(format!("\"{pk}\" <= {hi}"));
        }
        let where_sql = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT MIN(id) FROM (
                 SELECT \"public\".\"{table}\".\"{pk}\" AS id
                 FROM \"public\".\"{table}\"
                 {where_sql}
                 ORDER BY \"{pk}\" ASC
                 LIMIT 1
             ) AS subquery"
        );
        let min_id: Option<i64> = sqlx::query_scalar(&sql).fetch_one(pool).await?;
        let Some(mn) = min_id else {
            break;
        };
        let mx = mn.saturating_add(batch_size);
        ranges.push((mn, mx));
        lower = Some(mx);
        strict_gt = true;
    }
    Ok(ranges)
}

async fn in_progress_tables(env: &Env<'_>, call: &Call) -> Result<HashSet<String>, sqlx::Error> {
    let login = env.login_pool();
    let sid = current_shard_id(env, call).await?;
    let db_srv = current_db_server_id(env, call).await?;
    let strand = format!("root_account_id_backfill/{db_srv}");
    let handlers: Vec<String> = sqlx::query_scalar(
        "SELECT handler FROM public.delayed_jobs
         WHERE strand = $1 AND shard_id = $2 AND handler IS NOT NULL",
    )
    .bind(&strand)
    .bind(sid)
    .fetch_all(&login)
    .await?;
    let mut out = HashSet::new();
    for h in handlers {
        if let Ok(parsed) = Call::parse(0, Some(sid), "", &h) {
            if let Some(R::Class(name) | R::Module(name)) = parsed.args.first() {
                out.insert(name.clone());
            }
        }
    }
    Ok(out)
}

async fn check_if_table_has_root_account(
    pool: &canvas_db::PgPool,
    model: &ModelMeta,
    cols: &HashSet<(String, String)>,
) -> Result<bool, sqlx::Error> {
    let col = root_col(model.multi_root);
    if !cols.contains(&(model.table.to_string(), col.to_string())) {
        return Ok(false);
    }
    if model.assocs.is_empty() || !model.dependencies.is_empty() {
        return empty_root_none(pool, model.table, model.multi_root, model.unfillable_where).await;
    }
    let base_pred = empty_root_predicate(model.table, model.multi_root, model.unfillable_where);
    for a in model.assocs {
        let sql = match a.kind {
            AssocKind::BelongsTo { fk, poly_type_col } => {
                let mut conds = vec![base_pred.clone(), format!("\"{}\".\"{fk}\" IS NOT NULL", model.table)];
                if let Some(ptc) = poly_type_col {
                    conds.push(format!("\"{}\".\"{ptc}\" = '{}'", model.table, a.target_class));
                }
                format!(
                    "SELECT NOT EXISTS(SELECT 1 FROM \"public\".\"{}\" WHERE {})",
                    model.table,
                    conds.join(" AND ")
                )
            }
            AssocKind::HasOne { target_fk } => {
                format!(
                    "SELECT NOT EXISTS(
                         SELECT 1 FROM \"public\".\"{}\"
                         WHERE {base_pred}
                           AND \"{}\".\"id\" IN (SELECT \"{target_fk}\" FROM \"public\".\"{}\")
                     )",
                    model.table, model.table, a.target_table
                )
            }
            AssocKind::HasOneThrough {
                through_table,
                through_fk,
                poly_type_col,
                target_fk_on_through,
            } => {
                format!(
                    "SELECT NOT EXISTS(
                         SELECT 1 FROM \"public\".\"{}\"
                         INNER JOIN \"public\".\"{through_table}\"
                           ON \"{through_table}\".\"id\" = \"{}\".\"{through_fk}\"
                         WHERE {base_pred}
                           AND \"{through_table}\".\"{poly_type_col}\" = '{}'
                           AND \"{through_table}\".\"{target_fk_on_through}\" IS NOT NULL
                     )",
                    model.table, model.table, a.target_class
                )
            }
        };
        let none: bool = sqlx::query_scalar(&sql).fetch_one(pool).await?;
        if !none {
            return Ok(false);
        }
    }
    if let Some(zeros) = model.fill_zeros_where {
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM \"public\".\"{}\" WHERE {base_pred} AND ({zeros}))",
            model.table
        );
        let any: bool = sqlx::query_scalar(&sql).fetch_one(pool).await?;
        if any {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn check_if_association_has_root_account(
    env: &Env<'_>,
    call: &Call,
    model: &ModelMeta,
    assoc: &AssocMeta,
) -> Result<bool, sqlx::Error> {
    let Some((target_table, target_multi, target_unfillable)) =
        meta::class_to_table(assoc.target_class)
    else {
        return Ok(true);
    };
    let cur_sid = current_shard_id(env, call).await?;
    let mut shard_ids = vec![cur_sid];
    if let AssocKind::BelongsTo { fk, poly_type_col } = assoc.kind {
        let mut conds = vec![format!("\"{fk}\" > {IDS_PER_SHARD}")];
        if let Some(ptc) = poly_type_col {
            conds.push(format!("\"{ptc}\" = '{}'", assoc.target_class));
        }
        let sql = format!(
            "SELECT DISTINCT (\"{fk}\" / {IDS_PER_SHARD})::bigint FROM \"public\".\"{}\" WHERE {}",
            model.table,
            conds.join(" AND ")
        );
        let extra: Vec<i64> = sqlx::query_scalar(&sql).fetch_all(env.pool).await?;
        for sid in extra {
            if !shard_ids.contains(&sid) {
                shard_ids.push(sid);
            }
        }
    }
    let login = env.login_pool();
    for sid in shard_ids {
        if sid == cur_sid {
            if !empty_root_none(env.pool, target_table, target_multi, target_unfillable).await? {
                return Ok(false);
            }
        } else if let Some(spool) = canvas_db::shards::shard_pool(&login, sid).await? {
            if !empty_root_none(&spool, target_table, target_multi, target_unfillable).await? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

async fn clean_and_filter_tables(
    env: &Env<'_>,
    call: &Call,
) -> Result<Vec<&'static ModelMeta>, sqlx::Error> {
    let cols = schema_root_columns(env.pool).await?;
    let tables_in_progress = in_progress_tables(env, call).await?;
    let mut incomplete_tables: HashSet<&'static str> = HashSet::new();
    let mut complete_tables: HashSet<&'static str> = HashSet::new();
    let mut ready = Vec::new();

    for model in MODELS {
        let col = root_col(model.multi_root);
        if !cols.contains(&(model.table.to_string(), col.to_string())) {
            incomplete_tables.insert(model.class_name);
            continue;
        }
        if tables_in_progress.contains(model.class_name)
            || complete_tables.contains(model.class_name)
            || DONE_TABLES.contains(&model.class_name)
        {
            continue;
        }
        if check_if_table_has_root_account(env.pool, model, &cols).await? {
            complete_tables.insert(model.class_name);
            continue;
        }
        incomplete_tables.insert(model.class_name);

        let mut all_deps: Vec<(&str, Option<&AssocMeta>)> = model
            .assocs
            .iter()
            .map(|a| (a.target_class, Some(a)))
            .collect();
        for dep_sym in model.dependencies {
            if let Some(dep_cls) = meta::dep_symbol_to_class(dep_sym) {
                all_deps.push((dep_cls, None));
            }
        }

        let mut prereqs_ready = true;
        for (dep_cls, assoc_opt) in all_deps {
            if complete_tables.contains(dep_cls) || DONE_TABLES.contains(&dep_cls) {
                continue;
            }
            if incomplete_tables.contains(dep_cls) || tables_in_progress.contains(dep_cls) {
                prereqs_ready = false;
                break;
            }
            if model.class_name == "CommunicationChannel" {
                let any_users: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM public.users WHERE root_account_ids IS NOT NULL)",
                )
                .fetch_one(env.pool)
                .await?;
                if !any_users {
                    prereqs_ready = false;
                    break;
                }
                continue;
            }
            let ok = match assoc_opt {
                Some(assoc) => check_if_association_has_root_account(env, call, model, assoc).await?,
                None => true,
            };
            if ok {
                complete_tables.insert(model.class_name);
            } else {
                incomplete_tables.insert(model.class_name);
                prereqs_ready = false;
                break;
            }
        }
        if prereqs_ready {
            ready.push(model);
        }
    }
    Ok(ready)
}

async fn enqueue_backfill_strand(
    env: &Env<'_>,
    call: &Call,
    method: &str,
    args: Vec<R>,
) -> Result<(), JobError> {
    let db_srv = current_db_server_id(env, call).await?;
    let mut pm = PerformableMethod::on_module(MODULE, method);
    for a in args {
        pm = pm.arg(a);
    }
    let opts = RubyOptions {
        priority: priority::MAX,
        strand: Strand::N("root_account_id_backfill".into(), Some(db_srv)),
        shard_id: call.shard_id,
        ..Default::default()
    };
    let login = env.login_pool();
    let mut conn = login.acquire().await?;
    ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("enqueue backfill strand: {e:?}")))?;
    Ok(())
}

fn run<'a>(env: &'a Env<'a>, call: &'a Call) -> Pin<Box<dyn Future<Output = Result<(), JobError>> + Send + 'a>> {
    Box::pin(async move {
        let ready = clean_and_filter_tables(env, call).await?;
        for model in ready {
            let ranges = find_ids_in_ranges(
                env.pool,
                model.table,
                model.pk,
                RUN_BATCH_SIZE,
                None,
                None,
            )
            .await?;
            let assoc_pairs: Vec<(String, ColSpec)> = model
                .assocs
                .iter()
                .map(|a| (a.assoc.to_string(), ColSpec::from_default(a.default_col)))
                .collect();
            for (min, max) in ranges {
                if !assoc_pairs.is_empty() {
                    if env.local {
                        populate_root_account_ids_inner(
                            env,
                            call,
                            model.class_name,
                            &assoc_pairs,
                            min,
                            max,
                        )
                        .await?;
                    } else {
                        let hash = R::Hash(
                            assoc_pairs
                                .iter()
                                .map(|(k, v)| (R::Symbol(k.clone()), v.to_ruby()))
                                .collect(),
                        );
                        enqueue_backfill_strand(
                            env,
                            call,
                            "populate_root_account_ids",
                            vec![
                                R::Class(model.class_name.to_string()),
                                hash,
                                R::Int(min),
                                R::Int(max),
                            ],
                        )
                        .await?;
                    }
                }
                if model.fill_zeros_where.is_some() {
                    if env.local {
                        fill_with_zeros_inner(env, model.class_name, min, max).await?;
                    } else {
                        enqueue_backfill_strand(
                            env,
                            call,
                            "fill_with_zeros",
                            vec![
                                R::Class(model.class_name.to_string()),
                                R::Int(min),
                                R::Int(max),
                            ],
                        )
                        .await?;
                    }
                }
                if !model.nonexistent_zero_assocs.is_empty() {
                    if env.local {
                        fill_nonexistent_associations_with_zeros_inner(
                            env,
                            model.class_name,
                            min,
                            max,
                        )
                        .await?;
                    } else {
                        enqueue_backfill_strand(
                            env,
                            call,
                            "fill_nonexistent_associations_with_zeros",
                            vec![
                                R::Class(model.class_name.to_string()),
                                R::Int(min),
                                R::Int(max),
                            ],
                        )
                        .await?;
                    }
                }
                if let Some(ov) = model.override_module {
                    let col = root_col(model.multi_root);
                    let any_null: bool = sqlx::query_scalar(&format!(
                        "SELECT EXISTS(SELECT 1 FROM \"public\".\"{}\" WHERE \"{col}\" IS NULL)",
                        model.table
                    ))
                    .fetch_one(env.pool)
                    .await?;
                    if any_null {
                        if env.local {
                            populate_override_inner(env, call, model.class_name, ov, min, max)
                                .await?;
                        } else {
                            enqueue_backfill_strand(
                                env,
                                call,
                                "populate_root_account_ids_override",
                                vec![
                                    R::Class(model.class_name.to_string()),
                                    R::Module(ov.to_string()),
                                    R::Int(min),
                                    R::Int(max),
                                ],
                            )
                            .await?;
                        }
                    }
                }
            }
            if let Some(ov) = model.override_module {
                if ov == "DataFixup::PopulateRootAccountIdsOnUsers" {
                    let has_shadow: bool = sqlx::query_scalar(&format!(
                        "SELECT EXISTS(SELECT 1 FROM public.users WHERE id > {IDS_PER_SHARD})"
                    ))
                    .fetch_one(env.pool)
                    .await?;
                    if has_shadow {
                        if env.local {
                            populate_override_table_inner(env, call, model.class_name, ov).await?;
                        } else {
                            enqueue_backfill_strand(
                                env,
                                call,
                                "populate_root_account_ids_override_table",
                                vec![
                                    R::Class(model.class_name.to_string()),
                                    R::Module(ov.to_string()),
                                ],
                            )
                            .await?;
                        }
                    }
                }
            }
        }
        Ok(())
    })
}

async fn perform_populate_root_account_ids(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model_name = class_arg(call.args.first(), "table")?;
    let assocs = parse_associations_arg(call.args.get(1))?;
    let min = int_arg(call.args.get(2), "min")?;
    let max = int_arg(call.args.get(3), "max")?;
    populate_root_account_ids_inner(env, call, &model_name, &assocs, min, max).await
}

struct DynAssoc {
    target_table: String,
    target_class: String,
    kind: DynAssocKind,
}

enum DynAssocKind {
    BelongsTo { fk: String, poly_type_col: Option<String> },
    HasOne { target_fk: String },
    HasOneThrough {
        through_table: String,
        through_fk: String,
        poly_type_col: String,
        target_fk_on_through: String,
    },
}

async fn resolve_assoc(
    pool: &canvas_db::PgPool,
    model_name: &str,
    table: &str,
    assoc_name: &str,
) -> Result<DynAssoc, JobError> {
    if let Some(model) = meta::find_model(model_name) {
        if let Some(a) = model.assocs.iter().find(|a| a.assoc == assoc_name) {
            let kind = match a.kind {
                AssocKind::BelongsTo { fk, poly_type_col } => DynAssocKind::BelongsTo {
                    fk: fk.to_string(),
                    poly_type_col: poly_type_col.map(str::to_string),
                },
                AssocKind::HasOne { target_fk } => DynAssocKind::HasOne {
                    target_fk: target_fk.to_string(),
                },
                AssocKind::HasOneThrough {
                    through_table,
                    through_fk,
                    poly_type_col,
                    target_fk_on_through,
                } => DynAssocKind::HasOneThrough {
                    through_table: through_table.to_string(),
                    through_fk: through_fk.to_string(),
                    poly_type_col: poly_type_col.to_string(),
                    target_fk_on_through: target_fk_on_through.to_string(),
                },
            };
            return Ok(DynAssoc {
                target_table: a.target_table.to_string(),
                target_class: a.target_class.to_string(),
                kind,
            });
        }
    }
    // Generic schema fallback via information_schema.columns.
    let fk_candidate = format!("{assoc_name}_id");
    let target_table = if assoc_name.ends_with('s') {
        assoc_name.to_string()
    } else {
        format!("{assoc_name}s")
    };
    let target_class = assoc_name
        .split('_')
        .map(|part| {
            let mut ch = part.chars();
            match ch.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
            }
        })
        .collect::<String>();
    if table_has_column(pool, table, &fk_candidate).await? {
        return Ok(DynAssoc {
            target_table,
            target_class,
            kind: DynAssocKind::BelongsTo {
                fk: fk_candidate,
                poly_type_col: None,
            },
        });
    }
    if table_has_column(pool, table, "context_id").await?
        && table_has_column(pool, table, "context_type").await?
    {
        return Ok(DynAssoc {
            target_table,
            target_class,
            kind: DynAssocKind::BelongsTo {
                fk: "context_id".to_string(),
                poly_type_col: Some("context_type".to_string()),
            },
        });
    }
    Err(JobError::new(format!(
        "Cannot resolve association {assoc_name} on {model_name} ({table})"
    )))
}

async fn populate_root_account_ids_inner(
    env: &Env<'_>,
    call: &Call,
    model_name: &str,
    associations: &[(String, ColSpec)],
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    let model_opt = meta::find_model(model_name);
    let (table, pk, ignore_cross_shard) = match model_opt {
        Some(m) => (m.table.to_string(), m.pk.to_string(), m.ignore_cross_shard),
        None => {
            let Some((tbl, _, _)) = meta::class_to_table(model_name) else {
                return Err(JobError::new(format!("Unknown model: {model_name}")));
            };
            (tbl.to_string(), "id".to_string(), false)
        }
    };

    let ranges = find_ids_in_ranges(
        env.pool,
        &table,
        &pk,
        INNER_BATCH_SIZE,
        Some(min),
        Some(max),
    )
    .await?;

    for (batch_min, batch_max) in ranges {
        for (assoc_name, col_spec) in associations {
            let assoc = resolve_assoc(env.pool, model_name, &table, assoc_name).await?;
            let effective_col = if assoc.target_table == "accounts"
                && matches!(col_spec, ColSpec::Cols(v) if v.len() == 1 && v[0] == "root_account_id")
            {
                ColSpec::RawSql(RESOLVED_ACCOUNT_SQL.to_string())
            } else {
                col_spec.clone()
            };
            let account_id_expr = effective_col.sql_expr(&assoc.target_table);
            let sql = match &assoc.kind {
                DynAssocKind::BelongsTo { fk, poly_type_col } => {
                    let poly = poly_type_col
                        .as_deref()
                        .map(|c| format!(" AND \"{table}\".\"{c}\" = '{}'", assoc.target_class))
                        .unwrap_or_default();
                    format!(
                        "UPDATE \"public\".\"{table}\"
                         SET root_account_id = {account_id_expr}
                         FROM \"public\".\"{}\"
                         WHERE \"{}\".\"id\" = \"{table}\".\"{fk}\"{poly}
                           AND \"{table}\".\"{pk}\" BETWEEN $1 AND $2
                           AND \"{table}\".root_account_id IS NULL",
                        assoc.target_table, assoc.target_table
                    )
                }
                DynAssocKind::HasOne { target_fk } => {
                    format!(
                        "UPDATE \"public\".\"{table}\"
                         SET root_account_id = {account_id_expr}
                         FROM \"public\".\"{}\"
                         WHERE \"{}\".\"{target_fk}\" = \"{table}\".\"id\"
                           AND \"{table}\".\"{pk}\" BETWEEN $1 AND $2
                           AND \"{table}\".root_account_id IS NULL",
                        assoc.target_table, assoc.target_table
                    )
                }
                DynAssocKind::HasOneThrough {
                    through_table,
                    through_fk,
                    poly_type_col,
                    target_fk_on_through,
                } => {
                    format!(
                        "UPDATE \"public\".\"{table}\"
                         SET root_account_id = {account_id_expr}
                         FROM \"public\".\"{through_table}\", \"public\".\"{}\"
                         WHERE \"{through_table}\".\"{poly_type_col}\" = '{}'
                           AND \"{through_table}\".\"id\" = \"{table}\".\"{through_fk}\"
                           AND \"{}\".\"id\" = \"{through_table}\".\"{target_fk_on_through}\"
                           AND \"{table}\".\"{pk}\" BETWEEN $1 AND $2
                           AND \"{table}\".root_account_id IS NULL",
                        assoc.target_table, assoc.target_class, assoc.target_table
                    )
                }
            };
            sqlx::query(&sql)
                .bind(batch_min)
                .bind(batch_max)
                .execute(env.pool)
                .await?;

            if !ignore_cross_shard {
                fill_cross_shard_associations(
                    env,
                    &table,
                    &pk,
                    batch_min,
                    batch_max,
                    &assoc,
                    &account_id_expr,
                )
                .await?;
            }
        }
    }

    unlock_next_backfill_job(env, call, model_name).await
}

async fn fill_cross_shard_associations(
    env: &Env<'_>,
    table: &str,
    pk: &str,
    batch_min: i64,
    batch_max: i64,
    assoc: &DynAssoc,
    account_id_expr: &str,
) -> Result<(), JobError> {
    let (fk, poly_clause, target_table) = match &assoc.kind {
        DynAssocKind::BelongsTo { fk, poly_type_col } => {
            let poly = poly_type_col
                .as_deref()
                .map(|c| format!(" AND \"{table}\".\"{c}\" = '{}'", assoc.target_class))
                .unwrap_or_default();
            (fk.as_str(), poly, assoc.target_table.as_str())
        }
        DynAssocKind::HasOneThrough {
            through_table,
            through_fk,
            ..
        } => (through_fk.as_str(), String::new(), through_table.as_str()),
        DynAssocKind::HasOne { .. } => return Ok(()),
    };

    let min_sql = format!(
        "SELECT MIN(\"{fk}\") FROM \"public\".\"{table}\"
         WHERE \"{pk}\" BETWEEN $1 AND $2
           AND root_account_id IS NULL{poly_clause}
           AND \"{fk}\" > $3"
    );
    let mut min_fk: Option<i64> = sqlx::query_scalar(&min_sql)
        .bind(batch_min)
        .bind(batch_max)
        .bind(IDS_PER_SHARD)
        .fetch_one(env.pool)
        .await?;

    let login = env.login_pool();
    while let Some(cur_min) = min_fk {
        let foreign_shard_id = cur_min / IDS_PER_SHARD;
        let next_bound = (foreign_shard_id + 1) * IDS_PER_SHARD;
        if let Some(spool) = canvas_db::shards::shard_pool(&login, foreign_shard_id).await? {
            let fks_sql = format!(
                "SELECT \"{fk}\" FROM \"public\".\"{table}\"
                 WHERE \"{pk}\" BETWEEN $1 AND $2
                   AND root_account_id IS NULL{poly_clause}
                   AND \"{fk}\" >= $3 AND \"{fk}\" < $4"
            );
            let global_fks: Vec<i64> = sqlx::query_scalar(&fks_sql)
                .bind(batch_min)
                .bind(batch_max)
                .bind(cur_min)
                .bind(next_bound)
                .fetch_all(env.pool)
                .await?;
            let local_ids: Vec<i64> = global_fks.iter().map(|id| id % IDS_PER_SHARD).collect();
            if !local_ids.is_empty() {
                let target_sql = format!(
                    "SELECT {account_id_expr} AS root_id, \"{target_table}\".\"id\"
                     FROM \"public\".\"{target_table}\"
                     WHERE \"{target_table}\".\"id\" = ANY($1)"
                );
                let rows: Vec<(Option<i64>, i64)> = sqlx::query_as(&target_sql)
                    .bind(&local_ids)
                    .fetch_all(&spool)
                    .await?;
                let mut grouped: HashMap<Option<i64>, Vec<i64>> = HashMap::new();
                for (root_id, lid) in rows {
                    let g_fk = foreign_shard_id * IDS_PER_SHARD + lid;
                    let g_root = root_id.map(|r| {
                        if r > IDS_PER_SHARD {
                            r
                        } else {
                            foreign_shard_id * IDS_PER_SHARD + r
                        }
                    });
                    grouped.entry(g_root).or_default().push(g_fk);
                }
                for (g_root, g_fks) in grouped {
                    let upd = format!(
                        "UPDATE \"public\".\"{table}\"
                         SET root_account_id = $1
                         WHERE \"{pk}\" BETWEEN $2 AND $3
                           AND root_account_id IS NULL{poly_clause}
                           AND \"{fk}\" >= $4 AND \"{fk}\" < $5
                           AND \"{fk}\" = ANY($6)"
                    );
                    sqlx::query(&upd)
                        .bind(g_root)
                        .bind(batch_min)
                        .bind(batch_max)
                        .bind(cur_min)
                        .bind(next_bound)
                        .bind(&g_fks)
                        .execute(env.pool)
                        .await?;
                }
            }
        }
        min_fk = sqlx::query_scalar(&min_sql)
            .bind(batch_min)
            .bind(batch_max)
            .bind(next_bound)
            .fetch_one(env.pool)
            .await?;
    }
    Ok(())
}

async fn perform_fill_with_zeros(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model_name = class_arg(call.args.first(), "table")?;
    let min = int_arg(call.args.get(1), "min")?;
    let max = int_arg(call.args.get(2), "max")?;
    fill_with_zeros_inner(env, &model_name, min, max).await
}

async fn fill_with_zeros_inner(
    env: &Env<'_>,
    model_name: &str,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    let Some(model) = meta::find_model(model_name) else {
        return Ok(());
    };
    let Some(criteria) = model.fill_zeros_where else {
        return Ok(());
    };
    let ranges = find_ids_in_ranges(
        env.pool,
        model.table,
        model.pk,
        INNER_BATCH_SIZE,
        Some(min),
        Some(max),
    )
    .await?;
    let sql = format!(
        "UPDATE \"public\".\"{}\"
         SET root_account_id = 0
         WHERE \"{}\" BETWEEN $1 AND $2
           AND root_account_id IS NULL
           AND ({criteria})",
        model.table, model.pk
    );
    for (batch_min, batch_max) in ranges {
        sqlx::query(&sql)
            .bind(batch_min)
            .bind(batch_max)
            .execute(env.pool)
            .await?;
    }
    Ok(())
}

async fn perform_fill_nonexistent_associations_with_zeros(
    env: &Env<'_>,
    call: &Call,
) -> Result<(), JobError> {
    let model_name = class_arg(call.args.first(), "table")?;
    let min = int_arg(call.args.get(1), "min")?;
    let max = int_arg(call.args.get(2), "max")?;
    fill_nonexistent_associations_with_zeros_inner(env, &model_name, min, max).await
}

async fn fill_nonexistent_associations_with_zeros_inner(
    env: &Env<'_>,
    model_name: &str,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    let Some(model) = meta::find_model(model_name) else {
        return Ok(());
    };
    if model.nonexistent_zero_assocs.is_empty() {
        return Ok(());
    }
    let ranges = find_ids_in_ranges(
        env.pool,
        model.table,
        model.pk,
        INNER_BATCH_SIZE,
        Some(min),
        Some(max),
    )
    .await?;
    for (batch_min, batch_max) in ranges {
        for assoc_name in model.nonexistent_zero_assocs {
            let Some(assoc) = model.assocs.iter().find(|a| a.assoc == *assoc_name) else {
                continue;
            };
            let AssocKind::BelongsTo { fk, poly_type_col } = assoc.kind else {
                continue;
            };
            let poly = poly_type_col
                .map(|c| format!(" AND \"{}\".\"{c}\" = '{}'", model.table, assoc.target_class))
                .unwrap_or_default();
            let sql = format!(
                "UPDATE \"public\".\"{}\"
                 SET root_account_id = 0
                 WHERE \"{}\" BETWEEN $1 AND $2
                   AND root_account_id IS NULL{poly}
                   AND \"{fk}\" < $3
                   AND NOT EXISTS (
                       SELECT 1 FROM \"public\".\"{}\"
                       WHERE \"{}\".\"id\" = \"{}\".\"{fk}\"
                   )",
                model.table, model.pk, assoc.target_table, assoc.target_table, model.table
            );
            sqlx::query(&sql)
                .bind(batch_min)
                .bind(batch_max)
                .bind(IDS_PER_SHARD)
                .execute(env.pool)
                .await?;
        }
    }
    Ok(())
}

async fn perform_populate_override(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model_name = class_arg(call.args.first(), "table")?;
    let override_mod = class_arg(call.args.get(1), "override_module")?;
    let min = int_arg(call.args.get(2), "min")?;
    let max = int_arg(call.args.get(3), "max")?;
    populate_override_inner(env, call, &model_name, &override_mod, min, max).await
}

async fn populate_override_inner(
    env: &Env<'_>,
    call: &Call,
    model_name: &str,
    override_mod: &str,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    match override_mod {
        "DataFixup::PopulateRootAccountIdOnAssetUserAccesses" => {
            override_asset_user_accesses(env, min, max).await?;
        }
        "DataFixup::PopulateRootAccountIdsOnCommunicationChannels" => {
            override_communication_channels(env, call, min, max).await?;
        }
        "DataFixup::PopulateRootAccountIdsOnLearningOutcomes" => {
            override_learning_outcomes(env, min, max).await?;
        }
        "DataFixup::PopulateRootAccountIdsOnUsers" => {
            override_users_populate(env, min, max).await?;
        }
        other => {
            return Err(JobError::new(format!(
                "Unknown populate override module: {other}"
            )));
        }
    }
    unlock_next_backfill_job(env, call, model_name).await
}

async fn perform_populate_override_table(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let model_name = class_arg(call.args.first(), "table")?;
    let override_mod = class_arg(call.args.get(1), "override_module")?;
    populate_override_table_inner(env, call, &model_name, &override_mod).await
}

async fn populate_override_table_inner(
    env: &Env<'_>,
    call: &Call,
    model_name: &str,
    override_mod: &str,
) -> Result<(), JobError> {
    match override_mod {
        "DataFixup::PopulateRootAccountIdsOnUsers" => {
            override_users_populate_table(env, call).await?;
        }
        other => {
            return Err(JobError::new(format!(
                "Unknown populate_table override module: {other}"
            )));
        }
    }
    unlock_next_backfill_job(env, call, model_name).await
}

async fn override_asset_user_accesses(
    env: &Env<'_>,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    for (asset_type, target_table) in [
        ("attachment", "attachments"),
        ("calendar_event", "calendar_events"),
        ("group", "groups"),
        ("course", "courses"),
    ] {
        let sql = format!(
            "UPDATE public.asset_user_accesses
             SET root_account_id = \"{target_table}\".root_account_id
             FROM public.\"{target_table}\"
             WHERE asset_user_accesses.id BETWEEN $1 AND $2
               AND asset_user_accesses.context_type = 'User'
               AND asset_user_accesses.asset_code LIKE $3
               AND \"{target_table}\".id = CAST(reverse(split_part(reverse(asset_user_accesses.asset_code), '_', 1)) AS bigint)"
        );
        sqlx::query(&sql)
            .bind(min)
            .bind(max)
            .bind(format!("%{asset_type}%"))
            .execute(env.pool)
            .await?;
    }
    sqlx::query(
        "UPDATE public.asset_user_accesses
         SET root_account_id = 0
         WHERE id BETWEEN $1 AND $2
           AND context_type = 'User'
           AND asset_code LIKE '%user\\_%'
           AND root_account_id IS NULL",
    )
    .bind(min)
    .bind(max)
    .execute(env.pool)
    .await?;
    Ok(())
}

async fn override_communication_channels(
    env: &Env<'_>,
    call: &Call,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    let ranges = find_ids_in_ranges(
        env.pool,
        "communication_channels",
        "id",
        INNER_BATCH_SIZE,
        Some(min),
        Some(max),
    )
    .await?;
    for (batch_min, batch_max) in ranges {
        sqlx::query(
            "UPDATE public.communication_channels
             SET root_account_ids = u.root_account_ids
             FROM public.users u
             WHERE u.id = communication_channels.user_id
               AND communication_channels.id BETWEEN $1 AND $2
               AND communication_channels.root_account_ids IS NULL
               AND communication_channels.id < $3",
        )
        .bind(batch_min)
        .bind(batch_max)
        .bind(IDS_PER_SHARD)
        .execute(env.pool)
        .await?;

        let shadow_users: Vec<i64> = sqlx::query_scalar(
            "SELECT cc.user_id
             FROM public.communication_channels cc
             INNER JOIN public.users u ON u.id = cc.user_id
             WHERE cc.id BETWEEN $1 AND $2
               AND cc.root_account_ids IS NULL
               AND cc.id >= $3
             ORDER BY cc.id ASC",
        )
        .bind(batch_min)
        .bind(batch_max)
        .bind(IDS_PER_SHARD)
        .fetch_all(env.pool)
        .await?;
        for uid in shadow_users {
            if env.local {
                // Inline equivalent of User#update_root_account_ids for local shard.
                sqlx::query(
                    "UPDATE public.communication_channels
                     SET root_account_ids = u.root_account_ids
                     FROM public.users u
                     WHERE u.id = $1 AND communication_channels.user_id = $1",
                )
                .bind(uid)
                .execute(env.pool)
                .await?;
            } else {
                let pm = PerformableMethod::on_record("User", uid, "update_root_account_ids");
                let opts = RubyOptions {
                    max_attempts: 5,
                    shard_id: call.shard_id,
                    ..Default::default()
                };
                let login = env.login_pool();
                let mut conn = login.acquire().await?;
                ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
                    .await
                    .map_err(|e| JobError::new(format!("enqueue update_root_account_ids: {e:?}")))?;
            }
        }
    }
    Ok(())
}

async fn override_learning_outcomes(
    env: &Env<'_>,
    min: i64,
    max: i64,
) -> Result<(), JobError> {
    let ranges = find_ids_in_ranges(
        env.pool,
        "learning_outcomes",
        "id",
        INNER_BATCH_SIZE,
        Some(min),
        Some(max),
    )
    .await?;
    for (batch_min, batch_max) in ranges {
        let root_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM public.accounts
             WHERE root_account_id = 0 AND id != 0
             ORDER BY id ASC",
        )
        .fetch_all(env.pool)
        .await?;
        if root_ids.len() == 1 {
            sqlx::query(
                "UPDATE public.learning_outcomes
                 SET root_account_ids = ARRAY[$1::bigint]
                 WHERE id BETWEEN $2 AND $3 AND context_id IS NULL",
            )
            .bind(root_ids[0])
            .bind(batch_min)
            .bind(batch_max)
            .execute(env.pool)
            .await?;
        } else {
            sqlx::query(
                "UPDATE public.learning_outcomes
                 SET root_account_ids = (
                     SELECT ARRAY(
                         SELECT DISTINCT e
                         FROM unnest(array_cat(
                             learning_outcomes.root_account_ids,
                             (SELECT array_agg(DISTINCT ct.root_account_id)
                              FROM public.content_tags ct
                              WHERE ct.tag_type = 'learning_outcome_association'
                                AND ct.associated_asset_type = 'LearningOutcomeGroup'
                                AND ct.content_type = 'LearningOutcome'
                                AND ct.content_id = learning_outcomes.id)
                         )) AS a(e)
                         ORDER BY e
                     )
                 )
                 WHERE id BETWEEN $1 AND $2 AND context_id IS NULL",
            )
            .bind(batch_min)
            .bind(batch_max)
            .execute(env.pool)
            .await?;
        }

        sqlx::query(
            "UPDATE public.learning_outcomes
             SET root_account_ids = ARRAY[c.root_account_id]
             FROM public.courses c
             WHERE c.id = learning_outcomes.context_id
               AND learning_outcomes.context_type = 'Course'
               AND learning_outcomes.id BETWEEN $1 AND $2
               AND (learning_outcomes.root_account_ids IS NULL OR learning_outcomes.root_account_ids = '{}')",
        )
        .bind(batch_min)
        .bind(batch_max)
        .execute(env.pool)
        .await?;

        sqlx::query(
            "UPDATE public.learning_outcomes
             SET root_account_ids = ARRAY[COALESCE(NULLIF(a.root_account_id, 0), a.id)]
             FROM public.accounts a
             WHERE a.id = learning_outcomes.context_id
               AND learning_outcomes.context_type = 'Account'
               AND learning_outcomes.id BETWEEN $1 AND $2
               AND (learning_outcomes.root_account_ids IS NULL OR learning_outcomes.root_account_ids = '{}')",
        )
        .bind(batch_min)
        .bind(batch_max)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn override_users_populate(env: &Env<'_>, min: i64, max: i64) -> Result<(), JobError> {
    if min >= IDS_PER_SHARD {
        return Ok(());
    }
    let clamped_max = max.min(IDS_PER_SHARD);
    let ranges = find_ids_in_ranges(
        env.pool,
        "users",
        "id",
        INNER_BATCH_SIZE,
        Some(min),
        Some(clamped_max),
    )
    .await?;
    for (batch_min, batch_max) in ranges {
        sqlx::query(
            "UPDATE public.users
             SET root_account_ids = (
                 SELECT ARRAY(
                     SELECT DISTINCT e
                     FROM unnest(array_cat(
                         users.root_account_ids,
                         (SELECT array_agg(DISTINCT uaa.root_account_id)
                          FROM public.user_account_associations uaa
                          WHERE uaa.user_id = users.id)
                     )) AS a(e)
                     ORDER BY e
                 )
             )
             WHERE id BETWEEN $1 AND $2",
        )
        .bind(batch_min)
        .bind(batch_max)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn override_users_populate_table(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let source_shard_id = current_shard_id(env, call).await?;
    let mut min_id: Option<i64> = sqlx::query_scalar(
        "SELECT MIN(id) FROM public.users WHERE id > $1",
    )
    .bind(IDS_PER_SHARD)
    .fetch_one(env.pool)
    .await?;
    let login = env.login_pool();
    while let Some(cur_min) = min_id {
        let foreign_shard_id = cur_min / IDS_PER_SHARD;
        let upper = (foreign_shard_id + 1) * IDS_PER_SHARD;
        if let Some(spool) = canvas_db::shards::shard_pool(&login, foreign_shard_id).await? {
            let rows: Vec<(i64, Vec<i64>)> = sqlx::query_as(
                "SELECT user_id, array_agg(DISTINCT root_account_id)
                 FROM public.user_account_associations
                 WHERE user_id >= $1 AND user_id < $2
                 GROUP BY user_id",
            )
            .bind(cur_min)
            .bind(upper)
            .fetch_all(env.pool)
            .await?;
            for (uid, roots) in rows {
                let translated: Vec<i64> = roots
                    .into_iter()
                    .map(|id| {
                        let global = if id > IDS_PER_SHARD {
                            id
                        } else {
                            source_shard_id * IDS_PER_SHARD + id
                        };
                        if global / IDS_PER_SHARD == foreign_shard_id {
                            global % IDS_PER_SHARD
                        } else {
                            global
                        }
                    })
                    .collect();
                let local_uid = uid % IDS_PER_SHARD;
                sqlx::query(
                    "UPDATE public.users
                     SET root_account_ids = (
                         SELECT ARRAY(
                             SELECT DISTINCT e
                             FROM unnest(array_cat(users.root_account_ids, $1::bigint[])) AS a(e)
                             ORDER BY e
                         )
                     )
                     WHERE id = $2",
                )
                .bind(&translated)
                .bind(local_uid)
                .execute(&spool)
                .await?;
            }
        }
        min_id = sqlx::query_scalar("SELECT MIN(id) FROM public.users WHERE id >= $1")
            .bind(upper)
            .fetch_one(env.pool)
            .await?;
    }
    Ok(())
}

async fn unlock_next_backfill_job(
    env: &Env<'_>,
    call: &Call,
    model_name: &str,
) -> Result<(), JobError> {
    let Some((table, multi, unfillable)) = meta::class_to_table(model_name) else {
        return Ok(());
    };
    if !empty_root_none(env.pool, table, multi, unfillable).await? {
        return Ok(());
    }
    if env.local {
        run(env, call).await?;
    } else {
        let sid = current_shard_id(env, call).await?;
        let pm = PerformableMethod::on_module(MODULE, "run");
        let opts = RubyOptions {
            priority: priority::LOWER,
            singleton: Some(format!("root_account_id_backfill_strand_{sid}")),
            shard_id: call.shard_id,
            ..Default::default()
        };
        let login = env.login_pool();
        let mut conn = login.acquire().await?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("enqueue unlock run: {e:?}")))?;
    }
    Ok(())
}
