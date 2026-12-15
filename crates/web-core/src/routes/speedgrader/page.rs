//! The part of `routes::speedgrader::page` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader/page.rs.

use std::collections::HashMap;
use std::sync::OnceLock;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::speedgrader_rows as db;
use minijinja::{Environment, Value as Tpl, context};
use crate::api::Fallback;

pub fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // Match Rails ERB::Util.html_escape: escape & < > " ' (as &#39;), never `/`
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                let s = value.to_string();
                let mut escaped = String::with_capacity(s.len());
                for ch in s.chars() {
                    match ch {
                        '&' => escaped.push_str("&amp;"),
                        '<' => escaped.push_str("&lt;"),
                        '>' => escaped.push_str("&gt;"),
                        '"' => escaped.push_str("&quot;"),
                        '\'' => escaped.push_str("&#39;"),
                        _ => escaped.push(ch),
                    }
                }
                out.write_str(&escaped)?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_template(
            "speed_grader.html",
            include_str!("../../../../web/templates/speedgrader/speed_grader.html"),
        )
        .expect("speed_grader template");
        e.add_template(
            "rubric_full.html",
            include_str!("../../../../web/templates/speedgrader/rubric_full.html"),
        )
        .expect("rubric_full template");
        e.add_template(
            "rubric_summary.html",
            include_str!("../../../../web/templates/speedgrader/rubric_summary.html"),
        )
        .expect("rubric_summary template");
        e.add_template(
            "rubric_dialog.html",
            include_str!("../../../../web/templates/speedgrader/rubric_dialog.html"),
        )
        .expect("rubric_dialog template");
        e
    })
}

pub fn format_round_if_whole(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

pub fn format_float_one_dec(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{:.1}", v)
    } else {
        format!("{v}")
    }
}

#[derive(Clone)]
pub struct ParsedRating {
    pub id: String,
    pub description: String,
    pub long_description: String,
    pub points: f64,
    pub points_is_int: bool,
}

#[derive(Clone)]
pub struct ParsedCriterion {
    pub id: String,
    pub description: String,
    pub long_description: String,
    pub points: f64,
    pub points_is_int: bool,
    pub mastery_points: Option<f64>,
    pub learning_outcome_id: Option<i64>,
    pub ignore_for_scoring: bool,
    pub criterion_use_range: bool,
    pub ratings: Vec<ParsedRating>,
}

pub fn parse_rubric_criteria_for_view(raw: Option<&str>) -> Vec<ParsedCriterion> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(Yaml::Array(items)) = yaml::decode(s) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|item| {
            let entries = match item {
                Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
                _ => return None,
            };
            let get = |name: &str| -> Option<&Yaml> {
                entries.iter().find_map(|(k, v)| match k {
                    Yaml::Str(s) | Yaml::Symbol(s) if s == name => Some(v),
                    _ => None,
                })
            };
            let as_str = |v: &Yaml| match v {
                Yaml::Str(s) => s.clone(),
                Yaml::Int(n) => n.to_string(),
                _ => String::new(),
            };
            let as_f64 = |v: &Yaml| match v {
                Yaml::Float(f) => Some(*f),
                Yaml::Int(n) => Some(*n as f64),
                Yaml::Str(s) => s.parse::<f64>().ok(),
                _ => None,
            };
            let id = get("id").map(as_str).unwrap_or_default();
            let description = get("description")
                .map(as_str)
                .unwrap_or_else(|| "Description of criterion".into());
            let long_description = get("long_description").map(as_str).unwrap_or_default();
            let raw_c_pts = get("points");
            let points = raw_c_pts.and_then(as_f64).unwrap_or(0.0);
            let points_is_int = matches!(raw_c_pts, Some(Yaml::Int(_)));
            let mastery_points = get("mastery_points").and_then(as_f64);
            let learning_outcome_id = get("learning_outcome_id").and_then(|v| match v {
                Yaml::Int(n) => Some(*n),
                Yaml::Str(s) => s.parse::<i64>().ok(),
                _ => None,
            });
            let ignore_for_scoring = matches!(get("ignore_for_scoring"), Some(Yaml::Bool(true)));
            let criterion_use_range = matches!(get("criterion_use_range"), Some(Yaml::Bool(true)));
            let ratings = match get("ratings") {
                Some(Yaml::Array(rs)) => rs
                    .iter()
                    .filter_map(|ri| {
                        let re = match ri {
                            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
                            _ => return None,
                        };
                        let rget = |name: &str| -> Option<&Yaml> {
                            re.iter().find_map(|(k, v)| match k {
                                Yaml::Str(s) | Yaml::Symbol(s) if s == name => Some(v),
                                _ => None,
                            })
                        };
                        let raw_pts = rget("points");
                        Some(ParsedRating {
                            id: rget("id").map(as_str).unwrap_or_default(),
                            description: rget("description").map(as_str).unwrap_or_default(),
                            long_description: rget("long_description")
                                .map(as_str)
                                .unwrap_or_default(),
                            points: raw_pts.and_then(as_f64).unwrap_or(0.0),
                            points_is_int: matches!(raw_pts, Some(Yaml::Int(_))),
                        })
                    })
                    .collect(),
                _ => vec![],
            };
            Some(ParsedCriterion {
                id,
                description,
                long_description,
                points,
                points_is_int,
                mastery_points,
                learning_outcome_id,
                ignore_for_scoring,
                criterion_use_range,
                ratings,
            })
        })
        .collect()
}

