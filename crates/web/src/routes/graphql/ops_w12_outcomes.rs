//! Outcome management mutations (`ui/shared/outcomes/graphql/Management.js`), Apollo
//! documents only: `UpdateLearningOutcome`, `CreateLearningOutcome`,
//! `CreateLearningOutcomeGroup`, `MoveOutcomeLinks`, `DeleteOutcomeLinks`,
//! `SetOutcomeFriendlyDescription`.
//!
//! Only the success paths are served. Every validation error, execution error
//! (not found, insufficient permission) and global (site admin) context falls
//! back to Rails with a named reason.

use super::raised::db_err;
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::graphql_w12_outcomes as wdb;
use canvas_db::outcomes_rubrics_rows::{self as ordb, LearningOutcomeGroupRow, LearningOutcomeRow};
use canvas_db::outcomes_rubrics_writes::{self as writes, NewOutcome, UpdateOutcome};
use canvas_jobs::progress as jprogress;
use canvas_jobs::queue::{OnConflict, Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby_job, shard_id_from_default};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::after_write::RubyError;
use crate::api::Fallback;
use crate::routes::outcomes_rubrics::common::{
    ContextObj, OutcomeCriterion, OutcomeRating, Perm, scope_for_context,
};
use crate::user_content::{self, Owner, Req};

use super::doc::doc_hash;
use super::helpers::{Prepared, data_response, path_invalid_input, prepare_relay_or_legacy_id, prepared_list_error, root_field_error_t};
use crate::api::find::where_id;
use super::variables::required_variable;
use super::{GqlRequest, Outcome};

