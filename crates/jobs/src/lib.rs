//! Background jobs on `delayed_jobs`, the inst-jobs 3.3.2 table Rails uses.
//!
//! - [`queue`]: enqueue (strand, n_strand, singleton, priority, run_at) and
//!   the claim, finish and failure writes, as inst-jobs does them.
//! - [`job`]: the typed registry of job kinds and the handler format.
//! - [`progress`]: `Progress` rows that jobs report through.
//! - [`worker`]: run claimed jobs; the drain behind `run_jobs`, and the
//!   polling loop.
//!
//! Rust jobs live on [`queue::RUST_QUEUE`]; Ruby's stay on `canvas_queue`.
//! Rust also claims supported Ruby tags on the shared queue.

pub mod job;
pub mod kinds;
pub mod periodic;
pub mod progress;
pub mod queue;
pub mod registry;
pub mod ruby;
pub mod worker;

pub use chrono;
pub use job::Job;

#[cfg(test)]
mod tests;
