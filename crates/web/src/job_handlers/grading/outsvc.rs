//! The two delayed Outcomes Service writes share the importer's credentials.
use super::{Call, Clock, Env, JobError, R};
use canvas_web_core::routes::outcomes_rubrics::outcomes_service as service;
pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let err = |e: canvas_web_core::api::Fallback| JobError::new(e.0);
    match (&call.receiver, call.method.as_str(), call.args.as_slice()) {
        (R::ActiveRecord { id, .. }, "call_outcome_alignment_service_clone", []) => {
            let (root,source,course,original):(i64,i64,i64,i64)=sqlx::query_as(
                "SELECT a.root_account_id,a.duplicate_of_id,a.context_id,orig.context_id
                   FROM public.assignments a JOIN public.assignments orig ON orig.id=a.duplicate_of_id
                  WHERE a.id=$1").bind(id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found("Assignment"))?;
            let account = canvas_db::accounts::find(env.pool, root)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?;
            let request = canvas_web_core::api::Call {
                ctx: canvas_web_core::Ctx::for_service(
                    super::super::app(),
                    Clock::Frozen(env.now().and_utc()),
                    account,
                ),
                params: Default::default(),
                enc: Default::default(),
                origin: "http://localhost".into(),
            };
            if !service::batch_clone(&request, root, source, *id, course, original)
                .await
                .map_err(err)?
            {
                return Err(JobError::new("Outcomes Service alignment clone failed"));
            }
        }
        (
            R::Class(_),
            "toggle_feature_flag",
            [
                R::ActiveRecord { class, id },
                R::Str(flag),
                R::Bool(enabled),
            ],
        ) if class == "Account" => {
            let provision = service::Provision::for_account(env.pool, *id)
                .await
                .map_err(err)?
                .ok_or_else(|| JobError::new("Missing Outcomes Service settings"))?;
            let domain = provision
                .domain
                .as_deref()
                .ok_or_else(|| JobError::new("Missing Outcomes Service domain"))?;
            let jwt = provision
                .jwt("features.manage", &[], env.now())
                .map_err(err)?;
            let action = if *enabled { "enable" } else { "disable" };
            let url = format!("{}://{domain}/api/features/{action}", service::protocol());
            let body = form_urlencoded::Serializer::new(String::new())
                .append_pair("feature_flag", flag)
                .finish();
            let response = canvas_web_core::canvas_http::request_authorized(
                "POST",
                &url,
                3,
                env.local,
                Some(&jwt),
                Some(&body),
            )
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
            if response.status != 204 {
                tracing::warn!(
                    status = response.status,
                    "Unexpected response from Outcomes Service toggling feature flag"
                );
            }
        }
        _ => return Err(JobError::new("Invalid Outcomes Service job")),
    }
    Ok(())
}
