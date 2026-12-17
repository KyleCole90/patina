use crate::Result;
use canvas_core::yaml::{self, Value};
use sqlx::{Executor, PgConnection, query, query_as};

fn key(v: &Value) -> Option<&str> {
    match v {
        Value::Str(s) | Value::Symbol(s) => Some(s),
        _ => None,
    }
}
fn fields(v: &mut Value) -> Option<&mut Vec<(Value, Value)>> {
    match v {
        Value::Hash(h) | Value::HashWithIndifferentAccess(h) => Some(h),
        _ => None,
    }
}
fn field<'a>(v: &'a mut Value, name: &str) -> Option<&'a mut Value> {
    fields(v)?
        .iter_mut()
        .find(|(k, _)| key(k) == Some(name))
        .map(|(_, v)| v)
}

fn remove_covid(settings: &mut Value) -> bool {
    let Some(Value::Array(links)) = field(settings, "custom_help_links") else {
        return false;
    };
    let mut featured = None;
    links.retain_mut(|link| {
        let covid = field(link, "id").and_then(|v| key(v)) == Some("covid");
        if covid {
            featured.get_or_insert(matches!(
                field(link, "is_featured"),
                Some(Value::Bool(true))
            ));
        }
        !covid
    });
    if featured == Some(true) {
        for link in links {
            if field(link, "id").and_then(|v| key(v)) == Some("search_the_canvas_guides") {
                if let Some(v) = field(link, "is_featured") {
                    *v = Value::Bool(true);
                } else {
                    fields(link)
                        .unwrap()
                        .push((Value::Symbol("is_featured".into()), Value::Bool(true)));
                }
                break;
            }
        }
    }
    featured.is_some()
}

