//! Jobs using the web domain crates register at process boot, before the
//! embedded worker or the test harness can claim a job.
use canvas_jobs::registry::{Call, WebHandlers, register_web};

mod courses;
mod grading;
mod messaging;
mod sis_accounts;

static APP: std::sync::OnceLock<crate::AppState> = std::sync::OnceLock::new();

pub fn app() -> &'static crate::AppState {
    APP.get().expect("job handlers registered during boot")
}

pub fn register(state: crate::AppState) {
    APP.get_or_init(|| state);
    macro_rules! area {
        ($area:ident) => {
            WebHandlers {
                tags: $area::TAGS,
                perform: |env, call| Box::pin($area::perform(env, call)),
                on_permanent_failure: |env, call, error| Box::pin($area::on_permanent_failure(env, call, error)),
            }
        };
    }
    static HANDLERS: &[WebHandlers] = &[area!(courses), area!(grading), area!(messaging), area!(sis_accounts)];
    register_web(HANDLERS);
}
