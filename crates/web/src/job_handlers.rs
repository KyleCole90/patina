//! Jobs using the web domain crates register at process boot, before the
//! embedded worker or the test harness can claim a job.
use canvas_jobs::registry::{Call, WebHandlers, register_web};

mod courses;
mod grading;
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

/// `Attachment#set_root_account` (before_validation) for an attachment a
/// job saves: a null `root_account_id` takes `Attachment.current_root_account`,
/// which a job sets to `job.account`; delayed_jobs has no account, so
/// `DefaultJobAccount` gives `Account.default`.
pub(crate) async fn job_root_account(
    env: &canvas_jobs::worker::Env<'_>,
) -> Result<Option<i64>, canvas_jobs::worker::JobError> {
    Ok(canvas_db::accounts::special(env.pool, "default").await?.map(|a| a.id))
}

/// The root account (and so the `account_<id>` namespace) of an attachment a
/// job creates: no Rails job sets one, so `set_root_account` always takes
/// `Account.default`; `context_root` only stands in when there is none.
pub(crate) async fn attachment_root(pool: &sqlx::PgPool, context_root: i64) -> Result<i64, sqlx::Error> {
    Ok(canvas_db::accounts::special(pool, "default").await?.map_or(context_root, |a| a.id))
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
