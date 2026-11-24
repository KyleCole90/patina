//! Wave 5 GraphQL operations owned by the graphql-grading worker.

use super::{GqlRequest, Outcome};

pub async fn dispatch(_req: &GqlRequest) -> Option<Outcome> {
    None
}
