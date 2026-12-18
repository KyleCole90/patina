//! Account rubrics (`ui/features/rubrics`): the account's bookmarked
//! rubrics, as the course pages list them.

use super::super::ops_inbox_outcomes::{RubricOwner, rubrics_connection, shared_rubric};
use super::super::{GqlRequest, Outcome};
use super::{answer, body_of};

/// `AccountRubricsQuery`.
pub(super) async fn account_rubrics(req: &GqlRequest) -> Outcome {
    cut(req, rubrics_connection(req, false, RubricOwner::Account).await?).await
}

/// `SharedAccountRubricQuery`.
pub(super) async fn shared_account_rubric(req: &GqlRequest) -> Outcome {
    cut(req, shared_rubric(req, false, RubricOwner::Account).await?).await
}

/// The course document's answer cut to the account document's selection.
async fn cut(req: &GqlRequest, res: axum::response::Response) -> Outcome {
    match body_of(res).await? {
        Ok(body) => answer(req, body["data"].clone(), body.get("errors").cloned()),
        Err(res) => Ok(res),
    }
}

/// `FeaturesRubricQuery`: `RubricQuery` with the rubric's state.
pub(super) async fn features_rubric(req: &GqlRequest) -> Outcome {
    cut(req, super::super::ops_inbox_outcomes::rubric_preview(req, true, true).await?).await
}
