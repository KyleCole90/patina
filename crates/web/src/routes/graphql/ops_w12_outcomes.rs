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

use canvas_db::graphql_w12_outcomes as wdb;
use canvas_db::outcomes_rubrics_rows::{self as ordb, LearningOutcomeGroupRow, LearningOutcomeRow};
use canvas_db::outcomes_rubrics_writes::{self as writes, NewOutcome, UpdateOutcome};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use canvas_jobs::progress as jprogress;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{self, RubyValue};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::outcomes_rubrics::common::{
    ContextObj, OutcomeCriterion, OutcomeRating, Perm, scope_for_context,
};

use super::doc::doc_hash;
use super::helpers::{data_response, parse_relay_or_legacy_id, root_field_error_t};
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

fn parse_id(raw: Option<&Value>, ty: &str) -> Result<i64, Fallback> {
    // an `ID`, already coerced
    let Some(s) = raw.filter(|v| !v.is_null()).map(super::helpers::id_text) else {
        return Err(Fallback("graphql: outcome mutation without id"));
    };
    parse_relay_or_legacy_id(&s, ty).map_err(|_| Fallback("graphql: outcome mutation bad id"))
}

fn parse_ids(raw: Option<&Value>, ty: &str) -> Result<Vec<i64>, Fallback> {
    // `[ID!]`, already coerced
    let items = super::helpers::list_items(raw);
    let mut out: Vec<i64> = Vec::with_capacity(items.len());
    for item in items {
        let id = parse_id(Some(item), ty)?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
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
        return Err(Err(Fallback("graphql: outcome mutation without id")));
    };
    super::helpers::prepared_root_id(req, &raw, ty, field)
}

async fn load_ctx(
    req: &GqlRequest,
    context_type: Option<&str>,
    context_id: Option<i64>,
) -> Result<ContextObj, Fallback> {
    match (context_type, context_id) {
        (Some(ty @ ("Account" | "Course")), Some(id)) => {
            find_ctx(req, ty, id).await?.ok_or(Fallback("graphql: outcome context not found"))
        }
        _ => Err(Fallback("graphql: global outcome context")),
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

/// `context.grants_right?(current_user, session, :manage_outcomes)`, and
/// the loaded permissions.
async fn manage<'a>(req: &'a GqlRequest, ctx: &ContextObj) -> Result<(Perm<'a>, bool), Fallback> {
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(ctx, me), &OutcomesRubricsScope::default()).await?;
    let can = perm.context_grants(ctx, me, "manage_outcomes").await?;
    Ok((perm, can))
}

fn root_id(req: &GqlRequest, ctx: &ContextObj) -> i64 {
    ctx.root_account_id(req.call.ctx.domain_root_account.id)
}

/// `sanitize_field :description, CanvasSanitize::SANITIZE` plus the
/// `LinkedAttachmentHandler` guard.
fn sanitize_description(d: &str, old: Option<&str>) -> Result<String, Fallback> {
    let links_files = |s: &str| s.contains("/files/") || s.contains("instructure_file_link");
    if links_files(d) || old.is_some_and(links_files) {
        return Err(Fallback("graphql: outcome description attachment associations"));
    }
    crate::user_content::sanitize(d)
}

fn too_long(s: Option<&str>, max: usize) -> bool {
    s.is_some_and(|v| v.chars().count() > max)
}

fn default_method(new_decaying: bool) -> &'static str {
    if new_decaying { "standard_decaying_average" } else { "decaying_average" }
}

fn default_int(method: &str) -> Option<i16> {
    writes_default_int(method)
}

fn writes_default_int(method: &str) -> Option<i16> {
    match method {
        "decaying_average" | "standard_decaying_average" | "weighted_average" => Some(65),
        "n_mastery" => Some(5),
        _ => None,
    }
}

fn valid_int(method: &str, int: Option<i16>) -> bool {
    match method {
        "decaying_average" | "weighted_average" => int.is_some_and(|v| (1..=99).contains(&v)),
        "standard_decaying_average" => int.is_some_and(|v| (50..=99).contains(&v)),
        "n_mastery" => int.is_some_and(|v| (1..=10).contains(&v)),
        _ => int.is_none(),
    }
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
    calculation_int: Option<i16>,
    mastery_points: Option<f64>,
    ratings: Option<Vec<OutcomeRating>>,
}

