//! Wave 6 GraphQL operations owned by the graphql-rest worker.

use super::{GqlRequest, Outcome};

pub async fn dispatch(_req: &GqlRequest) -> Option<Outcome> {
    None
}
