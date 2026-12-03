//! The plagiarism scores in `submissions/show.html.erb`'s header: the
//! Turnitin score (`turnitin_data[:provider] == nil`) and the VeriCite score
//! (`can_view_plagiarism_report('vericite', ...) && posted?`).

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::PgPool;

use crate::api::Fallback;
use crate::redirect::html_escape;

/// What the header needs to decide on the VeriCite score.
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
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => {
            e.iter().find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key)).map(|(_, v)| v)
        }
        _ => None,
    }
}

fn get_sym<'a>(h: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match h {
        Yaml::Hash(e) => e.iter().find(|(k, _)| matches!(k, Yaml::Symbol(s) if s == key)).map(|(_, v)| v),
        Yaml::HashWithIndifferentAccess(_) => get(h, key),
        _ => None,
    }
}

fn get_str<'a>(h: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match h {
        Yaml::Hash(e) => e.iter().find(|(k, _)| matches!(k, Yaml::Str(s) if s == key)).map(|(_, v)| v),
        Yaml::HashWithIndifferentAccess(_) => get(h, key),
        _ => None,
    }
}

/// `value.to_s` for the scalars these hashes hold.
fn to_s(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        Yaml::Nil => Some(String::new()),
        _ => None,
    }
}

fn truthy(v: Option<&Yaml>) -> bool {
    !matches!(v, None | Some(Yaml::Nil) | Some(Yaml::Bool(false)))
}

/// The header's plagiarism HTML, `""` when it shows none.
pub(super) async fn header_html(pool: &PgPool, f: &Facts<'_>) -> Result<String, Fallback> {
    let raw = f.turnitin_data.map(str::trim).unwrap_or("");
    if raw.is_empty() || raw == "{}" || raw == "--- {}" {
        return Ok(String::new());
    }
    let data = yaml::decode(raw).map_err(|_| Fallback("submissions#show plagiarism data"))?;
    let asset = format!("submission_{}", f.submission_id);
    let provider = get_sym(&data, "provider");
    let score = get_str(&data, &asset);
    if !truthy(provider) {
        // the Turnitin score: `can_do(@submission, @current_user, :view_turnitin_report)`
        return turnitin_html(pool, f, score, &asset).await;
    }
    // `vericite_data_hash[:provider].to_s == "vericite"`
    if provider.and_then(to_s).as_deref() != Some("vericite") {
        return Ok(String::new());
    }
    // `vericite_data(lookup_data: true)`: the `vericite` plugin decides on a lookup
    if canvas_db::submissions_rows::plugin_setting_enabled(pool, "vericite").await? {
        return Err(Fallback("submissions#show vericite score lookup"));
    }
    let can_view = (f.read_grade_for_plagiarism || (f.peer_reviews && peer_review_plagiarism(pool, f).await?))
        && (f.manage_or_view_all_grades || visibility_allows(pool, f).await?);
    // `vericite_data[:provider] == :vericite`: the copy always says so
    let Some(score) = score.filter(|_| can_view && f.posted) else {
        return Ok(String::new());
    };
    let Some(similarity) = get_sym(score, "similarity_score").filter(|v| truthy(Some(v))) else {
        return Ok(String::new());
    };
    if f.updated_icons {
        return Err(Fallback("submissions#show updated plagiarism icons"));
    }
    let similarity = to_s(similarity).ok_or(Fallback("submissions#show plagiarism score type"))?;
    let state = get_sym(score, "state").and_then(to_s).unwrap_or_default();
    let url = format!(
        "/courses/{}/assignments/{}/submissions/{}/vericite/{}",
        f.course_id, f.assignment_id, f.submission_user_id, asset
    );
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
    if f.updated_icons {
        return Err(Fallback("submissions#show updated plagiarism icons"));
    }
    let similarity = to_s(similarity).ok_or(Fallback("submissions#show plagiarism score type"))?;
    let state = html_escape(&get_sym(score, "state").and_then(to_s).unwrap_or_default());
    let url = format!(
        "/courses/{}/assignments/{}/submissions/{}/turnitin/{asset}",
        f.course_id, f.assignment_id, f.submission_user_id
    );
    Ok(format!(
        "              <span class=\"turnitin_score_container\">\n                <span class=\"turnitin_score_container_caret {state}_score\"></span>\n                <a href=\"{url}\" target=\"_blank\" class=\"not_external turnitin_similarity_score {state}_score\">{score}%</a>\n              </span>\n",
        url = html_escape(&url),
        score = html_escape(&similarity),
    ))
}

/// `settings[:originality_report_visibility]` of `assignment.turnitin_settings`:
/// empty settings default to Turnitin's, with `course.turnitin_originality`.
async fn turnitin_visibility_allows(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let settings = f
        .turnitin_settings
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "--- {}" && *s != "{}")
        .map(yaml::decode)
        .transpose()
        .map_err(|_| Fallback("submissions#show turnitin_settings"))?;
    let visibility = match settings {
        Some(s) => get_sym(&s, "originality_report_visibility").and_then(to_s),
        None => Some(
            canvas_db::graphql_reads::closest_turnitin_originality(pool, f.course_account_id)
                .await?
                .unwrap_or_else(|| "immediate".to_string()),
        ),
    };
    match visibility.as_deref() {
        Some("immediate") => Ok(true),
        Some("after_grading") | Some("after_due_date") => Err(Fallback("submissions#show turnitin visibility")),
        _ => Ok(false),
    }
}

/// `settings[:originality_report_visibility]` of `assignment.vericite_settings`.
async fn visibility_allows(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let settings = f
        .turnitin_settings
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "--- {}" && *s != "{}")
        .map(yaml::decode)
        .transpose()
        .map_err(|_| Fallback("submissions#show turnitin_settings"))?;
    // empty settings default to `VeriCite::Client.default_assignment_vericite_settings`:
    // the plugin's `release_to_students`, "immediate" by default
    let Some(settings) = settings else {
        if canvas_db::submission_plagiarism::plugin_setting_exists(pool, "vericite").await? {
            return Err(Fallback("submissions#show vericite plugin settings"));
        }
        return Ok(true);
    };
    match get_sym(&settings, "originality_report_visibility").and_then(to_s).as_deref() {
        Some("immediate") => Ok(true),
        Some("never") | None => Ok(false),
        Some("after_grading") | Some("after_due_date") => Err(Fallback("submissions#show vericite visibility")),
        Some(_) => Ok(false),
    }
}

/// `user_can_peer_review_plagiarism?`: the viewer's own submission (from
/// `current_submissions_and_assessors`) is assigned to review this one.
async fn peer_review_plagiarism(pool: &PgPool, f: &Facts<'_>) -> Result<bool, Fallback> {
    let (automatic, assign_at, overrides_only) =
        canvas_db::submission_plagiarism::peer_review_settings(pool, f.assignment_id).await?;
    if automatic.unwrap_or(false) && assign_at.is_none() {
        // `submissions.due_in_past`
        return Err(Fallback("submissions#show automatic peer review plagiarism"));
    }
    if !canvas_db::submission_plagiarism::reviewer_assigned(pool, f.assignment_id, f.course_id, f.viewer, f.submission_user_id)
        .await?
    {
        return Ok(false);
    }
    // `students_with_visibility`: overrides are the visibility rules' job
    if overrides_only.unwrap_or(false) {
        return Err(Fallback("submissions#show peer review plagiarism visibility"));
    }
    Ok(true)
}
