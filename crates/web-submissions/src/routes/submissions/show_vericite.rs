//! The plagiarism scores in `submissions/show.html.erb`'s header: the
//! Turnitin score (`turnitin_data[:provider] == nil`) and the VeriCite score
//! (`can_view_plagiarism_report('vericite', ...) && posted?`).

use canvas_core::yaml::Value as Yaml;
use canvas_db::PgPool;
use chrono::NaiveDateTime;

use crate::api::Fallback;
use crate::redirect::html_escape;

/// What the header needs to decide on the Turnitin/VeriCite score.
pub(super) struct Facts<'a> {
    pub turnitin_data: Option<&'a str>,
    pub turnitin_settings: Option<&'a str>,
    pub submission_id: i64,
    pub submission_user_id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
    /// the course's account, for `course.turnitin_originality`
    pub course_account_id: i64,
    pub posted: bool,
    /// `Submission#current_submission_graded?`
    pub current_submission_graded: bool,
    pub assignment_due_at: Option<NaiveDateTime>,
    pub now: NaiveDateTime,
    pub viewer: i64,
    /// `user_can_read_grade?(user, session, for_plagiarism: true)`
    pub read_grade_for_plagiarism: bool,
    /// `assignment.context.grants_any_right?(user, :manage_grades, :view_all_grades)`
    pub manage_or_view_all_grades: bool,
    /// `assignment.peer_reviews`
    pub peer_reviews: bool,
    /// `new_gradebook_plagiarism_indicator` on the root account
    pub updated_icons: bool,
}

fn get<'a>(h: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match h {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e
            .iter()
            .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
            .map(|(_, v)| v),
        _ => None,
    }
}

pub(super) fn get_sym<'a>(h: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match h {
        Yaml::Hash(e) => e
            .iter()
            .find(|(k, _)| matches!(k, Yaml::Symbol(s) if s == key))
            .map(|(_, v)| v),
        Yaml::HashWithIndifferentAccess(_) => get(h, key),
        _ => None,
    }
}

fn get_str<'a>(h: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match h {
        Yaml::Hash(e) => e
            .iter()
            .find(|(k, _)| matches!(k, Yaml::Str(s) if s == key))
            .map(|(_, v)| v),
        Yaml::HashWithIndifferentAccess(_) => get(h, key),
        _ => None,
    }
}

/// Ruby `value.to_s` for scalars these hashes hold.
fn to_s(v: &Yaml) -> String {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
        Yaml::Int(n) => n.to_string(),
        Yaml::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e16 {
                format!("{f:.1}")
            } else {
                format!("{f}")
            }
        }
        Yaml::Bool(b) => b.to_string(),
        Yaml::Nil => String::new(),
        _ => String::new(),
    }
}