/// `BaseLearningOutcomeMutation#ratings_attrs` (only truthy values are used).
fn ratings_input(input: &Map<String, Value>) -> Result<RatingsInput, Fallback> {
    let any_key = ["calculationMethod", "calculationInt", "masteryPoints", "ratings"]
        .iter()
        .any(|k| input.contains_key(*k));
    // a `String`, an `Int`, a `Float` and `[ProficiencyRatingInput!]`
    // (description and points required), already coerced
    let calculation_method = input.get("calculationMethod").and_then(Value::as_str).map(str::to_string);
    let calculation_int = input
        .get("calculationInt")
        .and_then(Value::as_i64)
        .map(|v| i16::try_from(v).map_err(|_| Fallback("graphql: outcome calculationInt past a smallint")))
        .transpose()?;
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
    Ok(RatingsInput { any_key, calculation_method, calculation_int, mastery_points, ratings })
}

/// `LearningOutcome#rubric_criterion=`: ratings sorted by points descending,
/// mastery defaulting to the top rating.
fn build_criterion(
    mut ratings: Vec<OutcomeRating>,
    mastery: Option<f64>,
    title: &str,
) -> Result<OutcomeCriterion, Fallback> {
    if ratings.is_empty() {
        return Err(Fallback("graphql: outcome empty ratings"));
    }
    for (i, a) in ratings.iter().enumerate() {
        if ratings[i + 1..].iter().any(|b| b.points == a.points) {
            // Ruby's sort_by is unstable for ties.
            return Err(Fallback("graphql: outcome tied rating points"));
        }
    }
    for r in &mut ratings {
        r.mastery = None;
        r.color = None;
    }
    ratings.sort_by(|a, b| b.points.partial_cmp(&a.points).unwrap_or(std::cmp::Ordering::Equal));
    let top = ratings[0].points;
    Ok(OutcomeCriterion {
        description: title.to_string(),
        mastery_points: Some(mastery.unwrap_or(top)),
        points_possible: Some(top),
        ratings,
    })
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
    let ctx = load_ctx(req, outcome.context_type.as_deref(), outcome.context_id).await?;
    let (perm, can) = manage(req, &ctx).await?;
    if !can {
        return root_field_error_t(req, FIELD, "insufficient permissions", &[]).await;
    }
    if outcome.root_account_ids.as_ref().is_none_or(Vec::is_empty) {
        return Err(Fallback("graphql: UpdateLearningOutcome infer root_account_ids"));
    }
    let root = root_id(req, &ctx);
    let alms = perm.account_feature_enabled(root, "account_level_mastery_scales").await?;
    let ri = ratings_input(input)?;
    if ri.any_key && alms {
        return Err(Fallback("graphql: UpdateLearningOutcome ratings with mastery scales"));
    }
    if perm.site_admin_feature_enabled("outcomes_rollup_propagation").await? {
        return Err(Fallback("graphql: UpdateLearningOutcome rollup_calculation"));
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
        Some(Some(d)) => Some(sanitize_description(&d, outcome.description.as_deref())?),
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
        data = Some(crit.encode_into_data(outcome.data.as_deref())?);
    } else if has_criterion(outcome.data.as_deref()) {
        let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        if crit.description != title {
            crit.description = title.clone();
            data = Some(crit.encode_into_data(outcome.data.as_deref())?);
        }
    }

    // calculation method callbacks
    let old_m = outcome.calculation_method.clone();
    let old_i = outcome.calculation_int;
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
    if m_changed && (i == old_i || matches!(method.as_str(), "highest" | "latest")) {
        i = default_int(&method);
    }
    if !CALCULATION_METHODS.contains(&method.as_str()) || !valid_int(&method, i) {
        return Err(Fallback("graphql: UpdateLearningOutcome validation error"));
    }
    if title.trim().is_empty()
        || too_long(Some(&title), 255)
        || too_long(display_name.as_deref(), 255)
        || too_long(vendor_guid.as_deref(), 255)
        || too_long(description.as_deref(), 65535)
    {
        return Err(Fallback("graphql: UpdateLearningOutcome validation error"));
    }

    // `propagate_changes_to_rubrics` runs inline in test.
    if (data != outcome.data
        || title != outcome.short_description
        || description != outcome.description)
        && !ordb::updateable_rubrics_outcome_ids(pool, &[outcome.id])
            .await
            .map_err(db_err)?
            .is_empty()
    {
        return Err(Fallback("graphql: UpdateLearningOutcome propagate_changes_to_rubrics"));
    }

    let changed = data != outcome.data
        || title != outcome.short_description
        || description != outcome.description
        || display_name != outcome.display_name
        || vendor_guid != outcome.vendor_guid
        || Some(method.as_str()) != outcome.calculation_method.as_deref()
        || i != outcome.calculation_int;
    let updated = if changed {
        writes::update_outcome(
            pool,
            &UpdateOutcome {
                id: outcome.id,
                short_description: &title,
                display_name: display_name.as_deref(),
                description: description.as_deref(),
                vendor_guid: vendor_guid.as_deref(),
                data: data.as_deref(),
                calculation_method: &method,
                calculation_int: i,
                now,
            },
        )
        .await
        .map_err(db_err)?
    } else {
        outcome
    };

    let mut body = Map::new();
    body.insert("learningOutcome".into(), outcome_json(&updated, alms)?);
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
    let ctx = load_ctx(req, group.context_type.as_deref(), group.context_id).await?;
    let ri = ratings_input(input)?;
    let (perm, can) = manage(req, &ctx).await?;
    if ri.any_key {
        // `ratings_attrs(input, outcome_group)`: the group's root account.
        let groot = group
            .root_account_id
            .ok_or(Fallback("graphql: CreateLearningOutcome group root account"))?;
        if perm.account_feature_enabled(groot, "account_level_mastery_scales").await? {
            return Err(Fallback("graphql: CreateLearningOutcome ratings with mastery scales"));
        }
    }
    // `check_permission` runs after `attrs` (the ratings check above)
    if !can {
        return root_field_error_t(req, FIELD, "insufficient permission", &[]).await;
    }
    let root = root_id(req, &ctx);
    let alms = perm.account_feature_enabled(root, "account_level_mastery_scales").await?;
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
        Some(d) => Some(sanitize_description(&d, None)?),
        None => None,
    };

    let data = if ri.mastery_points.is_some() || ri.ratings.is_some() {
        let crit = build_criterion(ri.ratings.clone().unwrap_or_default(), ri.mastery_points, &title)?;
        Some(crit.encode_into_data(None)?)
    } else {
        None
    };
    let method = adjust_method(ri.calculation_method.clone(), new_decaying)
        .unwrap_or_else(|| default_method(new_decaying).into());
    let int = ri.calculation_int.or_else(|| default_int(&method));
    if !CALCULATION_METHODS.contains(&method.as_str())
        || !valid_int(&method, int)
        || title.trim().is_empty()
        || too_long(Some(&title), 255)
        || too_long(display_name.as_deref(), 255)
        || too_long(vendor_guid.as_deref(), 255)
        || too_long(description.as_deref(), 65535)
    {
        return Err(Fallback("graphql: CreateLearningOutcome validation error"));
    }

    let (ct, cid) = context_pair(&ctx);
    let code = format!("{}_{}", ct.to_ascii_lowercase(), cid);
    let outcome = writes::create_outcome(
        pool,
        &NewOutcome {
            context_type: Some(ct),
            context_id: Some(cid),
            context_code: Some(&code),
            short_description: &title,
            display_name: display_name.as_deref(),
            description: description.as_deref(),
            vendor_guid: vendor_guid.as_deref(),
            data: data.as_deref(),
            calculation_method: &method,
            calculation_int: int,
            root_account_ids: &[root],
            now,
        },
    )
    .await
    .map_err(db_err)?;

    // `outcome_group.add_outcome(record)`
    touch_group_chain(req, group.id, now).await?;
    writes::create_outcome_link(
        pool,
        group.id,
        outcome.id,
        &outcome.short_description,
        ct,
        cid,
        &code,
        root,
        now,
    )
    .await
    .map_err(db_err)?;
    wdb::touch_context(pool, ct, cid, now).await.map_err(db_err)?;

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
    let ctx = load_ctx(req, parent.context_type.as_deref(), parent.context_id).await?;
    if !manage(req, &ctx).await?.1 {
        return root_field_error_t(req, FIELD, "Insufficient permissions", &[]).await;
    }
    // `title: String!`
    let Some(title) = input.get("title").and_then(Value::as_str).map(str::to_string) else {
        return super::variables::required_variable(req, "input");
    };
    let vendor_guid = opt_string(input, "vendorGuid")?.flatten();
    let description = match opt_string(input, "description")?.flatten() {
        Some(d) => Some(sanitize_description(&d, None)?),
        None => None,
    };
    if title.trim().is_empty()
        || too_long(Some(&title), 255)
        || too_long(vendor_guid.as_deref(), 255)
        || too_long(description.as_deref(), 65535)
    {
        return Err(Fallback("graphql: CreateLearningOutcomeGroup validation error"));
    }
    let (ct, cid) = context_pair(&ctx);
    let id = wdb::insert_child_group(
        pool,
        ct,
        cid,
        parent.id,
        &title,
        description.as_deref(),
        vendor_guid.as_deref(),
        root_id(req, &ctx),
        now,
    )
    .await
    .map_err(db_err)?;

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
    let ids = parse_ids(input.get("outcomeLinkIds"), "ContentTag")?;
    let group = match prepared(req, input, "groupId", "LearningOutcomeGroup", FIELD) {
        Ok(id) => match active_group(req, id, FIELD, "Group not found").await {
            Ok(g) => g,
            Err(out) => return out,
        },
        Err(out) => return out,
    };
    let ctx = load_ctx(req, group.context_type.as_deref(), group.context_id).await?;
    if !manage(req, &ctx).await?.1 {
        return root_field_error_t(req, FIELD, "Insufficient permission", &[]).await;
    }
    let links = wdb::active_links(pool, &ids, ctx.context_pair()).await.map_err(db_err)?;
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
    let ids = parse_ids(input.get("ids"), "ContentTag")?;
    let links = wdb::active_links(pool, &ids, None).await.map_err(db_err)?;
    let mut errors: Vec<(i64, String)> = ids
        .iter()
        .filter(|id| !links.iter().any(|l| l.id == **id))
        .map(|id| (*id, "Could not find outcome link".to_string()))
        .collect();
    let mut deleted: Vec<i64> = Vec::new();
    for link in &links {
        let ctx = load_ctx(req, Some(link.context_type.as_str()), Some(link.context_id)).await?;
        let me = Some(UserId(req.user_id));
        let mut perm =
            Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default())
                .await?;
        if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
            errors.push((link.id, "Insufficient permissions".into()));
            continue;
        }
        let outcome = ordb::outcomes_by_ids(pool, &[link.content_id])
            .await
            .map_err(db_err)?
            .into_iter()
            .next()
            .ok_or(Fallback("graphql: DeleteOutcomeLinks outcome missing"))?;
        // `ContentTag#can_destroy?`
        let other = ordb::outcome_has_other_link(pool, &link.context_type, link.context_id, outcome.id, link.id)
            .await
            .map_err(db_err)?;
        let mut destroy_outcome = false;
        if !other {
            let native = outcome.context_type.as_deref() == Some(link.context_type.as_str())
                && outcome.context_id == Some(link.context_id);
            let filter = (!native).then_some((link.context_type.as_str(), link.context_id));
            if ordb::outcome_has_active_alignments(pool, outcome.id, filter)
                .await
                .map_err(db_err)?
            {
                return Err(Fallback("graphql: DeleteOutcomeLinks aligned outcome"));
            }
            destroy_outcome = native;
        }
        if destroy_outcome {
            guard_outcome_destroy(req, &perm, &ctx, &outcome).await?;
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
        wdb::delete_friendly_description(pool, &link.context_type, link.context_id, outcome.id, now)
            .await
            .map_err(db_err)?;
        if destroy_outcome {
            wdb::destroy_outcome(pool, outcome.id, now).await.map_err(db_err)?;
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

/// `LearningOutcome#destroy` ends in `save!`; fall back whenever its callbacks
/// would change more than `workflow_state`.
async fn guard_outcome_destroy(
    req: &GqlRequest,
    perm: &Perm<'_>,
    ctx: &ContextObj,
    o: &LearningOutcomeRow,
) -> Result<(), Fallback> {
    let new_decaying = perm
        .account_feature_enabled(root_id(req, ctx), "outcomes_new_decaying_average_calculation")
        .await?;
    let m = o.calculation_method.as_deref();
    let stable_method = match m {
        None => false,
        Some("weighted_average") => !new_decaying,
        Some("standard_decaying_average") => new_decaying,
        Some(_) => true,
    };
    let stable_crit = if has_criterion(o.data.as_deref()) {
        OutcomeCriterion::from_yaml(o.data.as_deref())?.description == o.short_description
    } else {
        true
    };
    let (ct, cid) = context_pair(&ctx);
    let stable_code = o.context_code.as_deref() == Some(&format!("{}_{}", ct.to_ascii_lowercase(), cid));
    let roots = o.root_account_ids.as_ref().is_some_and(|r| !r.is_empty());
    if !(stable_method && stable_crit && stable_code && roots && o.workflow_state != "deleted") {
        return Err(Fallback("graphql: DeleteOutcomeLinks outcome destroy callbacks"));
    }
    if perm.site_admin_feature_enabled("outcomes_rollup_propagation").await? {
        return Err(Fallback("graphql: DeleteOutcomeLinks rollup_calculation"));
    }
    Ok(())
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
    let description = match input.get("description") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => return Err(Fallback("graphql: SetFriendlyDescription blank description")),
    };
    if too_long(Some(&description), 255) {
        return Err(Fallback("graphql: SetFriendlyDescription validation error"));
    }
    let id = match wdb::find_friendly_description(pool, &context_type, context_id, outcome_id)
        .await
        .map_err(db_err)?
    {
        Some(row) => {
            if row.workflow_state != "active" || row.description != description {
                wdb::update_friendly_description(pool, row.id, &description, now)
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
            &description,
            root_id(req, &ctx),
            now,
        )
        .await
        .map_err(db_err)?,
    };
    let mut body = Map::new();
    body.insert(
        "outcomeFriendlyDescription".into(),
        json!({"_id": id.to_string(), "description": description, "__typename": "OutcomeFriendlyDescriptionType"}),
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

/// `Mutations::ImportOutcomes` for the `outcomeId` + target context path:
/// a `Progress` and its `Progress::Work` job, which Rails' job worker runs.
async fn import_outcomes(req: &GqlRequest) -> Outcome {
    let Some(input) = input(req) else {
        return required_variable(req, "input");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    for k in ["groupId", "targetGroupId"] {
        if !matches!(input.get(k), None | Some(Value::Null)) {
            return Err(Fallback("graphql: ImportOutcomes group import"));
        }
    }
    const FIELD: &str = "importOutcomes";
    let outcome_text = match input.get("outcomeId") {
        None | Some(Value::Null) => None,
        Some(_) => match prepared(req, input, "outcomeId", "LearningOutcome", FIELD) {
            Ok(Some(t)) => Some(t),
            Ok(None) => return Err(Fallback("graphql: ImportOutcomes outcomeId of another type")),
            Err(out) => return out,
        },
    };
    let source = match (present(input, "sourceContextType"), present(input, "sourceContextId")) {
        (None, None) => None,
        (Some(t), Some(i)) if t == "Account" || t == "Course" => {
            let found = match where_id(&i) {
                Some(n) => find_ctx(req, &t, n).await?,
                None => None,
            };
            let Some(c) = found else {
                return root_field_error_t(req, FIELD, "no such source context", &[]).await;
            };
            Some((t, context_pair(&c).1))
        }
        // `validation_error`s
        _ => return Err(Fallback("graphql: ImportOutcomes context validation")),
    };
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
    let Some(ctx) = found else {
        return root_field_error_t(req, FIELD, "no such target context", &[]).await;
    };
    let ti = context_pair(&ctx).1;
    // `verify_authorized_action!`: a literal, not translated
    if !manage(req, &ctx).await?.1 {
        return super::helpers::root_field_error(req, FIELD, "not found");
    }
    let Some(outcome_text) = outcome_text else {
        return Err(Fallback("graphql: ImportOutcomes missing outcomeId"));
    };
    // `target_context.available_outcome(outcome_id, allow_global: true)`
    let mut available = false;
    if let Some(n) = where_id(&outcome_text) {
        let assoc = match &ctx {
            ContextObj::Account(a) => ordb::account_chain_ids(pool, a.id).await,
            ContextObj::Course(c) => ordb::course_associated_account_ids(pool, c.id).await,
            ContextObj::Global => Ok(vec![]),
        }
        .map_err(db_err)?;
        if ordb::available_outcome_for_context(pool, n, ctx.context_pair(), &assoc)
            .await
            .map_err(db_err)?
            .is_some()
        {
            available = true;
        }
    }
    if !available {
        let ti = ti.to_string();
        return root_field_error_t(
            req,
            FIELD,
            "Outcome %{outcome_id} is not available in context %{context_type}#%{context_id}",
            &[("outcome_id", outcome_text.as_str()), ("context_id", ti.as_str()), ("context_type", tt.as_str())],
        )
        .await;
    }
    let target_group = ordb::find_root_outcome_group(pool, ctx.context_pair())
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: ImportOutcomes root group creation"))?;

    let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let root_gid = shard * 10_000_000_000_000 + req.call.ctx.domain_root_account.id;
    let mut conn = pool.acquire().await.map_err(db_err)?;
    let progress = jprogress::create(&mut conn, "import_outcomes", &tt, ti, Some(req.user_id), now)
        .await
        .map_err(db_err)?;
    let ar = |class: &str, id: i64| RubyValue::ActiveRecord { class: class.into(), id };
    let args = vec![
        source.as_ref().map_or(RubyValue::Nil, |(t, i)| ar(t, *i)),
        RubyValue::Nil,
        // the prepared text (`"012"` stays as given)
        RubyValue::Str(outcome_text.clone()),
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
