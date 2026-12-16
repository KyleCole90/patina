//! Account-level tag categories, tags, and user associations.
use super::super::super::ops_w12_outcomes::val_errors_json;
use super::{GqlRequest, Outcome, Sel, Value, helpers, objects, settings};
use crate::api::{Fallback, raised::db_err};
use crate::routes::accounts::Perm;
use canvas_db::graphql_rows::{self, tags as db};
use canvas_jobs::ruby;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

const TAG: &str = "InstitutionalTag";
const CATEGORY: &str = "InstitutionalTagCategory";
const ASSOCIATION: &str = "InstitutionalTagAssociation";

pub(super) fn arguments(
    name: &str,
) -> Option<(&'static str, &'static [(&'static str, &'static str)])> {
    let fields: (&str, &[(&str, &str)]) = match name {
        "createInstitutionalTagCategory" => (
            "CreateInstitutionalTagCategoryInput!",
            &[("name", "String!"), ("description", "String")],
        ),
        "updateInstitutionalTagCategory" => (
            "UpdateInstitutionalTagCategoryInput!",
            &[("id", "ID!"), ("name", "String"), ("description", "String")],
        ),
        "createInstitutionalTag" => (
            "CreateInstitutionalTagInput!",
            &[
                ("categoryId", "ID!"),
                ("name", "String!"),
                ("description", "String!"),
            ],
        ),
        "updateInstitutionalTag" => (
            "UpdateInstitutionalTagInput!",
            &[
                ("id", "ID!"),
                ("categoryId", "ID"),
                ("name", "String"),
                ("description", "String"),
            ],
        ),
        "updateInstitutionalTagCategoryArchivedState" => (
            "UpdateInstitutionalTagCategoryArchivedStateInput!",
            &[("id", "ID!"), ("archived", "Boolean!")],
        ),
        "updateInstitutionalTagArchivedState" => (
            "UpdateInstitutionalTagArchivedStateInput!",
            &[("id", "ID!"), ("archived", "Boolean!")],
        ),
        "applyInstitutionalTag" => (
            "ApplyInstitutionalTagInput!",
            &[("tagId", "ID!"), ("userId", "ID!")],
        ),
        "removeInstitutionalTag" => (
            "RemoveInstitutionalTagInput!",
            &[("tagId", "ID!"), ("userId", "ID!")],
        ),
        _ => return None,
    };
    Some(fields)
}

pub(super) fn supported(field: &Sel) -> bool {
    field.sub
        && field.children.iter().all(|c| match c.name.as_str() {
            "tag" if field.name == "institutionalTagAssociation" => supported(c),
            "user" if field.name == "institutionalTagAssociation" => {
                c.sub
                    && c.children.iter().all(|f| {
                        f.args.is_empty()
                            && !f.sub
                            && matches!(
                                f.name.as_str(),
                                "_id" | "id" | "name" | "__typename" | "shortName" | "pronouns"
                            )
                    })
            }
            _ if field.name == "institutionalTagAssociation" => {
                !c.sub
                    && c.args.is_empty()
                    && matches!(
                        c.name.as_str(),
                        "_id" | "id" | "createdAt" | "updatedAt" | "__typename"
                    )
            }
            _ => super::supported(
                if field.name == "institutionalTagCategory" {
                    CATEGORY
                } else {
                    TAG
                },
                c,
            ),
        })
}

async fn data(req: &GqlRequest, id: i64, category: bool) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = graphql_rows::institutional_tag(pool, id, category)
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    let parent = row.category_id;
    let mut value = objects::tag(row, if category { CATEGORY } else { TAG });
    if let Some(key) = parent
        && let Some(row) = graphql_rows::institutional_tag(pool, key, true)
            .await
            .map_err(db_err)?
    {
        value["category"] = objects::tag(row, CATEGORY);
    }
    Ok(value)
}

async fn limit(req: &GqlRequest, prefix: Option<&str>, key: &str) -> i64 {
    let app = &req.call.ctx.app;
    let settings = crate::dynamic_settings::find(prefix);
    let settings = if prefix.is_some() {
        settings
    } else {
        settings.tree("private")
    };
    settings
        .get_failsafe(Some(app.db.default_pool()), app.test_mode, key)
        .await
        .map_or(50, |value| value.trim().parse().unwrap_or(0))
}