fn as_f64(v: &Yaml) -> Option<f64> {
    match v {
        Yaml::Int(n) => Some(*n as f64),
        Yaml::Float(f) => Some(*f),
        Yaml::Str(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn as_i64(v: &Yaml) -> Option<i64> {
    match v {
        Yaml::Int(n) => Some(*n),
        Yaml::Float(f) => Some(*f as i64),
        Yaml::Str(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub(super) fn truthy(v: Option<&Yaml>) -> bool {
    !matches!(v, None | Some(Yaml::Nil) | Some(Yaml::Bool(false)))
}

pub(super) fn stale(asset: &Yaml, now: i64) -> bool {
    get_sym(asset, "similarity_score_time").and_then(as_i64).is_some_and(|t| now.saturating_sub(t) > 1200)
        && get_sym(asset, "similarity_score_check_time").and_then(as_i64).is_none_or(|t| now.saturating_sub(t) > 20)
}

pub(super) fn set_field(asset: &mut Yaml, name: &str, value: Yaml) {
    let (pairs, key) = match asset {
        Yaml::Hash(pairs) => (pairs, Yaml::Symbol(name.into())),
        Yaml::HashWithIndifferentAccess(pairs) => (pairs, Yaml::Str(name.into())),
        _ => return,
    };
    if let Some(pair) = pairs.iter_mut().find(|(k, _)| *k == key) {
        pair.1 = value;
    } else {
        pairs.push((key, value));
    }
}

/// Submission#check_vericite_status(0) refreshes all attempts together.
/// A changed timestamp alone does not cause a save or schedule a retry.
async fn refresh_scores(pool: &PgPool, f: &Facts<'_>, data: &mut Yaml) -> Result<Option<(String, bool)>, Fallback> {
    let now = f.now.and_utc().timestamp();
    let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = data else { return Ok(None) };
    if !entries.iter().any(|(_, a)| truthy(get_sym(a, "object_id")) && stale(a, now)) {
        return Ok(None);
    }
    let Some((raw, disabled)) = canvas_db::settings::plugin_setting(pool, "vericite").await? else { return Ok(None) };
    if disabled == Some(true) {
        return Ok(None);
    }
    let settings = canvas_policy::facts::Settings::parse(raw.as_deref());
    // The pinned vericite_api 1.5.3 builds every request with URI.encode,
    // removed from Ruby's URI. Client#sendRequest rescues that exception
    // before any HTTP or cache write. Client.new still validates credentials.
    if !settings.truthy("account_id") {
        return Err(Fallback::raised("RuntimeError", "Account ID required".into()));
    }
    if !settings.truthy("shared_secret") {
        return Err(Fallback::raised("RuntimeError", "Shared secret required".into()));
    }
    let mut changed = false;
    for (_, asset) in entries {
        if !truthy(get_sym(asset, "object_id")) {
            continue;
        }
        if stale(asset, now) || !truthy(get_sym(asset, "similarity_score")) {
            set_field(asset, "similarity_score_check_time", Yaml::Int(now));
        } else if get_sym(asset, "status").and_then(Yaml::as_str) != Some("scored") {
            set_field(asset, "status", Yaml::Str("scored".into()));
            changed = true;
        }
    }
    Ok(Some((canvas_core::yaml::encode(data), changed)))
}

/// Commit only after the page has rendered, so a layout fallback cannot
/// replay the submission save.
pub(super) async fn save_refresh(
    pool: &PgPool, id: i64, assignment: i64, course: i64, yaml: &str, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::turnitin_rows;
    let sub = turnitin_rows::submission(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let submitted = sub.submission_type.is_some() || sub.excused.unwrap_or(false);
    turnitin_rows::save(pool, id, Some(yaml), sub.user_id, assignment, submitted, now)
        .await.map_err(Fallback::after_write)?;
    super::updates::enqueue_submission_save_jobs(pool, course, &[id], now)
        .await.map_err(Fallback::after_write)?;
    canvas_db::submissions_grading::refresh_plagiarism_version(pool, id, &["workflow_state", "grade", "id"])
        .await.map_err(Fallback::after_write)?;
    Ok(())
}

/// Port of `app/views/shared/_originality_score_icon.html.erb`.
fn render_updated_icon(
    score_hash: &Yaml,
    report_url: Option<&str>,
    report_title: Option<&str>,
    tooltip_text: Option<&str>,
) -> String {
    let status = get_sym(score_hash, "status").map(to_s);
    let score_num = if status.as_deref() == Some("scored") {
        get_sym(score_hash, "similarity_score").and_then(as_f64)
    } else {
        None
    };
    let icon_class = match status.as_deref() {
        Some("error") => "icon-warning",
        Some("pending") => "icon-clock",
        Some("scored") => {
            let s = score_num.unwrap_or(0.0);
            if s > 60.0 {
                "icon-empty icon-Solid"
            } else if s > 20.0 {
                "icon-oval-half icon-Solid"
            } else {
                "icon-certified icon-Solid"
            }
        }
        _ => return String::new(),
    };
    let tag = if report_url.is_some_and(|u| !u.is_empty()) {
        "a"
    } else {
        "span"
    };
    let mut attrs = String::from("class=\"turnitin_score_container tooltip\"");
    if let Some(u) = report_url.filter(|u| !u.is_empty()) {
        attrs.push_str(&format!(" href=\"{}\"", html_escape(u)));
    }
    if let Some(t) = report_title.filter(|t| !t.is_empty()) {
        attrs.push_str(&format!(" title=\"{}\"", html_escape(t)));
    }
    let mut inner = format!("<i class=\"{icon_class}\"></i>");
    if let Some(s) = score_num {
        inner.push_str(&format!(
            "\n    <span class=\"turnitin_similarity_score\">{s:.1}%</span>"
        ));
    }
    if let Some(tt) = tooltip_text.filter(|t| !t.is_empty()) {
        inner.push_str(&format!(
            "\n    <span class=\"tooltip_wrap right\">\n      <span class=\"tooltip_text\">{}</span>\n    </span>",
            html_escape(tt)
        ));
    }
    format!("              <{tag} {attrs}>\n    {inner}\n  </{tag}>\n")
}

/// The header's plagiarism HTML, `""` when it shows none.
pub(super) async fn header_html(pool: &PgPool, f: &Facts<'_>, refresh: &mut Option<(String, bool)>) -> Result<String, Fallback> {
    let raw = f.turnitin_data.map(str::trim).unwrap_or("");
    if raw.is_empty() || raw == "{}" || raw == "--- {}" {
        return Ok(String::new());
    }
    let mut data = crate::api::raised::yaml(raw)?;
    let asset = format!("submission_{}", f.submission_id);
    let provider = get_sym(&data, "provider");
    let score = get_str(&data, &asset);
    if !truthy(provider) {
        // the Turnitin score: `can_do(@submission, @current_user, :view_turnitin_report)`
        return turnitin_html(pool, f, score, &asset).await;
    }
    // `vericite_data_hash[:provider].to_s == "vericite"`
    if provider.map(to_s).as_deref() != Some("vericite") {
        return Ok(String::new());
    }
    let can_view = (f.read_grade_for_plagiarism || (f.peer_reviews && peer_review_plagiarism(pool, f).await?))
        && (f.manage_or_view_all_grades || visibility_allows(pool, f).await?);
    // `vericite_data[:provider] == :vericite`: the copy always says so
    if !can_view || !f.posted {
        return Ok(String::new());
    }
    *refresh = refresh_scores(pool, f, &mut data).await?;
    let Some(score) = get_str(&data, &asset) else {
        return Ok(String::new());
    };
    let Some(similarity) = get_sym(score, "similarity_score").filter(|v| truthy(Some(v))) else {
        return Ok(String::new());
    };
    let url = format!(
        "/courses/{}/assignments/{}/submissions/{}/vericite/{}",
        f.course_id, f.assignment_id, f.submission_user_id, asset
    );
    if f.updated_icons {
        return Ok(render_updated_icon(
            score,
            Some(&url),
            Some("Similarity score -- more information"),
            Some("See VeriCite results"),
        ));
    }
    let similarity = to_s(similarity);
    let state = get_sym(score, "state").map(to_s).unwrap_or_default();
    let state = html_escape(&state);
    Ok(format!(
        "              <span class=\"turnitin_score_container\">\n                <span class=\"vericite_score_container_caret {state}_score\"></span>\n                <a href=\"{url}\" target=\"_blank\" title=\"Similarity score -- more information\" class=\"tooltip not_external turnitin_similarity_score {state}_score\">\n                  {score}%\n                  <span class=\"tooltip_wrap right\">\n                    <span class=\"tooltip_text\">See VeriCite results</span>\n                  </span>\n                </a>\n              </span>\n",
        url = html_escape(&url),
        score = html_escape(&similarity),
    ))
}

/// The Turnitin score: `can_do(@submission, @current_user, :view_turnitin_report)`
/// (`can_view_plagiarism_report("turnitin", ...)`, where peer reviewers don't count).
async fn turnitin_html(pool: &PgPool, f: &Facts<'_>, score: Option<&Yaml>, asset: &str) -> Result<String, Fallback> {
    let Some(score) = score else {
        return Ok(String::new());
    };
    let Some(similarity) = get_sym(score, "similarity_score").filter(|v| truthy(Some(v))) else {
        return Ok(String::new());
    };
    let can_view =
        f.read_grade_for_plagiarism && (f.manage_or_view_all_grades || turnitin_visibility_allows(pool, f).await?);
    if !can_view {
        return Ok(String::new());
    }
    let url = format!(
        "/courses/{}/assignments/{}/submissions/{}/turnitin/{asset}",
        f.course_id, f.assignment_id, f.submission_user_id
    );
    if f.updated_icons {
        return Ok(render_updated_icon(score, Some(&url), None, None));
    }
    let similarity = to_s(similarity);
    let state = html_escape(&get_sym(score, "state").map(to_s).unwrap_or_default());
    Ok(format!(
        "              <span class=\"turnitin_score_container\">\n                <span class=\"turnitin_score_container_caret {state}_score\"></span>\n                <a href=\"{url}\" target=\"_blank\" class=\"not_external turnitin_similarity_score {state}_score\">{score}%</a>\n              </span>\n",
        url = html_escape(&url),
        score = html_escape(&similarity),
    ))
}

fn eval_visibility(visibility: Option<&str>, f: &Facts<'_>) -> bool {
    match visibility {
        Some("immediate") => true,
        Some("after_grading") => f.current_submission_graded,
        Some("after_due_date") => f.assignment_due_at.is_some_and(|d| d < f.now),
        _ => false,
    }
}

/// `settings[:originality_report_visibility]` of `assignment.turnitin_settings`:
/// empty settings default to Turnitin's, with `course.turnitin_originality`.
async fn turnitin_visibility_allows(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let settings = f
        .turnitin_settings
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "--- {}" && *s != "{}")
        .map(crate::api::raised::yaml)
        .transpose()?;
    let visibility = match settings {
        Some(s) => get_sym(&s, "originality_report_visibility").map(to_s),
        None => Some(
            canvas_db::graphql_reads::closest_turnitin_originality(pool, f.course_account_id)
                .await?
                .unwrap_or_else(|| "immediate".to_string()),
        ),
    };
    Ok(eval_visibility(visibility.as_deref(), f))
}

/// `settings[:originality_report_visibility]` of `assignment.vericite_settings`.
async fn visibility_allows(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let settings = f
        .turnitin_settings
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "--- {}" && *s != "{}")
        .map(crate::api::raised::yaml)
        .transpose()?;
    // empty settings default to `VeriCite::Client.default_assignment_vericite_settings`:
    // the plugin's `release_to_students`, "immediate" by default
    let visibility = match settings {
        Some(s) => get_sym(&s, "originality_report_visibility").map(to_s),
        None => {
            let plugin_vis = canvas_db::submission_plagiarism::plugin_setting_yaml(pool, "vericite")
                .await?
                .and_then(|raw| canvas_core::yaml::decode(&raw).ok())
                .and_then(|y| get(&y, "release_to_students").map(to_s))
                .filter(|s| !s.is_empty());
            Some(plugin_vis.unwrap_or_else(|| "immediate".to_string()))
        }
    };
    Ok(eval_visibility(visibility.as_deref(), f))
}

/// `user_can_peer_review_plagiarism?`: the viewer's own submission (from
/// `current_submissions_and_assessors`) is assigned to review this one.
async fn peer_review_plagiarism(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let (automatic, assign_at, overrides_only) =
        canvas_db::submission_plagiarism::peer_review_settings(pool, f.assignment_id).await?;
    let due_in_past = automatic.unwrap_or(false) && assign_at.is_none();
    Ok(canvas_db::submission_plagiarism::reviewer_assigned(
        pool,
        f.assignment_id,
        f.course_id,
        f.viewer,
        f.submission_user_id,
        due_in_past,
        f.now,
        overrides_only.unwrap_or(false),
    )
    .await?)
}
