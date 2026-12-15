//! The Outcomes Service client (`CanvasOutcomesHelper`, `OutcomesRequestBatcher`):
//! JWT-authorized `CanvasHttp.get`s to the domain in the root account's
//! `settings[:provision]["outcomes"]`, split until each JWT is under 7 KiB,
//! paged by the `Per-Page` and `Total` headers.

pub use canvas_web_core::routes::outcomes_rubrics::outcomes_service::*;
use base64::Engine;
use hmac::Mac;
use serde_json::{Value, json};

use crate::api::Fallback;

/// `get_outcome_alignments(context, outcome_ids, additional)`; `None` where
/// the ids are blank (the caller checks the feature flag).
pub(crate) async fn outcome_alignments(
    client: &Client<'_>,
    context_uuid: &str,
    outcome_ids: &str,
    additional: Params,
) -> Result<Option<Vec<Value>>, Fallback> {
    if outcome_ids.is_empty() {
        return Ok(None);
    }
    let mut params: Params = vec![
        ("context_uuid".into(), json!(context_uuid)),
        ("external_outcome_id_list".into(), json!(outcome_ids)),
    ];
    params.extend(additional);
    Ok(Some(client.threaded_request("lmgb_results.show", "api/outcomes/list", params, true).await?))
}

/// `get_lmgb_results(context, assignment_ids, type, outcome_ids, user_uuids)`
/// with the default `quizzes.quiz` artifact type.
pub(crate) async fn lmgb_results(
    client: &Client<'_>,
    assignment_ids: &str,
    outcome_ids: &str,
    user_uuids: &str,
) -> Result<Option<Vec<Value>>, Fallback> {
    if assignment_ids.is_empty() || outcome_ids.is_empty() {
        return Ok(None);
    }
    let mut params: Params = vec![
        ("associated_asset_id_list".into(), json!(assignment_ids)),
        ("associated_asset_type".into(), json!("canvas.assignment.quizzes")),
        ("external_outcome_id_list".into(), json!(outcome_ids)),
    ];
    if !user_uuids.is_empty() {
        params.push(("user_uuid_list".into(), json!(user_uuids)));
    }
    params.push(("artifact_type".into(), json!("quizzes.quiz")));
    Ok(Some(client.threaded_request("lmgb_results.show", "api/authoritative_results", params, false).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_sorts_and_escapes() {
        let p: Params = vec![("b".into(), json!("1,2")), ("a".into(), json!(false)), ("c".into(), json!("x y"))];
        assert_eq!(to_query(&p), "a=false&b=1%2C2&c=x+y");
    }

    #[test]
    fn to_f() {
        assert_eq!(ruby_to_f("12abc"), 12.0);
        assert_eq!(ruby_to_f(""), 0.0);
        assert_eq!(ruby_to_f("2.5"), 2.5);
    }
}
