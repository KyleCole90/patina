//! Jobs using the web domain crates register at process boot, before the
//! embedded worker or the test harness can claim a job.
use canvas_jobs::registry::{Call, WebHandlers, register_web};

mod courses;
mod grading;
pub(crate) use grading::submit_homework::{find_existing_md5_root, run_after_attachment_saved};
mod messaging;
pub(crate) mod misc;
mod live;
mod periodic;
mod microsoft_sync;
pub mod reports;
mod rotation;
mod services;
mod sis_accounts;
mod statsd;
pub use statsd::init as init_statsd;

static APP: std::sync::OnceLock<crate::AppState> = std::sync::OnceLock::new();

/// A new job attachment falls back to its context only when there is
/// no default account. Clones retain their source namespace.
pub(crate) async fn attachment_root(pool: &sqlx::PgPool, context_root: i64) -> Result<i64, sqlx::Error> {
    Ok(canvas_jobs::worker::job_root_account(pool).await?.unwrap_or(context_root))
}

pub fn app() -> &'static crate::AppState {
    APP.get().expect("job handlers registered during boot")
}

pub fn try_app() -> Option<&'static crate::AppState> {
    APP.get()
}

pub fn register(state: crate::AppState) {
    APP.get_or_init(|| state);
    canvas_jobs::error_report::register_unknown_email(canvas_web_core::api::error_report::unknown_email);
    macro_rules! area {
        ($area:ident) => {
            WebHandlers {
                tags: $area::TAGS,
                perform: |env, call| Box::pin($area::perform(env, call)),
                on_permanent_failure: |env, call, error| Box::pin($area::on_permanent_failure(env, call, error)),
            }
        };
    }
    static HANDLERS: std::sync::OnceLock<Vec<WebHandlers>> = std::sync::OnceLock::new();
    register_web(HANDLERS.get_or_init(|| {
        let mut handlers = vec![
            area!(courses),
            area!(grading),
            area!(messaging),
            area!(misc),
            area!(live),
            area!(rotation),
            area!(periodic),
            area!(microsoft_sync),
            area!(reports),
            area!(sis_accounts),
            canvas_migrate::HANDLERS,
        ];
        for tags in services::registered() {
            handlers.push(WebHandlers {
                tags,
                perform: |env, call| Box::pin(services::perform(env, call)),
                on_permanent_failure: |_, _, _| Box::pin(async { Ok(()) }),
            });
        }
        handlers
    }));
}
