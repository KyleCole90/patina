//! Wave 7 GraphQL operations owned by the graphql worker.

use super::{GqlRequest, Outcome};

pub async fn dispatch(_req: &GqlRequest) -> Option<Outcome> {
    None
}
