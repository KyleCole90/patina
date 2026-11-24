//! Wave 5 GraphQL operations owned by the graphql-inbox_outcomes worker.

use super::{GqlRequest, Outcome};

pub async fn dispatch(_req: &GqlRequest) -> Option<Outcome> {
    None
}