async fn scopes(db: &mut PgConnection, remove: bool, bounds: (i64, i64)) -> Result<()> {
    let rows: Vec<(i64, String)> =
        query_as("SELECT id,scopes FROM developer_keys WHERE id BETWEEN $1 AND $2 AND scopes LIKE '%url:%' ORDER BY id").bind(bounds.0).bind(bounds.1)
            .fetch_all(&mut *db)
            .await?;
    for (id, text) in rows {
        let mut value = yaml::decode(&text).map_err(|e| format!("{e:?}"))?;
        let Value::Array(items) = &mut value else {
            continue;
        };
        let original = items.clone();
        if remove {
            items.retain(|v| {
                !include_str!("../deleted_scopes.txt")
                    .lines()
                    .any(|line| Some(line) == key(v))
            });
        } else {
            for v in items.iter_mut() {
                if let Value::Str(s) = v {
                    for context in ["accounts/:account_id", "courses/:course_id"] {
                        let base =
                            format!("url:GET|/api/v1/{context}/external_tools/:external_tool_id");
                        if *s == format!("{base}(/*full_path)") {
                            *s = base;
                        }
                    }
                }
            }
        }
        if *items != original {
            query("UPDATE developer_keys SET scopes=$1,updated_at=now() WHERE id=$2")
                .bind(yaml::encode(&value))
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

pub fn permissions(version: &str) -> (&'static str, &'static [&'static str]) {
    match version {
        "20260127134738" => ("manage_account_settings", &["access_oak_teacher"]),
        "20260219153700" => ("manage_account_settings", &["manage_nav_menu_links"]),
        "20260331085239" => (
            "manage_course_content_edit",
            &[
                "edit_discussion_anonymity",
                "edit_discussion_options",
                "edit_discussion_views",
                "apply_default_discussion_options",
            ],
        ),
        "20260331085240" => ("manage_course_content_edit", &["manage_course_navigation"]),
        "20260331085241" => ("manage_courses_admin", &["manage_course_feature_options"]),
        "20260331183954" => (
            "manage_account_settings",
            &[
                "manage_rules_view",
                "manage_rules_add",
                "manage_rules_edit",
                "manage_rules_delete",
            ],
        ),
        _ => ("", &[]),
    }
}

pub async fn run(
    db: &mut PgConnection,
    version: &str,
    test: bool,
    local: bool,
    bounds: (i64, i64),
    receiver: Option<&canvas_jobs::ruby::RubyValue>,
) -> Result<()> {
    let permissions = permissions(version);
    for permission in permissions.1 {
        query(include_str!("../sql/permissions.sql"))
            .bind(permissions.0)
            .bind(permission)
            .execute(&mut *db)
            .await?;
    }
    match version {
        "20260112133727" => {
            db.execute(include_str!("../sql/grade_icons.sql")).await?;
        }
        "20260219210047" => {
            let rows:Vec<(i64,String)>=query_as("SELECT id,settings FROM accounts WHERE root_account_id=0 AND id BETWEEN 1 AND 9999999999999 AND workflow_state<>'deleted' AND settings LIKE '%covid%'").fetch_all(&mut *db).await?;
            for (id, text) in rows {
                let mut settings = yaml::decode(&text).map_err(|e| format!("{e:?}"))?;
                if remove_covid(&mut settings) {
                    query("UPDATE accounts SET settings=$1,updated_at=now() WHERE id=$2")
                        .bind(yaml::encode(&settings))
                        .bind(id)
                        .execute(&mut *db)
                        .await?;
                }
            }
        }
        "20260224132152" => {
            crate::submissions::run(db, local).await?;
        }
        "20260305164608" => scopes(db, true, bounds).await?,
        "20260303134706" | "20260327005556" => {
            crate::content::associate(db, version == "20260327005556", local && !test, None, None)
                .await?
        }
        "20260310150000" if !test => crate::content::clean_syllabi(db, bounds).await?,
        // CanvasOperations::DataFixup rejects test migration targets before running the operation.
        _ if test => {}
        "20260210235011" | "20260213115455" => {
            crate::lti::update(db, version == "20260213115455", local, bounds, receiver).await?
        }
        "20260311102627" => {
            query(include_str!("../sql/saml.sql"))
                .bind(bounds.0)
                .bind(bounds.1)
                .execute(&mut *db)
                .await?;
        }
        "20260422164602" => {
            let ids: Vec<i64> = sqlx::query_scalar(include_str!("../sql/enrollments.sql"))
                .bind(bounds.0)
                .bind(bounds.1)
                .fetch_all(&mut *db)
                .await?;
            for id in ids {
                let user = canvas_db::shards::global_id(crate::jobs::shard(db).await?, id);
                crate::invalidate(&format!("{{cache_register/users/{user}}}/enrollments"))?;
            }
        }
        "20260323000002" | "20260325201852" => {
            crate::lti::inherit(db, version == "20260325201852", local, bounds, receiver).await?;
        }
        "20260203134857" => scopes(db, false, bounds).await?,
        "20260210234646" => {
            let mut ids:Vec<i64>=sqlx::query_scalar("UPDATE developer_keys SET public_jwk=NULL WHERE public_jwk='[]'::jsonb AND id BETWEEN $1 AND $2 RETURNING id").bind(bounds.0).bind(bounds.1).fetch_all(&mut *db).await?;
            if !ids.is_empty() {
                ids.sort_unstable();
                let shard = crate::jobs::shard(db).await?;
                let mut report = String::new();
                for batch in ids.chunks(1000) {
                    report.push_str(
                        &batch
                            .iter()
                            .map(|&id| canvas_db::shards::global_id(shard, id).to_string())
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    report.push('\n');
                }
                crate::audit::write(
                    db,
                    "DataFixup::ClearEmptyArrayPublicJwkOnDeveloperKeys",
                    &report,
                    local,
                    receiver,
                )
                .await?;
            }
        }
        "20260218150746" => {
            query(include_str!("../sql/replacements.sql"))
                .bind(bounds.0)
                .bind(bounds.1)
                .execute(&mut *db)
                .await?;
        }
        "20260227111852" => {
            query(include_str!("../sql/contexts.sql"))
                .bind(bounds.0)
                .bind(bounds.1)
                .execute(&mut *db)
                .await?;
        }
        "20260327120000" => {
            let mut ids:Vec<i64>=sqlx::query_scalar("UPDATE lti_registrations r SET workflow_state='inactive' FROM lti_registration_account_bindings b
            WHERE b.registration_id=r.id AND b.account_id=r.account_id AND b.workflow_state='off' AND r.workflow_state='active' AND r.id BETWEEN $1 AND $2 RETURNING r.id").bind(bounds.0).bind(bounds.1).fetch_all(&mut *db).await?;
            ids.sort_unstable();
            let report = ids.iter().map(|id| format!("{id}\n")).collect::<String>();
            crate::audit::write(
                db,
                "DataFixup::Lti::SetRegistrationInactiveForOffBindings",
                &report,
                local,
                receiver,
            )
            .await?;
        }
        "20260401000210" => {
            query(include_str!("../sql/conversation_files.sql"))
                .bind(bounds.0)
                .bind(bounds.1)
                .execute(&mut *db)
                .await?;
        }
        _ => {}
    }
    Ok(())
}
