//! Assignment pages (`ui/shared/assignments/graphql`): the logged-out
//! student view.

use super::super::{GqlRequest, Outcome};
use super::{answer, body_of};

/// `GetStudentAssignmentLoggedOut`: `GetStudentAssignment`'s assignment
/// without a submission.
pub(super) async fn student_logged_out(req: &GqlRequest) -> Outcome {
    let res = super::super::ops_reads::student_assignment_only(req).await?;
    match body_of(res).await? {
        Ok(body) => answer(req, body["data"].clone(), body.get("errors").cloned()),
        Err(res) => Ok(res),
    }
}
