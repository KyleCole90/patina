//! New Quizzes reports URLs mentioned by the copied quiz after an update.
//! Only course files and wiki pages participate in the follow-up copy.
use canvas_core::yaml::RubyValue as Y;
use canvas_db::{PgPool, files_store as files, migrations_rows as db, pages_store as pages};
use indexmap::IndexMap;
use serde_json::Value;

use crate::api::{Call, Fallback, Param, find::where_id};
use crate::routes::migrations;

async fn asset(pool: &PgPool, url: &str) -> Result<Option<(i64, &'static str, i64)>, Fallback> {
    let path = url.split('#').next().unwrap_or_default();
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let path = path.split_once("://").map_or(path, |(_, rest)| rest.split_once('/').map_or("", |(_, p)| p));
    let mut parts = path.trim_matches('/').split('/');
    if parts.next() != Some("courses") {
        return Ok(None);
    }
    let Some(course) = parts.next().and_then(where_id) else { return Ok(None) };
    let decode = |raw: &str| crate::routes::files::percent_decode(&raw.replace('+', " "));
    match parts.next() {
        Some("pages") => {
            let Some(raw) = parts.next() else { return Ok(None) };
            let Some(wiki) = pages::find_course(pool, course).await?.and_then(|c| c.wiki_id) else { return Ok(None) };
            let name = decode(raw);
            let mut urls = vec![name.clone(), crate::stringex::to_url(&name)];
            if raw.contains('+') {
                urls.push(crate::routes::files::percent_decode(raw));
            }
            let mut page = match name.strip_prefix("page_id:").and_then(where_id) {
                Some(id) => pages::find_page_by_explicit_id(pool, wiki, id).await?,
                None => pages::find_page_by_urls(pool, wiki, &urls, true).await?,
            };
            if page.is_none() {
                page = pages::find_page_by_lookup_slug(pool, wiki, &name, true).await?;
            }
            Ok(page.map(|p| (course, "wiki_pages", p.id)))
        }
        Some("files") => {
            let next = parts.next();
            if next == Some("file_contents") {
                let relative = decode(&parts.collect::<Vec<_>>().join("/"));
                let id = crate::user_content::file_path::find_attachment_in_context_with_path(pool, "Course", course, &relative).await?;
                return Ok(id.map(|id| (course, "attachments", id)));
            }
            let id = next.and_then(where_id).or_else(|| {
                form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "preview").and_then(|(_, v)| where_id(&v))
            });
            let Some(id) = id else { return Ok(None) };
            Ok(files::attachment_or_replacement(pool, "Course", course, id).await?.map(|f| (course, "attachments", f.id)))
        }
        _ => Ok(None),
    }
}

pub(super) async fn import(
    call: &Call, course: &canvas_db::serializer_rows::Course, url: &str,
) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let response = crate::canvas_http::get(url, 3, call.ctx.app.test_mode).await.map_err(|e| {
        let (class, message) = crate::canvas_http::ruby_error(&e, url);
        Fallback::after_write(crate::after_write::RubyError { class, message })
    })?;
    let data: Value = serde_json::from_slice(&response.body).map_err(|e| {
        Fallback::after_write(crate::after_write::RubyError { class: "JSON::ParserError", message: e.to_string() })
    })?;
    if data.as_array().is_some_and(Vec::is_empty) || data.as_str() == Some("") {
        return Ok(None);
    }
    let Some(report) = data.as_object() else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError", message: format!("undefined method 'each_key' for {data}"),
        }));
    };
    let mut source = None;
    let mut ids = IndexMap::<String, Vec<Param>>::new();
    let mut global = false;
    for key in report.keys() {
        let Some((cid, kind, id)) = asset(pool, key).await? else { continue };
        if source.is_none() {
            source = Some(cid);
            global = !db::has_local_identifier_cc_export(pool, "Course", cid).await?;
        }
        let name = format!("{}_{id}", migrations::asset_string_prefix(kind));
        let key = Param::Str(migrations::cc_create_key(&name, "", global));
        ids.entry(kind.into()).or_default().push(key);
    }
    let Some(source) = source else { return Ok(None) };
    let params = ids.into_iter().map(|(k, v)| (k, Param::List(v))).collect();
    let copy = migrations::process_copy_params(&params, false, false, global).into_iter().map(|(k, v)| {
        (k, match v { Y::Hash(h) => Y::HashWithIndifferentAccess(h), other => other })
    }).collect();
    let copy = Y::HashWithIndifferentAccess(copy);
    let s = |v: &str| Y::Str(v.into());
    let settings = vec![
        (s("initiated_source"), Y::Symbol("new_quizzes".into())),
        (s("import_quizzes_next"), Y::Bool(false)),
        (s("source_course_id"), Y::Int(source)),
        (s("import_immediately"), Y::Bool(false)),
        (s("migration_ids_to_import"), Y::HashWithIndifferentAccess(vec![(s("copy"), copy.clone())])),
        (s("copy_options"), copy),
    ];
    let root = course.root_account_id;
    let chain = canvas_db::page_env_store::account_chain_settings(pool, root).await?;
    let root_settings = chain.first().and_then(|r| r.settings.as_deref());
    let now = call.ctx.clock.now_naive();
    let mut cm = db::insert_content_migration(pool, &db::NewContentMigration {
        context_type: "Course", context_id: course.id, user_id: call.ctx.login.as_ref().map(|l| l.user.id),
        workflow_state: "created", migration_type: "course_copy_importer",
        migration_settings: Some(&migrations::encode_hwia(settings.clone())), source_course_id: Some(source),
        root_account_id: root, started_at: None, finished_at: None, now,
    }).await?;
    migrations::queue_migration_with_settings(pool, now, &mut cm, settings, Some("CourseCopyWorker"), root_settings)
        .await?.map_err(Fallback::after_write)?;
    Ok(Some(canvas_db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD + cm.id))
}