pub fn parse_saved_comments(summary_data_raw: Option<&str>) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    let Some(s) = summary_data_raw.filter(|s| !s.trim().is_empty()) else {
        return out;
    };
    let Ok(val) = yaml::decode(s) else {
        return out;
    };
    let entries = match val {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return out,
    };
    let Some(saved) = entries.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == "saved_comments" => Some(v),
        _ => None,
    }) else {
        return out;
    };
    let sc_entries = match saved {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return out,
    };
    for (k, v) in sc_entries {
        let key = match k {
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            _ => continue,
        };
        if let Yaml::Array(arr) = v {
            let list: Vec<String> = arr
                .iter()
                .filter_map(|x| match x {
                    Yaml::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            out.insert(key, list);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn render_rubric_full_for_show(
    course_id: i64,
    assoc: &db::SgRubricAssociation,
    rubric: &db::SgRubric,
    base_url: &str,
    find_png: &str,
    rubric_comment_png: &str,
    assessing: bool,
    can_manage_rubrics: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    show_grading_checkbox: bool,
    assessments_count: i64,
    anonymize_student: bool,
    hide_points: bool,
) -> Result<String, Fallback> {
    render_rubric_full_inner(
        course_id,
        assoc,
        rubric,
        base_url,
        find_png,
        rubric_comment_png,
        assessing,
        can_manage_rubrics,
        non_scoring_rubrics,
        range_rating_enabled,
        show_grading_checkbox,
        assessments_count,
        anonymize_student,
        hide_points,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_rubric_full_inner(
    course_id: i64,
    assoc: &db::SgRubricAssociation,
    rubric: &db::SgRubric,
    base_url: &str,
    find_png: &str,
    rubric_comment_png: &str,
    assessing: bool,
    can_manage_rubrics: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    show_grading_checkbox: bool,
    assessments_count: i64,
    anonymize_student: bool,
    hide_points: bool,
) -> Result<String, Fallback> {
    let saved_comments_map = parse_saved_comments(assoc.summary_data.as_deref());
    let raw_criteria = parse_rubric_criteria_for_view(rubric.data.as_deref());
    let criteria_tpl: Vec<Tpl> = raw_criteria
        .iter()
        .map(|c| {
            let ratings_src: Vec<ParsedRating> = if c.ratings.is_empty() {
                vec![
                    ParsedRating {
                        id: "blank".into(),
                        description: "Full Marks".into(),
                        long_description: String::new(),
                        points: 5.0,
                        points_is_int: true,
                    },
                    ParsedRating {
                        id: "blank_2".into(),
                        description: "No Marks".into(),
                        long_description: String::new(),
                        points: 0.0,
                        points_is_int: true,
                    },
                ]
            } else {
                c.ratings.clone()
            };
            let len = ratings_src.len();
            let ratings_tpl: Vec<Tpl> = ratings_src
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    let last = idx == len - 1;
                    let edge = idx == 0 || last;
                    let next_r = ratings_src.get(idx + 1);
                    let min_pts = next_r.map(|nr| nr.points).unwrap_or(0.0);
                    let min_pts_str = match next_r {
                        Some(nr) if nr.points_is_int => format!("{}", nr.points.round() as i64),
                        Some(nr) => format_float_one_dec(nr.points),
                        None => "0".to_string(),
                    };
                    let infinitesimal = (min_pts - r.points).abs() < 1e-9;
                    let use_range =
                        c.criterion_use_range && !infinitesimal && range_rating_enabled;
                    context! {
                        id => r.id.as_str(),
                        description => r.description.as_str(),
                        long_description => r.long_description.as_str(),
                        points_rounded => format_round_if_whole(r.points),
                        min_points => min_pts_str,
                        edge,
                        last,
                        infinitesimal,
                        use_range,
                    }
                })
                .collect();

            let sc_list: Vec<Tpl> = saved_comments_map
                .get(&c.id)
                .map(|v| {
                    v.iter()
                        .map(|s| {
                            let short: String = s.chars().take(51).collect();
                            context! { full => s.as_str(), short }
                        })
                        .collect()
                })
                .unwrap_or_default();

            context! {
                id => c.id.as_str(),
                description => c.description.as_str(),
                long_description => c.long_description.as_str(),
                learning_outcome_id => c.learning_outcome_id.is_some(),
                learning_outcome_id_str => c.learning_outcome_id.map(|n| n.to_string()).unwrap_or_default(),
                ignore_for_scoring => c.ignore_for_scoring,
                mastery_points_str => c.mastery_points.map(format_round_if_whole).unwrap_or_default(),
                range_visible => range_rating_enabled && c.learning_outcome_id.is_none(),
                use_range_checked => c.criterion_use_range && range_rating_enabled,
                points_str => if c.points_is_int {
                    format!("{}", c.points.round() as i64)
                } else {
                    format_float_one_dec(c.points)
                },
                points_rounded => format_round_if_whole(c.points),
                has_saved_comments => !sc_list.is_empty(),
                saved_comments => sc_list,
                ratings => ratings_tpl,
            }
        })
        .collect();

    let assoc_hide_points = assoc.hide_points.unwrap_or(false);
    templates()
        .get_template("rubric_full.html")
        .and_then(|t| {
            t.render(context! {
                course_id,
                association_id => assoc.id,
                rubric_id => rubric.id,
                rubric_title => rubric.title.as_deref().unwrap_or("Some Rubric"),
                base_url,
                find_png,
                rubric_comment_png,
                assessing,
                use_for_grading => assoc.use_for_grading.unwrap_or(false),
                free_form => rubric.free_form_criterion_comments.unwrap_or(false),
                rubric_hide_score_total => rubric.hide_score_total.unwrap_or(false),
                assoc_hide_score_total => assoc.hide_score_total.unwrap_or(false),
                hide_outcome_results => assoc.hide_outcome_results.unwrap_or(false),
                hide_points,
                assoc_hide_points,
                anonymize_student,
                can_update_association => can_manage_rubrics,
                can_delete_association => can_manage_rubrics,
                can_update_rubric => can_manage_rubrics && !rubric.read_only.unwrap_or(false),
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox,
                assessments_count,
                points_possible_rounded => format_round_if_whole(rubric.points_possible.unwrap_or(5.0)),
                criteria => criteria_tpl,
            })
        })
        .map_err(|e| Fallback::template_error("rubric_full", &e))
}