const DOC_UPDATE_OUTCOME: &str = r#"
mutation UpdateLearningOutcome($input: UpdateLearningOutcomeInput!) {
  updateLearningOutcome(input: $input) {
    learningOutcome {
      _id
      title
      displayName
      description
      calculationMethod
      calculationInt
      masteryPoints
      pointsPossible
      ratings {
        description
        points
        __typename
      }
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_CREATE_OUTCOME: &str = r#"
mutation CreateLearningOutcome($input: CreateLearningOutcomeInput!) {
  createLearningOutcome(input: $input) {
    learningOutcome {
      _id
      title
      displayName
      description
      calculationMethod
      calculationInt
      masteryPoints
      pointsPossible
      ratings {
        description
        points
        __typename
      }
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_CREATE_GROUP: &str = r#"
mutation CreateLearningOutcomeGroup($input: CreateLearningOutcomeGroupInput!) {
  createLearningOutcomeGroup(input: $input) {
    learningOutcomeGroup {
      _id
      title
      description
      vendorGuid
      parentOutcomeGroup {
        _id
        title
        __typename
      }
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_MOVE_LINKS: &str = r#"
mutation MoveOutcomeLinks($input: MoveOutcomeLinksInput!) {
  moveOutcomeLinks(input: $input) {
    movedOutcomeLinks {
      _id
      group {
        _id
        title
        __typename
      }
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_DELETE_LINKS: &str = r#"
mutation DeleteOutcomeLinks($input: DeleteOutcomeLinksInput!) {
  deleteOutcomeLinks(input: $input) {
    deletedOutcomeLinkIds
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_SET_FRIENDLY: &str = r#"
mutation SetOutcomeFriendlyDescription($input: SetFriendlyDescriptionInput!) {
  setFriendlyDescription(input: $input) {
    outcomeFriendlyDescription {
      _id
      description
      __typename
    }
    errors {
      attribute
      message
      __typename
    }
    __typename
  }
}
"#;

const DOC_IMPORT_OUTCOMES: &str = r#"
mutation ImportOutcomes($input: ImportOutcomesInput!) {
  importOutcomes(input: $input) {
    errors {
      attribute
      message
      __typename
    }
    progress {
      _id
      state
      __typename
    }
    __typename
  }
}
"#;

const CALCULATION_METHODS: &[&str] = &[
    "decaying_average",
    "weighted_average",
    "standard_decaying_average",
    "n_mastery",
    "highest",
    "latest",
    "average",
];

struct Hashes {
    update: String,
    create: String,
    group: String,
    move_links: String,
    delete_links: String,
    friendly: String,
    import: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        update: doc_hash(DOC_UPDATE_OUTCOME),
        create: doc_hash(DOC_CREATE_OUTCOME),
        group: doc_hash(DOC_CREATE_GROUP),
        move_links: doc_hash(DOC_MOVE_LINKS),
        delete_links: doc_hash(DOC_DELETE_LINKS),
        friendly: doc_hash(DOC_SET_FRIENDLY),
        import: doc_hash(DOC_IMPORT_OUTCOMES),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "UpdateLearningOutcome" if dh == h.update => Some(update_outcome(req).await),
        "CreateLearningOutcome" if dh == h.create => Some(create_outcome(req).await),
        "CreateLearningOutcomeGroup" if dh == h.group => Some(create_group(req).await),
        "MoveOutcomeLinks" if dh == h.move_links => Some(move_links(req).await),
        "DeleteOutcomeLinks" if dh == h.delete_links => Some(delete_links(req).await),
        "SetOutcomeFriendlyDescription" if dh == h.friendly => Some(set_friendly(req).await),
        "ImportOutcomes" if dh == h.import => Some(import_outcomes(req).await),
        _ => None,
    }
}

// ---- shared helpers ----


fn input(req: &GqlRequest) -> Option<&Map<String, Value>> {
    req.variables.get("input").and_then(Value::as_object)
}

/// The context's type and id: `load_ctx` gives only an Account or a Course.
fn context_pair(ctx: &ContextObj) -> (&'static str, i64) {
    ctx.context_pair().expect("load_ctx gives an Account or a Course")
}

/// A `String` argument: absent, explicit null, or a string.
fn opt_string(input: &Map<String, Value>, key: &str) -> Result<Option<Option<String>>, Fallback> {
    match input.get(key) {
        None => Ok(None),
        // a `String` or null, already coerced
        Some(v) => Ok(Some(v.as_str().map(str::to_string))),
    }
}

/// `input[key]` (`[ID!]!`) through `relay_or_legacy_ids_prepare_func(ty)`, then `.map(&:to_i).uniq`.
fn parse_ids(
    req: &GqlRequest,
    raw: Option<&Value>,
    ty: &str,
    field: &str,
) -> Result<Vec<i64>, Outcome> {
    let Some(val) = raw else {
        return Err(required_variable(req, "input"));
    };
    if val.is_null() {
        return Err(required_variable(req, "input"));
    }
    let items = super::helpers::list_items(Some(val));
    let mut out: Vec<i64> = Vec::with_capacity(items.len());
    for item in items {
        let raw_text = super::helpers::id_text(item);
        let text = match prepare_relay_or_legacy_id(&raw_text, ty) {
            Prepared::Id(t) => t,
            Prepared::WrongType => return Err(Err(prepared_list_error())),
            Prepared::InvalidInput => return Err(path_invalid_input(req, &[field], &raw_text)),
        };
        let id = ruby_to_i(&text);
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Ruby `String#to_i`: leading optional sign + ASCII digits, or 0.
fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    let v = digits.parse::<i64>().unwrap_or(0);
    if neg { -v } else { v }
}

/// `input[key]` (an `ID!`, already coerced) through
/// `relay_or_legacy_id_prepare_func(ty)`: the id text, `None` for the
/// prepare's error value, or Rails' `Invalid input` on mutation `field`.
fn prepared(
    req: &GqlRequest,
    input: &Map<String, Value>,
    key: &str,
    ty: &str,
    field: &str,
) -> Result<Option<String>, Outcome> {
    let Some(raw) = input.get(key).filter(|v| !v.is_null()).map(super::helpers::id_text) else {
        return Err(required_variable(req, "input"));
    };
    super::helpers::prepared_root_id(req, &raw, ty, field)
}

/// Optional `ID` through `relay_or_legacy_id_prepare_func(ty)`:
/// `Ok(None)` when absent/null, `Ok(Some(Some(t)))` when valid, `Ok(Some(None))` when wrong type.
fn prepared_opt(
    req: &GqlRequest,
    input: &Map<String, Value>,
    key: &str,
    ty: &str,
    field: &str,
) -> Result<Option<Option<String>>, Outcome> {
    let Some(raw) = input.get(key).filter(|v| !v.is_null()).map(super::helpers::id_text) else {
        return Ok(None);
    };
    super::helpers::prepared_root_id(req, &raw, ty, field).map(Some)
}

/// Resolved context for an outcome or outcome group: `Account`, `Course`, `Global` (when
/// `context_type`/`context_id` are nil or `LearningOutcomeGroup`), or `Missing` (dangling FK).
enum LoadedCtx {
    Found(ContextObj),
    Missing,
}

async fn load_ctx(
    req: &GqlRequest,
    context_type: Option<&str>,
    context_id: Option<i64>,
) -> Result<LoadedCtx, Fallback> {
    match (context_type, context_id) {
        (None, _) | (_, None) | (Some("LearningOutcomeGroup"), _) => {
            Ok(LoadedCtx::Found(ContextObj::Global))
        }
        (Some(ty @ ("Account" | "Course")), Some(id)) => Ok(match find_ctx(req, ty, id).await? {
            Some(c) => LoadedCtx::Found(c),
            None => LoadedCtx::Missing,
        }),
        _ => Ok(LoadedCtx::Missing),
    }
}

/// `Account` or `Course` `.find_by(id:)`.
async fn find_ctx(req: &GqlRequest, context_type: &str, id: i64) -> Result<Option<ContextObj>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    Ok(match context_type {
        "Account" => ordb::find_account(pool, id).await.map_err(db_err)?.map(ContextObj::Account),
        _ => ordb::find_course(pool, id).await.map_err(db_err)?.map(ContextObj::Course),
    })
}

/// `context.grants_right?(current_user, session, :manage_outcomes)` for Account/Course,
/// or `Account.site_admin.grants_right?(current_user, session, :manage_global_outcomes)` for Global.
async fn manage<'a>(req: &'a GqlRequest, ctx: &ContextObj) -> Result<(Perm<'a>, bool), Fallback> {
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(ctx, me), &OutcomesRubricsScope::default()).await?;
    let right = match ctx {
        ContextObj::Global => "manage_global_outcomes",
        _ => "manage_outcomes",
    };
    let can = perm.context_grants(ctx, me, right).await?;
    Ok((perm, can))
}

fn root_id(req: &GqlRequest, ctx: &ContextObj) -> i64 {
    ctx.root_account_id(req.call.ctx.domain_root_account.id)
}

/// `sanitize_field :description, CanvasSanitize::SANITIZE`.
fn sanitize_description(d: &str) -> Result<String, Fallback> {
    crate::user_content::sanitize(d)
}

fn too_long(s: Option<&str>, max: usize) -> bool {
    s.is_some_and(|v| v.chars().count() > max)
}

fn format_int_commas(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn default_method(new_decaying: bool) -> &'static str {
    if new_decaying { "standard_decaying_average" } else { "decaying_average" }
}

fn default_int(method: &str) -> Option<i64> {
    match method {
        "decaying_average" | "standard_decaying_average" | "weighted_average" => Some(65),
        "n_mastery" => Some(5),
        _ => None,
    }
}

fn valid_int_range(method: &str) -> Option<(i64, i64)> {
    match method {
        "decaying_average" | "weighted_average" => Some((1, 99)),
        "standard_decaying_average" => Some((50, 99)),
        "n_mastery" => Some((1, 10)),
        _ => None,
    }
}

fn valid_int(method: &str, int: Option<i64>) -> bool {
    match valid_int_range(method) {
        Some((lo, hi)) => int.is_some_and(|v| (lo..=hi).contains(&v)),
        None => int.is_none(),
    }
}

/// ActiveModel validations for `LearningOutcome` in declaration order.
/// `short_desc_attr`: `Some("title")` for `UpdateLearningOutcome`, `None` for `CreateLearningOutcome`.
fn validate_outcome_fields(
    title: &str,
    display_name: Option<&str>,
    vendor_guid: Option<&str>,
    description: Option<&str>,
    method: &str,
    calc_int: Option<i64>,
    short_desc_attr: Option<&'static str>,
) -> Vec<(Option<&'static str>, String)> {
    let mut errs: Vec<(Option<&'static str>, String)> = Vec::new();
    if let Some(d) = description {
        if !d.trim().is_empty() && d.chars().count() > 65535 {
            errs.push((Some("description"), "is too long (maximum is 65535 characters)".into()));
        }
    }
    if title.chars().count() > 255 {
        errs.push((short_desc_attr, "is too long (maximum is 255 characters)".into()));
    }
    if let Some(vg) = vendor_guid {
        if vg.chars().count() > 255 {
            errs.push((Some("vendorGuid"), "is too long (maximum is 255 characters)".into()));
        }
    }
    if let Some(dn) = display_name {
        if !dn.trim().is_empty() && dn.chars().count() > 255 {
            errs.push((Some("displayName"), "is too long (maximum is 255 characters)".into()));
        }
    }
    let valid_method = CALCULATION_METHODS.contains(&method);
    if !valid_method {
        let list = CALCULATION_METHODS
            .iter()
            .map(|m| format!("\"{m}\""))
            .collect::<Vec<_>>()
            .join(", ");
        errs.push((
            Some("calculationMethod"),
            format!("calculation_method must be one of the following: [{list}]"),
        ));
    }
    if title.trim().is_empty() {
        errs.push((short_desc_attr, "can't be blank".into()));
    }
    if valid_method && !valid_int(method, calc_int) {
        match valid_int_range(method) {
            None => errs.push((
                Some("calculationInt"),
                "A calculation value is not used with this calculation method".into(),
            )),
            Some((lo, hi)) => {
                let val_s = calc_int.map(format_int_commas).unwrap_or_default();
                errs.push((
                    Some("calculationInt"),
                    format!(
                        "'{val_s}' is not a valid value for this calculation method. The value must be between '{lo}' and '{hi}'"
                    ),
                ));
            }
        }
    }
    errs
}

fn val_errors_json(errors: &[(Option<&str>, String)]) -> Value {
    Value::Array(
        errors
            .iter()
            .map(|(attr, msg)| json!({"attribute": attr, "message": msg, "__typename": "ValidationError"}))
            .collect(),
    )
}

/// `adjust_calculation_method`.
fn adjust_method(m: Option<String>, new_decaying: bool) -> Option<String> {
    m.map(|m| match m.as_str() {
        "weighted_average" if new_decaying => "decaying_average".into(),
        "standard_decaying_average" if !new_decaying => "decaying_average".into(),
        _ => m,
    })
}

struct RatingsInput {
    any_key: bool,
    calculation_method: Option<String>,
    calculation_int: Option<i64>,
    mastery_points: Option<f64>,
    ratings: Option<Vec<OutcomeRating>>,
}

/// `BaseLearningOutcomeMutation#ratings_attrs` (only truthy values are used).
fn ratings_input(input: &Map<String, Value>) -> RatingsInput {
    let any_key = ["calculationMethod", "calculationInt", "masteryPoints", "ratings"]
        .iter()
        .any(|k| input.contains_key(*k));
    let calculation_method = input.get("calculationMethod").and_then(Value::as_str).map(str::to_string);
    let calculation_int = input.get("calculationInt").and_then(Value::as_i64);
    let mastery_points = input.get("masteryPoints").and_then(Value::as_f64);
    let ratings = match input.get("ratings") {
        None | Some(Value::Null) => None,
        items => Some(
            super::helpers::list_items(items)
                .iter()
                .filter_map(Value::as_object)
                .map(|obj| OutcomeRating {
                    description: obj.get("description").and_then(Value::as_str).unwrap_or("No Comment").to_string(),
                    points: obj.get("points").and_then(Value::as_f64).unwrap_or(0.0),
                    mastery: None,
                    color: None,
                })
                .collect(),
        ),
    };
    RatingsInput { any_key, calculation_method, calculation_int, mastery_points, ratings }
}

/// `LearningOutcome#rubric_criterion=`: ratings sorted by `sort_by { |r| r[:points] }.reverse`,
/// mastery defaulting to the top rating (or 500 `NoMethodError` if empty ratings & nil mastery).
fn build_criterion(
    mut ratings: Vec<OutcomeRating>,
    mastery: Option<f64>,
    title: &str,
) -> Result<OutcomeCriterion, Fallback> {
    for r in &mut ratings {
        r.mastery = None;
        r.color = None;
    }
    // Matches Ruby's `ratings.sort_by { |r| r[:points] }.reverse` (stable asc, then reverse).
    ratings.sort_by(|a, b| a.points.partial_cmp(&b.points).unwrap_or(std::cmp::Ordering::Equal));
    ratings.reverse();
    let top = ratings.first().map(|r| r.points);
    let mp = match mastery.or(top) {
        Some(v) => v,
        None => {
            return Err(Fallback::after_write(RubyError {
                class: "NoMethodError",
                message: "undefined method '[]' for nil".into(),
            }));
        }
    };
    Ok(OutcomeCriterion {
        description: title.to_string(),
        mastery_points: Some(mp),
        points_possible: top,
        ratings,
    })
}

/// Encodes `OutcomeCriterion` into outcome `data` YAML, preserving `:points_possible: nil`
/// when `ratings` is empty (matching Ruby `criterion[:points_possible] = criterion.dig(:ratings, 0, :points)`).
fn encode_criterion_into_data(crit: &OutcomeCriterion, existing: Option<&str>) -> Result<String, Fallback> {
    if crit.points_possible.is_some() {
        return crit.encode_into_data(existing);
    }
    let mut root_entries = match existing.filter(|s| !s.trim().is_empty()) {
        Some(raw) => match crate::api::raised::yaml(raw)? {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => entries,
            Yaml::Nil => vec![],
            _ => vec![],
        },
        None => vec![],
    };
    let ratings_yaml: Vec<Yaml> = crit
        .ratings
        .iter()
        .map(|r| {
            Yaml::Hash(vec![
                (Yaml::Symbol("description".into()), Yaml::Str(r.description.clone())),
                (Yaml::Symbol("points".into()), Yaml::Float(r.points)),
            ])
        })
        .collect();
    let crit_val = Yaml::Hash(vec![
        (Yaml::Symbol("description".into()), Yaml::Str(crit.description.clone())),
        (Yaml::Symbol("ratings".into()), Yaml::Array(ratings_yaml)),
        (
            Yaml::Symbol("mastery_points".into()),
            crit.mastery_points.map(Yaml::Float).unwrap_or(Yaml::Nil),
        ),
        (Yaml::Symbol("points_possible".into()), Yaml::Nil),
    ]);
    if let Some((_, slot)) = root_entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "rubric_criterion"))
    {
        *slot = crit_val;
    } else {
        root_entries.push((Yaml::Symbol("rubric_criterion".into()), crit_val));
    }
    Ok(yaml::encode(&Yaml::Hash(root_entries)))
}

/// Computes `LearningOutcome#infer_root_account_ids` when `root_account_ids` is empty.
async fn infer_root_account_ids(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    outcome_id: i64,
    existing: Option<&[i64]>,
) -> Result<Vec<i64>, Fallback> {
    if let Some(r) = existing {
        if !r.is_empty() {
            return Ok(r.to_vec());
        }
    }
    let mut ids: Vec<i64> = Vec::new();
    match ctx {
        ContextObj::Account(a) => {
            let rid = a.root_account_id.filter(|&r| r != 0).unwrap_or(a.id);
            ids.push(rid);
        }
        ContextObj::Course(c) => ids.push(c.root_account_id),
        ContextObj::Global => {}
    }
    let linked = wdb::outcome_linked_root_account_ids(pool, outcome_id)
        .await
        .map_err(db_err)?;
    for rid in linked {
        if !ids.contains(&rid) {
            ids.push(rid);
        }
    }
    Ok(ids)
}

/// Checks `LearningOutcome#rollup_relevant_changes?` and enqueues rollup jobs when
/// `outcomes_rollup_propagation` is enabled.
#[allow(clippy::too_many_arguments)]
async fn maybe_rollup_calculation(
    req: &GqlRequest,
    perm: &Perm<'_>,
    ctx: &ContextObj,
    outcome_id: i64,
    old_method: Option<&str>,
    new_method: &str,
    old_int: Option<i16>,
    new_int: Option<i16>,
    old_data: Option<&str>,
    new_data: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut relevant = old_method != Some(new_method) || old_int != new_int;
    if !relevant && old_data != new_data {
        let old_c = OutcomeCriterion::from_yaml(old_data).ok();
        let new_c = OutcomeCriterion::from_yaml(new_data).ok();
        if let (Some(oc), Some(nc)) = (old_c, new_c) {
            let ratings_diff = oc.ratings.len() != nc.ratings.len()
                || oc.ratings.iter().zip(&nc.ratings).any(|(a, b)| {
                    a.description != b.description || a.points != b.points
                });
            if ratings_diff || oc.mastery_points != nc.mastery_points || oc.points_possible != nc.points_possible {
                relevant = true;
            }
        } else {
            relevant = true;
        }
    }
    if !relevant {
        return Ok(());
    }
    if !perm.site_admin_feature_enabled("outcomes_rollup_propagation").await? {
        return Ok(());
    }
    let pool = req.call.ctx.app.db.default_pool();
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let shard_id = shard_id_from_default(default_shard);
    match ctx {
        ContextObj::Course(c) => {
            let student_ids = wdb::active_course_student_ids(pool, c.id).await.map_err(db_err)?;
            let run_at = now + chrono::Duration::minutes(1);
            let mut conn = pool.acquire().await.map_err(db_err)?;
            for sid in student_ids {
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_class(
                        "Outcomes::StudentOutcomeRollupCalculationService",
                        "call",
                    )
                    .kwargs(vec![
                        ("course_id".into(), RubyValue::Int(c.id)),
                        ("student_id".into(), RubyValue::Int(sid)),
                    ]),
                );
                let opts = RubyOptions {
                    singleton: Some(format!("calculate_for_student:{}:{sid}", c.id)),
                    on_conflict: Some(OnConflict::Overwrite),
                    run_at: Some(run_at),
                    shard_id,
                    ..RubyOptions::default()
                };
                enqueue_ruby_job(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        ContextObj::Account(a) => {
            if perm
                .site_admin_feature_enabled("account_outcome_rollup_orchestrator")
                .await?
            {
                let mut conn = pool.acquire().await.map_err(db_err)?;
                let progress = jprogress::create(
                    &mut conn,
                    "account_outcome_rollup_orchestrator",
                    "Account",
                    a.id,
                    None,
                    now,
                )
                .await
                .map_err(db_err)?;
                jprogress::set_message(
                    &mut conn,
                    progress.id,
                    "Processing outcome rollup calculations",
                    now,
                )
                .await
                .map_err(db_err)?;
                let mut opts = ruby::progress_job_options(shard_id);
                opts.priority = priority::LOW;
                opts.singleton = Some(format!("AccountOutcomeRollupOrchestrator:{}:{outcome_id}", a.id));
                opts.on_conflict = Some(OnConflict::UseEarliest);
                opts.max_attempts = 3;
                let kwargs = vec![
                    ("account_id".into(), RubyValue::Int(a.id)),
                    ("outcome_id".into(), RubyValue::Int(outcome_id)),
                ];
                ruby::progress_process_job(
                    &mut conn,
                    &progress,
                    ruby::Target::Class("Outcomes::AccountOutcomeRollupOrchestrator".into()),
                    "perform_rollup_calculation",
                    vec![],
                    kwargs,
                    opts,
                    false,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
        }
        ContextObj::Global => {}
    }
    Ok(())
}

/// `LearningOutcome#propagate_changes_to_rubrics`: inline in test, delayed job in prod.
async fn propagate_changes_to_rubrics(
    req: &GqlRequest,
    perm: &Perm<'_>,
    outcome: &LearningOutcomeRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if !req.call.ctx.app.test_mode {
        let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "LearningOutcome",
            outcome.id,
            "update_associated_rubrics",
        ));
        let opts = RubyOptions {
            shard_id: shard_id_from_default(default_shard),
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(db_err)?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        return Ok(());
    }
    let rubrics = wdb::updateable_rubrics_for_outcome(pool, outcome.id)
        .await
        .map_err(db_err)?;
    if rubrics.is_empty() {
        return Ok(());
    }
    let outcome_crit = OutcomeCriterion::from_yaml(outcome.data.as_deref()).ok();
    for rubric in &rubrics {
        let Some(raw) = rubric.data.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Ok(Yaml::Array(mut criteria)) = yaml::decode(raw) else {
            continue;
        };
        let r_root = rubric.root_account_id.unwrap_or(req.call.ctx.domain_root_account.id);
        let r_alms = perm
            .account_feature_enabled(r_root, "account_level_mastery_scales")
            .await?;
        let mut changed = false;
        let mut total_points = 0.0_f64;
        for c in &mut criteria {
            let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = c else {
                continue;
            };
            let matches_outcome = entries.iter().any(|(k, v)| {
                matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "learning_outcome_id")
                    && matches!(v, Yaml::Int(id) if *id == outcome.id)
            });
            if matches_outcome {
                changed = true;
                let set_field = |entries: &mut Vec<(Yaml, Yaml)>, key: &str, val: Yaml| {
                    if let Some((_, slot)) = entries
                        .iter_mut()
                        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
                    {
                        *slot = val;
                    } else {
                        entries.push((Yaml::Symbol(key.into()), val));
                    }
                };
                set_field(entries, "description", Yaml::Str(outcome.short_description.clone()));
                set_field(
                    entries,
                    "long_description",
                    outcome
                        .description
                        .clone()
                        .map(Yaml::Str)
                        .unwrap_or(Yaml::Nil),
                );
                if !r_alms {
                    let crit_id = entries
                        .iter()
                        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "id"))
                        .and_then(|(_, v)| match v {
                            Yaml::Str(s) => Some(s.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    let pp = outcome_crit.as_ref().and_then(|oc| oc.points_possible);
                    let mp = outcome_crit.as_ref().and_then(|oc| oc.mastery_points);
                    set_field(entries, "points", pp.map(Yaml::Float).unwrap_or(Yaml::Nil));
                    set_field(entries, "mastery_points", mp.map(Yaml::Float).unwrap_or(Yaml::Nil));
                    let new_ratings: Vec<Yaml> = match &outcome_crit {
                        None => vec![],
                        Some(oc) => oc
                            .ratings
                            .iter()
                            .enumerate()
                            .map(|(idx, r)| {
                                let desc = if r.description.trim().is_empty() {
                                    "No Description".to_string()
                                } else {
                                    r.description.trim().to_string()
                                };
                                Yaml::Hash(vec![
                                    (Yaml::Symbol("description".into()), Yaml::Str(desc)),
                                    (Yaml::Symbol("long_description".into()), Yaml::Str(String::new())),
                                    (Yaml::Symbol("points".into()), Yaml::Float(r.points)),
                                    (Yaml::Symbol("criterion_id".into()), Yaml::Str(crit_id.clone())),
                                    (Yaml::Symbol("id".into()), Yaml::Str(format!("{}_{}", rubric.id, idx))),
                                ])
                            })
                            .collect(),
                    };
                    set_field(entries, "ratings", Yaml::Array(new_ratings));
                }
            }
            let ignore = entries.iter().any(|(k, v)| {
                matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "ignore_for_scoring")
                    && matches!(v, Yaml::Bool(true))
            });
            if !ignore {
                let pts = entries
                    .iter()
                    .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "points"))
                    .map(|(_, v)| match v {
                        Yaml::Float(f) => *f,
                        Yaml::Int(i) => *i as f64,
                        _ => 0.0,
                    })
                    .unwrap_or(0.0);
                total_points += pts;
            }
        }
        if changed {
            let encoded = yaml::encode(&Yaml::Array(criteria));
            wdb::update_rubric_data(pool, rubric.id, &encoded, total_points, now)
                .await
                .map_err(db_err)?;
        }
    }
    Ok(())
}

fn has_criterion(data: Option<&str>) -> bool {
    data.is_some_and(|d| d.contains("rubric_criterion"))
}

fn outcome_json(o: &LearningOutcomeRow, alms: bool) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(o.id.to_string()));
    m.insert("title".into(), Value::String(o.short_description.clone()));
    m.insert("displayName".into(), json!(o.display_name));
    m.insert("description".into(), json!(o.description));
    if alms {
        for k in ["calculationMethod", "calculationInt", "masteryPoints", "pointsPossible", "ratings"] {
            m.insert(k.into(), Value::Null);
        }
    } else {
        let crit = OutcomeCriterion::from_yaml(o.data.as_deref())?;
        m.insert("calculationMethod".into(), json!(o.calculation_method));
        m.insert("calculationInt".into(), json!(o.calculation_int));
        m.insert("masteryPoints".into(), json!(crit.mastery_points));
        m.insert("pointsPossible".into(), json!(crit.points_possible));
        let ratings: Vec<Value> = crit
            .ratings
            .iter()
            .map(|r| json!({"description": r.description, "points": r.points, "__typename": "ProficiencyRating"}))
            .collect();
        m.insert("ratings".into(), Value::Array(ratings));
    }
    m.insert("__typename".into(), Value::String("LearningOutcome".into()));
    Ok(Value::Object(m))
}

fn payload(req: &GqlRequest, field: &str, typename: &str, mut body: Map<String, Value>) -> Outcome {
    body.insert("__typename".into(), Value::String(typename.into()));
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

fn errors_json(errors: &[(i64, String)]) -> Value {
    Value::Array(
        errors
            .iter()
            .map(|(id, msg)| json!({"attribute": id.to_string(), "message": msg, "__typename": "ValidationError"}))
            .collect(),
    )
}

// ---- UpdateLearningOutcome ----

async fn update_outcome(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "updateLearningOutcome";
    let id = match prepared(req, input, "id", "LearningOutcome", FIELD) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let found = match id.as_deref().and_then(where_id) {
        Some(n) => ordb::outcomes_by_ids(pool, &[n])
            .await
            .map_err(db_err)?
            .into_iter()
            .find(|o| o.workflow_state == "active"),
        None => None,
    };
    let Some(outcome) = found else {
        // the prepare's error value interpolates as its message
        let id = id.unwrap_or_else(|| "expected an id for LearningOutcome".into());
        return root_field_error_t(req, FIELD, "unable to find LearningOutcome for id %{id}", &[("id", id.as_str())]).await;
    };
    let ctx = match load_ctx(req, outcome.context_type.as_deref(), outcome.context_id).await? {
        LoadedCtx::Found(c) => c,
        LoadedCtx::Missing => {
            return root_field_error_t(req, FIELD, "insufficient permissions", &[]).await;
        }
    };
    let (perm, can) = manage(req, &ctx).await?;
    if !can {
        return root_field_error_t(req, FIELD, "insufficient permissions", &[]).await;
    }
    let root = root_id(req, &ctx);
    let alms = match &ctx {
        ContextObj::Global => false,
        _ => perm.account_feature_enabled(root, "account_level_mastery_scales").await?,
    };
    let ri = ratings_input(input);
    if ri.any_key && alms {
        return root_field_error_t(
            req,
            FIELD,
            "individual ratings data input with acount_level_mastery_scale FF enabled",
            &[],
        )
        .await;
    }
    let new_decaying = perm
        .account_feature_enabled(root, "outcomes_new_decaying_average_calculation")
        .await?;

    // `title: String!`
    let Some(title) = input.get("title").and_then(Value::as_str).map(str::to_string) else {
        return super::variables::required_variable(req, "input");
    };
    let display_name = match opt_string(input, "displayName")? {
        Some(v) => v,
        None => outcome.display_name.clone(),
    };
    let vendor_guid = match opt_string(input, "vendorGuid")? {
        Some(v) => v,
        None => outcome.vendor_guid.clone(),
    };
    let description = match opt_string(input, "description")? {
        Some(Some(d)) => Some(sanitize_description(&d)?),
        Some(None) => None,
        None => outcome.description.clone(),
    };

    // rubric criterion (`update_rubric_criterion` + `rubric_criterion=`) and
    // `infer_defaults`' description sync.
    let mut data = outcome.data.clone();
    if ri.mastery_points.is_some() || ri.ratings.is_some() {
        let existing = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        let ratings = ri.ratings.clone().unwrap_or(existing.ratings);
        let crit = build_criterion(ratings, ri.mastery_points, &title)?;
        data = Some(encode_criterion_into_data(&crit, outcome.data.as_deref())?);
    } else if has_criterion(outcome.data.as_deref()) {
        let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        if crit.description != title {
            crit.description = title.clone();
            data = Some(encode_criterion_into_data(&crit, outcome.data.as_deref())?);
        }
    }

    // calculation method callbacks
    let old_m = outcome.calculation_method.clone();
    let old_i = outcome.calculation_int.map(i64::from);
    let mut m = ri.calculation_method.clone().or(old_m.clone());
    let mut i = if ri.calculation_int.is_some() { ri.calculation_int } else { old_i };
    m = adjust_method(m, new_decaying);
    if m == old_m {
        if m.is_none() {
            m = Some(default_method(new_decaying).into());
        }
        if i.is_none() {
            i = default_int(m.as_deref().unwrap_or(""));
        }
    }
    let method = m.unwrap_or_default();
    let m_changed = Some(method.as_str()) != old_m.as_deref();
    if m_changed && (i == old_i || matches!(method.as_str(), "highest" | "latest" | "average")) {
        i = default_int(&method);
    }
    let val_errs = validate_outcome_fields(
        &title,
        display_name.as_deref(),
        vendor_guid.as_deref(),
        description.as_deref(),
        &method,
        i,
        Some("title"),
    );
    if !val_errs.is_empty() {
        let mut body = Map::new();
        body.insert("learningOutcome".into(), Value::Null);
        body.insert("errors".into(), val_errors_json(&val_errs));
        return payload(req, FIELD, "UpdateLearningOutcomePayload", body);
    }
    let calc_int_i16 = i.map(|v| v as i16);

    let inferred_roots = if outcome.root_account_ids.as_ref().is_none_or(Vec::is_empty) {
        Some(infer_root_account_ids(pool, &ctx, outcome.id, outcome.root_account_ids.as_deref()).await?)
    } else {
        None
    };

    let desc_changed = description != outcome.description;
    let uc_req = Req::from(&req.call);
    let assoc = if desc_changed {
        let owner = Owner {
            class: "LearningOutcome",
            id: Some(outcome.id),
            context: ctx.context_pair(),
            root_account_id: matches!(ctx, ContextObj::Account(_) | ContextObj::Course(_)).then_some(root),
            concern: None,
        };
        Some(
            user_content::plan_associations(&uc_req, description.as_deref(), &owner, Some(req.user_id))
                .await?,
        )
    } else {
        None
    };

    let rubric_fields_changed =
        data != outcome.data || title != outcome.short_description || desc_changed;
    let changed = rubric_fields_changed
        || display_name != outcome.display_name
        || vendor_guid != outcome.vendor_guid
        || Some(method.as_str()) != outcome.calculation_method.as_deref()
        || calc_int_i16 != outcome.calculation_int
        || inferred_roots.is_some();

    let old_method = outcome.calculation_method.clone();
    let old_int_i16 = outcome.calculation_int;
    let old_data = outcome.data.clone();

    let updated = if changed {
        let u = writes::update_outcome(
            pool,
            &UpdateOutcome {
                id: outcome.id,
                short_description: &title,
                display_name: display_name.as_deref(),
                description: description.as_deref(),
                vendor_guid: vendor_guid.as_deref(),
                data: data.as_deref(),
                calculation_method: &method,
                calculation_int: calc_int_i16,
                now,
            },
        )
        .await
        .map_err(db_err)?;
        if let Some(ref roots) = inferred_roots {
            wdb::set_outcome_root_account_ids(pool, outcome.id, roots)
                .await
                .map_err(db_err)?;
        }
        if let Some(ref a) = assoc {
            a.apply(&uc_req, outcome.id)
                .await
                .map_err(Fallback::after_write)?;
        }
        if rubric_fields_changed {
            propagate_changes_to_rubrics(req, &perm, &u, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        maybe_rollup_calculation(
            req,
            &perm,
            &ctx,
            outcome.id,
            old_method.as_deref(),
            &method,
            old_int_i16,
            calc_int_i16,
            old_data.as_deref(),
            data.as_deref(),
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        u
    } else {
        outcome
    };

    let mut body = Map::new();
    body.insert("learningOutcome".into(), outcome_json(&updated, alms).map_err(Fallback::after_write)?);
    body.insert("errors".into(), Value::Null);
    payload(req, "updateLearningOutcome", "UpdateLearningOutcomePayload", body)
}

// ---- CreateLearningOutcome ----

/// `LearningOutcomeGroup.active.find_by(id:)` of a [`prepared`] id, or
/// `raise GraphQL::ExecutionError, I18n.t(missing)` on mutation `field`.
async fn active_group(
    req: &GqlRequest,
    id: Option<String>,
    field: &str,
    missing: &str,
) -> Result<LearningOutcomeGroupRow, Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let row = match id.as_deref().and_then(where_id) {
        Some(n) => ordb::find_active_outcome_group_any(pool, n).await.map_err(|e| Err(db_err(e)))?,
        None => None,
    };
    match row {
        Some(g) => Ok(g),
        None => Err(root_field_error_t(req, field, missing, &[]).await),
    }
}

async fn touch_group_chain(req: &GqlRequest, group_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    writes::touch_outcome_group_chain(pool, group_id, now).await.map_err(db_err)
}

async fn create_outcome(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "createLearningOutcome";
    let group = match prepared(req, input, "groupId", "LearningOutcomeGroup", FIELD) {
        Ok(id) => match active_group(req, id, FIELD, "group not found").await {
            Ok(g) => g,
            Err(out) => return out,
        },
        Err(out) => return out,
    };
    let ctx = match load_ctx(req, group.context_type.as_deref(), group.context_id).await? {
        LoadedCtx::Found(c) => c,
        LoadedCtx::Missing => {
            return root_field_error_t(req, FIELD, "insufficient permission", &[]).await;
        }
    };
    let ri = ratings_input(input);
    let (perm, can) = manage(req, &ctx).await?;
    if ri.any_key {
        let groot = match group.root_account_id {
            Some(r) => r,
            None => crate::site_admin::id(&req.call.ctx).await?,
        };
        if perm.account_feature_enabled(groot, "account_level_mastery_scales").await? {
            return root_field_error_t(
                req,
                FIELD,
                "individual ratings data input with acount_level_mastery_scale FF enabled",
                &[],
            )
            .await;
        }
    }
    // `check_permission` runs after `attrs` (the ratings check above)
    if !can {
        return root_field_error_t(req, FIELD, "insufficient permission", &[]).await;
    }
    let root = root_id(req, &ctx);
    let is_global = matches!(ctx, ContextObj::Global);
    let alms = if is_global {
        false
    } else {
        perm.account_feature_enabled(root, "account_level_mastery_scales").await?
    };
    let new_decaying = perm
        .account_feature_enabled(root, "outcomes_new_decaying_average_calculation")
        .await?;

    // `title: String!`
    let Some(title) = input.get("title").and_then(Value::as_str).map(str::to_string) else {
        return super::variables::required_variable(req, "input");
    };
    let display_name = opt_string(input, "displayName")?.flatten();
    let vendor_guid = opt_string(input, "vendorGuid")?.flatten();
    let description = match opt_string(input, "description")?.flatten() {
        Some(d) => Some(sanitize_description(&d)?),
        None => None,
    };

    let data = if ri.mastery_points.is_some() || ri.ratings.is_some() {
        let crit = build_criterion(ri.ratings.clone().unwrap_or_default(), ri.mastery_points, &title)?;
        Some(encode_criterion_into_data(&crit, None)?)
    } else {
        None
    };
    let method = adjust_method(ri.calculation_method.clone(), new_decaying)
        .unwrap_or_else(|| default_method(new_decaying).into());
    let int = ri.calculation_int.or_else(|| default_int(&method));
    let val_errs = validate_outcome_fields(
        &title,
        display_name.as_deref(),
        vendor_guid.as_deref(),
        description.as_deref(),
        &method,
        int,
        None,
    );
    if !val_errs.is_empty() {
        let mut body = Map::new();
        body.insert("learningOutcome".into(), Value::Null);
        body.insert("errors".into(), val_errors_json(&val_errs));
        return payload(req, FIELD, "CreateLearningOutcomePayload", body);
    }
    let calc_int_i16 = int.map(|v| v as i16);

    let uc_req = Req::from(&req.call);
    let assoc = if description.as_deref().is_some_and(|d| !d.is_empty()) {
        let owner = Owner {
            class: "LearningOutcome",
            id: None,
            context: ctx.context_pair(),
            root_account_id: (!is_global).then_some(root),
            concern: None,
        };
        Some(
            user_content::plan_associations(&uc_req, description.as_deref(), &owner, Some(req.user_id))
                .await?,
        )
    } else {
        None
    };

    let (ct_opt, cid_opt, code_opt, roots): (Option<&str>, Option<i64>, Option<String>, Vec<i64>) =
        match ctx.context_pair() {
            Some((ct, cid)) => (
                Some(ct),
                Some(cid),
                Some(format!("{}_{}", ct.to_ascii_lowercase(), cid)),
                vec![root],
            ),
            None => (None, None, None, vec![]),
        };
    let outcome = writes::create_outcome(
        pool,
        &NewOutcome {
            context_type: ct_opt,
            context_id: cid_opt,
            context_code: code_opt.as_deref(),
            short_description: &title,
            display_name: display_name.as_deref(),
            description: description.as_deref(),
            vendor_guid: vendor_guid.as_deref(),
            data: data.as_deref(),
            calculation_method: &method,
            calculation_int: calc_int_i16,
            root_account_ids: &roots,
            now,
        },
    )
    .await
    .map_err(db_err)?;

    if let Some(ref a) = assoc {
        a.apply(&uc_req, outcome.id)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `outcome_group.add_outcome(record)`
    touch_group_chain(req, group.id, now).await?;
    match (ct_opt, cid_opt, code_opt.as_deref()) {
        (Some(ct), Some(cid), Some(code)) => {
            writes::create_outcome_link(
                pool,
                group.id,
                outcome.id,
                &outcome.short_description,
                ct,
                cid,
                code,
                root,
                now,
            )
            .await
            .map_err(db_err)?;
            wdb::touch_context(pool, ct, cid, now).await.map_err(db_err)?;
        }
        _ => {
            wdb::create_global_outcome_link(pool, group.id, outcome.id, &outcome.short_description, now)
                .await
                .map_err(db_err)?;
        }
    }

    let mut body = Map::new();
    body.insert("learningOutcome".into(), outcome_json(&outcome, alms).map_err(Fallback::after_write)?);
    body.insert("errors".into(), Value::Null);
    payload(req, "createLearningOutcome", "CreateLearningOutcomePayload", body)
}

// ---- CreateLearningOutcomeGroup ----

async fn create_group(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "createLearningOutcomeGroup";
    let parent = match prepared(req, input, "id", "LearningOutcomeGroup", FIELD) {
        Ok(id) => match active_group(req, id, FIELD, "Group not found").await {
            Ok(g) => g,
            Err(out) => return out,
        },
        Err(out) => return out,
    };
    let ctx = match load_ctx(req, parent.context_type.as_deref(), parent.context_id).await? {
        LoadedCtx::Found(c) => c,
        LoadedCtx::Missing => {
            return root_field_error_t(req, FIELD, "Insufficient permissions", &[]).await;
        }
    };
    if !manage(req, &ctx).await?.1 {
        return root_field_error_t(req, FIELD, "Insufficient permissions", &[]).await;
    }
    // `title: String!`
    let Some(title) = input.get("title").and_then(Value::as_str).map(str::to_string) else {
        return super::variables::required_variable(req, "input");
    };
    let vendor_guid = opt_string(input, "vendorGuid")?.flatten();
    let description = match opt_string(input, "description")?.flatten() {
        Some(d) => Some(sanitize_description(&d)?),
        None => None,
    };
    let mut val_errs: Vec<(Option<&str>, String)> = Vec::new();
    if let Some(ref vg) = vendor_guid {
        if vg.chars().count() > 255 {
            val_errs.push((Some("vendorGuid"), "is too long (maximum is 255 characters)".into()));
        }
    }
    if let Some(ref d) = description {
        if !d.trim().is_empty() && d.chars().count() > 65535 {
            val_errs.push((Some("description"), "is too long (maximum is 65535 characters)".into()));
        }
    }
    if !title.trim().is_empty() && title.chars().count() > 255 {
        val_errs.push((Some("title"), "is too long (maximum is 255 characters)".into()));
    }
    if title.trim().is_empty() {
        val_errs.push((Some("title"), "can't be blank".into()));
    }
    if !val_errs.is_empty() {
        let mut body = Map::new();
        body.insert("learningOutcomeGroup".into(), Value::Null);
        body.insert("errors".into(), val_errors_json(&val_errs));
        return payload(req, FIELD, "CreateLearningOutcomeGroupPayload", body);
    }
    let root_opt = match ctx {
        ContextObj::Global => None,
        _ => Some(root_id(req, &ctx)),
    };
    let uc_req = Req::from(&req.call);
    let assoc = if description.as_deref().is_some_and(|d| !d.is_empty()) {
        let owner = Owner {
            class: "LearningOutcomeGroup",
            id: None,
            context: ctx.context_pair(),
            root_account_id: root_opt,
            concern: None,
        };
        Some(
            user_content::plan_associations(&uc_req, description.as_deref(), &owner, Some(req.user_id))
                .await?,
        )
    } else {
        None
    };
    let (ct_opt, cid_opt) = match ctx.context_pair() {
        Some((ct, cid)) => (Some(ct), Some(cid)),
        None => (None, None),
    };
    let id = wdb::insert_child_group(
        pool,
        ct_opt,
        cid_opt,
        parent.id,
        &title,
        description.as_deref(),
        vendor_guid.as_deref(),
        root_opt,
        now,
    )
    .await
    .map_err(db_err)?;
    if let Some(ref a) = assoc {
        a.apply(&uc_req, id).await.map_err(Fallback::after_write)?;
    }

    let mut group = Map::new();
    group.insert("_id".into(), Value::String(id.to_string()));
    group.insert("title".into(), Value::String(title));
    group.insert("description".into(), json!(description));
    group.insert("vendorGuid".into(), json!(vendor_guid));
    group.insert(
        "parentOutcomeGroup".into(),
        json!({"_id": parent.id.to_string(), "title": parent.title, "__typename": "LearningOutcomeGroup"}),
    );
    group.insert("__typename".into(), Value::String("LearningOutcomeGroup".into()));
    let mut body = Map::new();
    body.insert("learningOutcomeGroup".into(), Value::Object(group));
    body.insert("errors".into(), Value::Null);
    payload(req, "createLearningOutcomeGroup", "CreateLearningOutcomeGroupPayload", body)
}

// ---- MoveOutcomeLinks ----

async fn move_links(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "moveOutcomeLinks";
    // both arguments' prepares run before `resolve`
    let ids = match parse_ids(req, input.get("outcomeLinkIds"), "ContentTag", FIELD) {
        Ok(ids) => ids,
        Err(out) => return out,
    };
    let group = match prepared(req, input, "groupId", "LearningOutcomeGroup", FIELD) {
        Ok(id) => match active_group(req, id, FIELD, "Group not found").await {
            Ok(g) => g,
            Err(out) => return out,
        },
        Err(out) => return out,
    };
    let ctx = match load_ctx(req, group.context_type.as_deref(), group.context_id).await? {
        LoadedCtx::Found(c) => c,
        LoadedCtx::Missing => {
            return root_field_error_t(req, FIELD, "Insufficient permission", &[]).await;
        }
    };
    if !manage(req, &ctx).await?.1 {
        return root_field_error_t(req, FIELD, "Insufficient permission", &[]).await;
    }
    let links = match ctx.context_pair() {
        Some(pair) => wdb::active_links(pool, &ids, Some(pair)).await.map_err(db_err)?,
        None => wdb::active_global_links(pool, &ids).await.map_err(db_err)?,
    };
    let errors: Vec<(i64, String)> = ids
        .iter()
        .filter(|id| !links.iter().any(|l| l.id == **id))
        .map(|id| (*id, "Could not find associated outcome in this context".to_string()))
        .collect();
    for link in &links {
        if link.associated_asset_id != group.id {
            wdb::set_link_group(pool, link.id, group.id, now).await.map_err(db_err)?;
            wdb::touch_context(pool, &link.context_type, link.context_id, now)
                .await
                .map_err(db_err)?;
        }
    }
    if !links.is_empty() {
        touch_group_chain(req, group.id, now).await?;
    }
    let link_ids: Vec<i64> = links.iter().map(|l| l.id).collect();
    let moved = wdb::tags_unordered(pool, &link_ids).await.map_err(db_err)?;
    let group_json =
        json!({"_id": group.id.to_string(), "title": group.title, "__typename": "LearningOutcomeGroup"});
    let moved_json: Vec<Value> = moved
        .iter()
        .map(|(id, asset)| {
            let g = if *asset == group.id { group_json.clone() } else { Value::Null };
            json!({"_id": id.to_string(), "group": g, "__typename": "ContentTag"})
        })
        .collect();
    let mut body = Map::new();
    body.insert("movedOutcomeLinks".into(), Value::Array(moved_json));
    body.insert("errors".into(), errors_json(&errors));
    payload(req, "moveOutcomeLinks", "MoveOutcomeLinksPayload", body)
}

// ---- DeleteOutcomeLinks ----

async fn delete_links(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "deleteOutcomeLinks";
    let ids = match parse_ids(req, input.get("ids"), "ContentTag", FIELD) {
        Ok(ids) => ids,
        Err(out) => return out,
    };
    let links = wdb::active_links(pool, &ids, None).await.map_err(db_err)?;
    let mut errors: Vec<(i64, String)> = ids
        .iter()
        .filter(|id| !links.iter().any(|l| l.id == **id))
        .map(|id| (*id, "Could not find outcome link".to_string()))
        .collect();
    let mut deleted: Vec<i64> = Vec::new();
    for link in &links {
        let ctx = match load_ctx(req, Some(link.context_type.as_str()), Some(link.context_id)).await? {
            LoadedCtx::Found(c) => c,
            LoadedCtx::Missing => {
                errors.push((link.id, "Insufficient permissions".into()));
                continue;
            }
        };
        let (perm, can) = manage(req, &ctx).await?;
        if !can {
            errors.push((link.id, "Insufficient permissions".into()));
            continue;
        }
        let outcome_opt = ordb::outcomes_by_ids(pool, &[link.content_id])
            .await
            .map_err(db_err)?
            .into_iter()
            .next();
        let mut destroy_outcome = false;
        if let Some(ref outcome) = outcome_opt {
            // `ContentTag#can_destroy?`
            let other = ordb::outcome_has_other_link(
                pool,
                &link.context_type,
                link.context_id,
                outcome.id,
                link.id,
            )
            .await
            .map_err(db_err)?;
            if !other {
                let native = if matches!(ctx, ContextObj::Global) {
                    outcome.context_id.is_none()
                } else {
                    outcome.context_type.as_deref() == Some(link.context_type.as_str())
                        && outcome.context_id == Some(link.context_id)
                };
                let filter = (!native).then_some((link.context_type.as_str(), link.context_id));
                if ordb::outcome_has_active_alignments(pool, outcome.id, filter)
                    .await
                    .map_err(db_err)?
                {
                    errors.push((
                        link.id,
                        format!(
                            "Outcome '{}' cannot be deleted because it is aligned to content.",
                            outcome.short_description
                        ),
                    ));
                    continue;
                }
                destroy_outcome = native;
            }
        }
        if destroy_outcome {
            let outcome = outcome_opt.as_ref().unwrap();
            let out_mid =
                canvas_db::master_courses::content_migration_id(pool, "LearningOutcome", outcome.id)
                    .await
                    .map_err(db_err)?;
            if let Some(msg) = crate::master_courses::check_child_write_restrictions(
                pool,
                out_mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::LearningOutcome,
                &["workflow_state"],
            )
            .await
            .map_err(db_err)?
            {
                let body = json!({
                    "errors": [{
                        "field": Value::Null,
                        "message": msg,
                        "error_code": msg,
                    }]
                });
                return Ok(req.call.enc.render(axum::http::StatusCode::UNPROCESSABLE_ENTITY, body));
            }
        }
        wdb::delete_link(pool, link.id, now).await.map_err(db_err)?;
        wdb::touch_context(pool, &link.context_type, link.context_id, now)
            .await
            .map_err(db_err)?;
        if let Some(ref outcome) = outcome_opt {
            wdb::delete_friendly_description(pool, &link.context_type, link.context_id, outcome.id, now)
                .await
                .map_err(db_err)?;
            if destroy_outcome {
                let new_decaying = perm
                    .account_feature_enabled(root_id(req, &ctx), "outcomes_new_decaying_average_calculation")
                    .await?;
                let old_m = outcome.calculation_method.clone();
                let mut m = adjust_method(old_m.clone(), new_decaying);
                let mut calc_i = outcome.calculation_int.map(i64::from);
                if m == old_m {
                    if m.is_none() {
                        m = Some(default_method(new_decaying).into());
                    }
                    if calc_i.is_none() {
                        calc_i = default_int(m.as_deref().unwrap_or(""));
                    }
                }
                let method = m.unwrap_or_default();
                if Some(method.as_str()) != old_m.as_deref() {
                    calc_i = default_int(&method);
                }
                let calc_i16 = calc_i.map(|v| v as i16);
                let mut new_data = outcome.data.clone();
                if has_criterion(outcome.data.as_deref()) {
                    let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())
                        .map_err(Fallback::after_write)?;
                    if crit.description != outcome.short_description {
                        crit.description = outcome.short_description.clone();
                        new_data = Some(
                            encode_criterion_into_data(&crit, outcome.data.as_deref())
                                .map_err(Fallback::after_write)?,
                        );
                    }
                }
                let context_code = ctx
                    .context_pair()
                    .map(|(ct, cid)| format!("{}_{}", ct.to_ascii_lowercase(), cid));
                let roots = infer_root_account_ids(
                    pool,
                    &ctx,
                    outcome.id,
                    outcome.root_account_ids.as_deref(),
                )
                .await
                .map_err(Fallback::after_write)?;
                wdb::destroy_outcome_with_callbacks(
                    pool,
                    outcome.id,
                    &method,
                    calc_i16,
                    new_data.as_deref(),
                    context_code.as_deref(),
                    &roots,
                    now,
                )
                .await
                .map_err(db_err)?;
                maybe_rollup_calculation(
                    req,
                    &perm,
                    &ctx,
                    outcome.id,
                    old_m.as_deref(),
                    &method,
                    outcome.calculation_int,
                    calc_i16,
                    outcome.data.as_deref(),
                    new_data.as_deref(),
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
                let out_mid =
                    canvas_db::master_courses::content_migration_id(pool, "LearningOutcome", outcome.id)
                        .await
                        .map_err(db_err)?;
                crate::master_courses::mark_downstream_if_child(
                    pool,
                    "LearningOutcome",
                    outcome.id,
                    out_mid.as_deref(),
                    canvas_db::master_courses::RestrictedModel::LearningOutcome,
                    &["workflow_state"],
                    true,
                    now,
                )
                .await
                .map_err(db_err)?;
            }
        }
        deleted.push(link.id);
    }
    let mut body = Map::new();
    body.insert(
        "deletedOutcomeLinkIds".into(),
        Value::Array(deleted.iter().map(|id| Value::String(id.to_string())).collect()),
    );
    body.insert("errors".into(), errors_json(&errors));
    payload(req, "deleteOutcomeLinks", "DeleteOutcomeLinksPayload", body)
}

// ---- SetOutcomeFriendlyDescription ----

async fn set_friendly(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "setFriendlyDescription";
    let outcome_text = match prepared(req, input, "outcomeId", "LearningOutcome", FIELD) {
        Ok(t) => t,
        Err(out) => return out,
    };
    // `contextType: String!` and `contextId: ID!`, already coerced
    let (Some(context_type), Some(raw_context_id)) = (
        input.get("contextType").and_then(Value::as_str).map(str::to_string),
        input.get("contextId").filter(|v| !v.is_null()).map(super::helpers::id_text),
    ) else {
        return required_variable(req, "input");
    };
    if context_type != "Account" && context_type != "Course" {
        return root_field_error_t(req, FIELD, "Invalid context type", &[]).await;
    }
    let found = match where_id(&raw_context_id) {
        Some(n) => find_ctx(req, &context_type, n).await?,
        None => None,
    };
    let Some(ctx) = found else {
        return root_field_error_t(
            req,
            FIELD,
            "No such context for %{context_type}#%{context_id}",
            &[("context_type", context_type.as_str()), ("context_id", raw_context_id.as_str())],
        )
        .await;
    };
    let context_id = context_pair(&ctx).1;
    let mut outcome_id = None;
    if let Some(n) = outcome_text.as_deref().and_then(where_id) {
        if wdb::active_outcome_exists(pool, n).await.map_err(db_err)? {
            outcome_id = Some(n);
        }
    }
    let Some(outcome_id) = outcome_id else {
        // the prepare's error value interpolates as its message
        let id = outcome_text.unwrap_or_else(|| "expected an id for LearningOutcome".into());
        return root_field_error_t(req, FIELD, "No such outcome for id %{id}", &[("id", id.as_str())]).await;
    };
    // `verify_authorized_action!`: a literal, not translated
    if !manage(req, &ctx).await?.1 {
        return super::helpers::root_field_error(req, FIELD, "not found");
    }
    let assoc = match &ctx {
        ContextObj::Account(a) => ordb::account_chain_ids(pool, a.id).await,
        ContextObj::Course(c) => ordb::course_associated_account_ids(pool, c.id).await,
        ContextObj::Global => Ok(vec![]),
    }
    .map_err(db_err)?;
    if ordb::available_outcome_for_context(pool, outcome_id, ctx.context_pair(), &assoc)
        .await
        .map_err(db_err)?
        .is_none()
    {
        return root_field_error_t(
            req,
            FIELD,
            "Outcome %{outcome_id} is not available in context %{context_type}#%{context_id}",
            &[
                ("outcome_id", outcome_id.to_string().as_str()),
                ("context_id", context_id.to_string().as_str()),
                ("context_type", context_type.as_str()),
            ],
        )
        .await;
    }
    let raw_desc = match input.get("description") {
        Some(Value::String(s)) => s.clone(),
        _ => return required_variable(req, "input"),
    };
    let existing = wdb::find_friendly_description(pool, &context_type, context_id, outcome_id)
        .await
        .map_err(db_err)?;
    if raw_desc.trim().is_empty() {
        if let Some(row) = existing {
            if row.workflow_state != "deleted" {
                wdb::delete_friendly_description_by_id(pool, row.id, now)
                    .await
                    .map_err(db_err)?;
            }
            let mut body = Map::new();
            body.insert(
                "outcomeFriendlyDescription".into(),
                json!({"_id": row.id.to_string(), "description": "", "__typename": "OutcomeFriendlyDescriptionType"}),
            );
            body.insert("errors".into(), Value::Null);
            return payload(req, FIELD, "SetFriendlyDescriptionPayload", body);
        }
        // Unpersisted record has `id == nil`, triggering non-null violation on `OutcomeFriendlyDescriptionType._id`.
        let loc = super::helpers::field_path_pos(
            &req.raw_query,
            &["setFriendlyDescription", "outcomeFriendlyDescription", "_id"],
        )
            .map(|(line, column)| vec![json!({"line": line, "column": column})]);
        let mut err = Map::new();
        err.insert(
            "message".into(),
            Value::String(
                "Cannot return null for non-nullable field OutcomeFriendlyDescriptionType._id".into(),
            ),
        );
        if let Some(l) = loc {
            err.insert("locations".into(), Value::Array(l));
        }
        err.insert(
            "path".into(),
            json!(["setFriendlyDescription", "outcomeFriendlyDescription", "_id"]),
        );
        let resp = json!({
            "errors": [Value::Object(err)],
            "data": {
                "setFriendlyDescription": {
                    "outcomeFriendlyDescription": Value::Null,
                    "errors": Value::Null,
                    "__typename": "SetFriendlyDescriptionPayload",
                }
            }
        });
        return Ok(req.call.json(resp));
    }
    if too_long(Some(&raw_desc), 255) {
        let body = json!({
            "errors": [{
                "field": "description",
                "message": "is too long (maximum is 255 characters)",
                "error_code": "too_long",
            }]
        });
        return Ok(req.call.enc.render(axum::http::StatusCode::UNPROCESSABLE_ENTITY, body));
    }
    let id = match existing {
        Some(row) => {
            if row.workflow_state != "active" || row.description != raw_desc {
                wdb::update_friendly_description(pool, row.id, &raw_desc, now)
                    .await
                    .map_err(db_err)?;
            }
            row.id
        }
        None => wdb::insert_friendly_description(
            pool,
            &context_type,
            context_id,
            outcome_id,
            &raw_desc,
            root_id(req, &ctx),
            now,
        )
        .await
        .map_err(db_err)?,
    };
    let mut body = Map::new();
    body.insert(
        "outcomeFriendlyDescription".into(),
        json!({"_id": id.to_string(), "description": raw_desc, "__typename": "OutcomeFriendlyDescriptionType"}),
    );
    body.insert("errors".into(), Value::Null);
    payload(req, "setFriendlyDescription", "SetFriendlyDescriptionPayload", body)
}

// ---- ImportOutcomes ----

/// `input[key].presence`: a value that isn't nil or blank (Ruby's
/// `String#blank?` is whitespace only), as text.
fn present(input: &Map<String, Value>, key: &str) -> Option<String> {
    input
        .get(key)
        .filter(|v| !v.is_null())
        .map(super::helpers::id_text)
        .filter(|s| !s.chars().all(char::is_whitespace))
}

/// `Mutations::ImportOutcomes` for both single-outcome and group imports.
async fn import_outcomes(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    const FIELD: &str = "importOutcomes";
    let import_val_err = |attr: &str, msg: &str| {
        let mut body = Map::new();
        body.insert(
            "errors".into(),
            json!([{"attribute": attr, "message": msg, "__typename": "ValidationError"}]),
        );
        body.insert("progress".into(), Value::Null);
        payload(req, FIELD, "ImportOutcomesPayload", body)
    };
    // Prepare arguments before resolve
    let group_id_prep = match prepared_opt(req, input, "groupId", "LearningOutcomeGroup", FIELD) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let outcome_id_prep = match prepared_opt(req, input, "outcomeId", "LearningOutcome", FIELD) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let target_group_id_prep = match prepared_opt(req, input, "targetGroupId", "LearningOutcomeGroup", FIELD) {
        Ok(v) => v,
        Err(out) => return out,
    };

    let source: Option<(String, i64)> = match (present(input, "sourceContextType"), present(input, "sourceContextId")) {
        (None, None) => None,
        (Some(t), Some(i)) => {
            if t != "Account" && t != "Course" {
                let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
                let msg = crate::i18n::t_inferred(&locale, "invalid value", &[]);
                return import_val_err("sourceContextType", &msg);
            }
            let found = match where_id(&i) {
                Some(n) => find_ctx(req, &t, n).await?,
                None => None,
            };
            let Some(c) = found else {
                return root_field_error_t(req, FIELD, "no such source context", &[]).await;
            };
            Some((t, context_pair(&c).1))
        }
        (Some(_), None) => {
            let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "sourceContextId required if sourceContextType provided", &[]);
            return import_val_err("sourceContextId", &msg);
        }
        (None, Some(_)) => {
            let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "sourceContextType required if sourceContextId provided", &[]);
            return import_val_err("sourceContextType", &msg);
        }
    };

    // `get_target(input)`
    let (ctx, target_group) = if let Some(tg_opt) = target_group_id_prep {
        let tg = match tg_opt.as_deref().and_then(where_id) {
            Some(n) => ordb::find_active_outcome_group_any(pool, n).await.map_err(db_err)?,
            None => None,
        };
        let Some(tg) = tg else {
            return root_field_error_t(req, FIELD, "no such target group", &[]).await;
        };
        let c = match load_ctx(req, tg.context_type.as_deref(), tg.context_id).await? {
            LoadedCtx::Found(c) => c,
            LoadedCtx::Missing => {
                return super::helpers::root_field_error(req, FIELD, "not found");
            }
        };
        (c, tg)
    } else {
        let missing = match (present(input, "targetContextType"), present(input, "targetContextId")) {
            (Some(t), Some(i)) => Ok((t, i)),
            (None, None) => Err("You must provide targetGroupId or targetContextId and targetContextType"),
            (None, Some(_)) => Err("targetContextType required if targetContextId provided"),
            (Some(_), None) => Err("targetContextId required if targetContextType provided"),
        };
        let (tt, raw_ti) = match missing {
            Ok(pair) => pair,
            Err(message) => return root_field_error_t(req, FIELD, message, &[]).await,
        };
        if tt != "Account" && tt != "Course" {
            return root_field_error_t(req, FIELD, "Invalid targetContextType", &[]).await;
        }
        let found = match where_id(&raw_ti) {
            Some(n) => find_ctx(req, &tt, n).await?,
            None => None,
        };
        let Some(c) = found else {
            return root_field_error_t(req, FIELD, "no such target context", &[]).await;
        };
        // `verify_authorized_action!` runs right after `get_target`; check auth before
        // creating a missing root group to avoid mutating DB for unauthorized callers.
        if !manage(req, &c).await?.1 {
            return super::helpers::root_field_error(req, FIELD, "not found");
        }
        let tg = super::ops_inbox_outcomes::find_or_create_root_outcome_group(
            req,
            c.context_pair(),
            c.name(),
            root_id(req, &c),
        )
        .await?;
        (c, tg)
    };

    if !manage(req, &ctx).await?.1 {
        return super::helpers::root_field_error(req, FIELD, "not found");
    }
    let (tt, ti) = context_pair(&ctx);

    let assoc_accounts = match &ctx {
        ContextObj::Account(a) => ordb::account_chain_ids(pool, a.id).await,
        ContextObj::Course(c) => ordb::course_associated_account_ids(pool, c.id).await,
        ContextObj::Global => Ok(vec![]),
    }
    .map_err(db_err)?;

    let ar = |class: &str, id: i64| RubyValue::ActiveRecord { class: class.into(), id };
    let (job_source, job_group, job_outcome_id): (Option<(String, i64)>, Option<i64>, Option<String>) =
        if let Some(gid_opt) = group_id_prep {
            let group = match gid_opt.as_deref().and_then(where_id) {
                Some(n) => ordb::find_active_outcome_group_any(pool, n).await.map_err(db_err)?,
                None => None,
            };
            let Some(group) = group else {
                return root_field_error_t(req, FIELD, "group not found", &[]).await;
            };
            let grp_ctx = match (group.context_type.as_deref(), group.context_id) {
                (Some(gt), Some(gid)) => Some((gt.to_string(), gid)),
                _ => None,
            };
            let eff_source = source.or_else(|| grp_ctx.clone());
            if let Some(ref es) = eff_source {
                if grp_ctx.as_ref() != Some(es) {
                    return root_field_error_t(req, FIELD, "source context does not match group context", &[]).await;
                }
                let allowed = es.0 == "Account" && assoc_accounts.contains(&es.1);
                if !allowed {
                    return root_field_error_t(req, FIELD, "invalid context for group", &[]).await;
                }
            }
            if group.learning_outcome_group_id.is_none() {
                return root_field_error_t(req, FIELD, "cannot import a root group", &[]).await;
            }
            (eff_source, Some(group.id), None)
        } else if let Some(oid_opt) = outcome_id_prep {
            let outcome_text = oid_opt.unwrap_or_else(|| "expected an id for LearningOutcome".into());
            let mut available = false;
            if let Some(n) = where_id(&outcome_text) {
                if ordb::available_outcome_for_context(pool, n, ctx.context_pair(), &assoc_accounts)
                    .await
                    .map_err(db_err)?
                    .is_some()
                {
                    available = true;
                }
            }
            if !available {
                let ti_s = ti.to_string();
                return root_field_error_t(
                    req,
                    FIELD,
                    "Outcome %{outcome_id} is not available in context %{context_type}#%{context_id}",
                    &[
                        ("outcome_id", outcome_text.as_str()),
                        ("context_id", ti_s.as_str()),
                        ("context_type", tt),
                    ],
                )
                .await;
            }
            (source, None, Some(outcome_text))
        } else {
            let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "Either groupId or outcomeId values are required", &[]);
            return import_val_err("message", &msg);
        };

    let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let root_gid = shard * 10_000_000_000_000 + req.call.ctx.domain_root_account.id;
    let mut conn = pool.acquire().await.map_err(db_err)?;
    let progress = jprogress::create(&mut conn, "import_outcomes", tt, ti, Some(req.user_id), now)
        .await
        .map_err(db_err)?;
    let args = vec![
        job_source.as_ref().map_or(RubyValue::Nil, |(t, i)| ar(t, *i)),
        job_group.map_or(RubyValue::Nil, |gid| ar("LearningOutcomeGroup", gid)),
        job_outcome_id.map_or(RubyValue::Nil, RubyValue::Str),
        ar("LearningOutcomeGroup", target_group.id),
    ];
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.strand = Strand::One(format!("import_outcomes_{}_{}_{}", tt.to_ascii_lowercase(), ti, root_gid));
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::Class("Mutations::ImportOutcomes".into()),
        "execute",
        args,
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    let mut body = Map::new();
    body.insert("errors".into(), Value::Null);
    body.insert(
        "progress".into(),
        json!({"_id": progress.id.to_string(), "state": "queued", "__typename": "Progress"}),
    );
    payload(req, "importOutcomes", "ImportOutcomesPayload", body)
}
