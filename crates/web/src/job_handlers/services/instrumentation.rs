//! Scheduled and directly enqueued instrumentation share the mailbox clients.
pub(super) use super::super::messaging::instrumentation as process;

pub(super) async fn gauge(name: &str, count: u64) {
    super::super::messaging::gauge(name, count as i64).await;
}
