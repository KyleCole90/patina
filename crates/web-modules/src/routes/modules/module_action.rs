//! `ContextModule#update_for` and `ContextModuleProgression#update_requirement_met!`
//! for an assignment's module items, run for the module events a grading write
//! collected (`canvas_db::module_events`).

pub use canvas_web_core::routes::modules::module_action::*;
use canvas_db::module_events::ModuleEvent;
use crate::api::Fallback;

/// `assignment.context_module_action(user, action, points)` for each event, in order.
// write-safety-answered: run only by `with_module_actions_env`, after its write
pub(crate) async fn run_events(ctx: ActionEnv<'_>, events: &[ModuleEvent]) -> Result<(), Fallback> {
    run_events_with_base(ctx, "http://localhost", None, events).await
}