async fn persist(req: &GqlRequest, row: &db::Tag, archive: bool) -> Result<i64, Fallback> {
    let app = &req.call.ctx.app;
    let pool = app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let root = req.call.ctx.domain_root_account.id;
    let category = row.category_id.is_none();
    let queue_shard = if archive && crate::dynamic_settings::rails_env(app.test_mode) == "production" {
        Some(canvas_db::default_shard_id(pool).await.map_err(db_err)?)
    } else {
        None
    };
    let mut tx = pool.begin().await.map_err(db_err)?;
    let id = db::save(&mut tx, root, row, now).await.map_err(db_err)?;
    if archive {
        if let Some(shard) = queue_shard {
            let (class, method) = if category {
                (CATEGORY, "cascade_archive_tags")
            } else {
                (TAG, "cascade_archive_associations")
            };
            let global = crate::routes::gradebook::global_id(shard, id);
            let job = ruby::RubyJob::PerformableMethod(ruby::PerformableMethod::on_record(
                class, id, method,
            ));
            let opts = ruby::RubyOptions {
                priority: canvas_jobs::queue::priority::LOW,
                singleton: Some(format!("{class}#{method}_{global}")),
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            ruby::enqueue(&mut tx, &job, &opts, now)
                .await
                .map_err(db_err)?;
        } else {
            db::cascade(&mut tx, category, id, now)
                .await
                .map_err(db_err)?;
        }
    }
    tx.commit().await.map_err(db_err)?;
    Ok(id)
}

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let me = UserId(req.user_id);
    let create = field.name.starts_with("create");
    let category = field.name.contains("TagCategory");
    let membership = matches!(
        field.name.as_str(),
        "applyInstitutionalTag" | "removeInstitutionalTag"
    );
    let archive = input["archived"].as_bool();
    let fail = |message: &str| Err(settings::failure(req, field, message));
    let prepare = |key: &str, kind: &str| -> Result<Option<i64>, Outcome> {
        let Some(value) = input.get(key) else {
            return Ok(None);
        };
        if value.is_null() {
            return Ok(Some(crate::api::find::NO_ROW));
        }
        helpers::prepared_find_id(req, &helpers::id_text(value), kind, &field.key).map(Some)
    };
    let key = prepare(
        if membership { "tagId" } else { "id" },
        if category { CATEGORY } else { TAG },
    )?;
    let category_id = prepare("categoryId", CATEGORY)?;
    let user = prepare("userId", "User")?;
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![me],
            ..Default::default()
        },
    )
    .await
    .map_err(Err)?;
    if !perm
        .feature_enabled_account(root, "institutional_tags")
        .await
        .map_err(Err)?
    {
        return fail("feature flag is disabled");
    }
    let right = if create {
        "manage_institutional_tags_create"
    } else {
        "manage_institutional_tags_edit"
    };
    if !perm
        .ask(|p| p.grants(p.account(AccountId(root)), Some(me), right))
        .await
        .map_err(Err)?
    {
        return fail("not authorized");
    }
    let mut row = if let Some(key) = key {
        let Some(old) = db::find(pool, root, category, key)
            .await
            .map_err(|e| Err(db_err(e)))?
            .filter(|r| archive.is_some() || r.workflow_state == "active")
        else {
            return fail("not found");
        };
        old
    } else {
        db::Tag {
            id: 0,
            category_id: None,
            name: String::new(),
            description: None,
            stuck_sis_fields: None,
            workflow_state: "active".into(),
        }
    };
    if let Some(uid) = user {
        if !canvas_db::accounts_ext_rows::user_associated_with_account(pool, root, uid)
            .await
            .map_err(|e| Err(db_err(e)))?
        {
            return fail("not found");
        }
        let Some(profile) = canvas_db::users::profile(pool, uid)
            .await
            .map_err(|e| Err(db_err(e)))?
        else {
            return fail("not found");
        };
        let remove = field.name == "removeInstitutionalTag";
        let Some(assoc) = db::membership(
            pool,
            root,
            row.id,
            uid,
            remove,
            req.call.ctx.clock.now_naive(),
        )
        .await
        .map_err(|e| Err(db_err(e)))?
        else {
            return fail("not found");
        };
        payload["institutionalTagAssociation"] = json!({"__typename":ASSOCIATION,"id":helpers::encode_relay_id(ASSOCIATION,assoc.id),
            "_id":assoc.id.to_string(),"createdAt":helpers::iso8601(assoc.created_at),"updatedAt":helpers::iso8601(assoc.updated_at),
            "tag":data(req,row.id,false).await.map_err(Err)?,"user":{"__typename":"User","_id":uid.to_string(),
            "id":helpers::encode_relay_id("User",uid),"name":profile.name,"shortName":profile.short_name(),"pronouns":profile.pronouns}});
        return Ok(());
    }
    let mut dirty = create;
    if let Some(cid) = category_id {
        if !db::find(pool, root, true, cid)
            .await
            .map_err(|e| Err(db_err(e)))?
            .is_some_and(|c| c.workflow_state == "active")
        {
            return fail("not found");
        }
        dirty |= row.category_id != Some(cid);
        row.category_id = Some(cid);
    }
    let transition = archive.is_some_and(|archived| archived != (row.workflow_state == "deleted"));
    if let Some(archived) = archive {
        row.workflow_state = if archived { "deleted" } else { "active" }.into();
    }
    let activating = create || (transition && archive == Some(false));
    let count = if activating {
        db::count(pool, root, row.category_id)
            .await
            .map_err(|e| Err(db_err(e)))?
    } else {
        0
    };
    if create
        && !category
        && count >= limit(req, Some("institutional_tags"), "max_tags_per_category").await
    {
        return fail("category has reached the maximum number of tags");
    }

    let mut sticky: std::collections::BTreeSet<_> = row
        .stuck_sis_fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|k| !k.is_empty())
        .collect();
    if let Some(name) = input.get("name") {
        let name = crate::user_content::sanitize(name.as_str().unwrap_or("")).map_err(Err)?;
        if row.name != name {
            sticky.insert("name");
            row.name = name;
            dirty = true;
        }
    }
    if let Some(description) = input.get("description") {
        let description = description
            .as_str()
            .map(crate::user_content::sanitize)
            .transpose()
            .map_err(Err)?;
        if row.description != description {
            sticky.insert("description");
            row.description = description;
            dirty = true;
        }
    }
    if !sticky.is_empty() {
        row.stuck_sis_fields = Some(sticky.into_iter().collect::<Vec<_>>().join(","));
    }
    let mut errors = Vec::new();
    for (name, text, max, required) in [
        ("name", row.name.as_str(), 255, true),
        (
            "description",
            row.description.as_deref().unwrap_or(""),
            if category { 65535 } else { 500 },
            !category,
        ),
    ] {
        let attr = archive.is_none().then_some(name);
        if required && text.trim().is_empty() {
            errors.push((attr, "can't be blank".to_owned()));
        }
        if text.chars().count() > max {
            errors.push((attr, format!("is too long (maximum is {max} characters)")));
        }
    }
    // Category creation sets account_id, then RootAccountResolver fills in
    // root_account_id in before_save. The unique index catches a collision
    // after validation. New tags receive root_account_id before validation.
    if !(category && create) && db::duplicate(pool, root, &row)
        .await
        .map_err(|e| Err(db_err(e)))?
    {
        errors.push((
            archive.is_none().then_some("name"),
            "has already been taken".into(),
        ));
    }
    if activating {
        let key = if category {
            "institutional_tag_categories_per_account_limit"
        } else {
            "institutional_tags_per_category_limit"
        };
        let max = limit(req, None, key).await;
        if count >= max {
            let locale =
                crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
                    .await
                    .map_err(Err)?;
            let msg = if category {
                "An account cannot have more than %{limit} tag categories"
            } else {
                "A category cannot have more than %{limit} tags"
            };
            errors.push((
                None,
                crate::i18n::t_inferred(&locale, msg, &[("limit", &max.to_string())]),
            ));
        }
    }
    if !errors.is_empty() {
        payload["errors"] = val_errors_json(&errors);
        return Ok(());
    }
    let id = if dirty || transition {
        persist(req, &row, transition && archive == Some(true))
            .await
            .map_err(Err)?
    } else {
        row.id
    };
    payload[if category {
        "institutionalTagCategory"
    } else {
        "institutionalTag"
    }] = data(req, id, category).await.map_err(Err)?;
    Ok(())
}
