//! Account Admin Tools reads mutation history from the auditors DynamoDB table.
use super::{GqlRequest, Op, Sel, Value, helpers, settings};
use crate::api::{Fallback, raised::db_err};
use crate::dynamodb::{self, Client, Rb};
use crate::routes::accounts::Perm;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canvas_core::id::GlobalId;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::Months;
use serde_json::{Map, json};
use std::collections::HashSet;

pub(super) fn supported(root: &Sel) -> bool {
    let mut keys = HashSet::new();
    root.args.is_empty()
        && root.sub
        && root.children.iter().all(|field| {
            if !keys.insert(&field.key) {
                return false;
            }
            if field.name == "__typename" {
                return !field.sub && field.args.is_empty();
            }
            let mut names = HashSet::new();
            field.name == "mutationLogs"
                && field.sub
                && field.args.iter().all(|(key, _)| {
                    names.insert(key.as_str())
                        && matches!(
                            key.as_str(),
                            "assetString"
                                | "after"
                                | "first"
                                | "last"
                                | "before"
                                | "startTime"
                                | "endTime"
                        )
                })
                && names.contains("assetString")
                && fields(field)
        })
}

fn fields(field: &Sel) -> bool {
    field.children.iter().all(|c| {
        if !c.args.is_empty() {
            return false;
        }
        if c.scope == "User" {
            return !c.sub
                && matches!(
                    c.name.as_str(),
                    "id" | "_id" | "__typename" | "name" | "shortName" | "pronouns"
                );
        }
        if matches!(
            c.name.as_str(),
            "user" | "realUser" | "edges" | "node" | "nodes" | "pageInfo"
        ) {
            c.sub && fields(c)
        } else {
            !c.sub
        }
    })
}

async fn user(req: &GqlRequest, shard: i64, id: &Value) -> Result<Value, Fallback> {
    let Some(id) = id.as_str().and_then(GlobalId::parse) else {
        return Ok(Value::Null);
    };
    let local = if id.shard() == shard {
        id.local()
    } else {
        id.0
    };
    let Some(row) = canvas_db::users::profile(req.call.ctx.app.db.default_pool(), local)
        .await
        .map_err(db_err)?
    else {
        return Ok(Value::Null);
    };
    Ok(
        json!({"__typename":"User","id":helpers::encode_relay_id("User",local),"_id":local.to_string(),
        "name":row.name,"shortName":row.short_name(),"pronouns":row.pronouns}),
    )
}

// GraphQL's JSON scalar exposes DynamoDB decimals as JSON numbers.
// Preserve string attributes, including strings that look like numbers.
fn log_params(value: &Rb) -> Value {
    match value {
        Rb::Dec(n) => json!(n.parse::<f64>().ok()),
        Rb::List(items) => Value::Array(items.iter().map(log_params).collect()),
        Rb::Map(items) => Value::Object(
            items
                .iter()
                .map(|(k, v)| (k.clone(), log_params(v)))
                .collect(),
        ),
        other => other.to_json(),
    }
}

async fn page(req: &GqlRequest, shard: i64, result: Value) -> Result<Value, Fallback> {
    let mut edges = Vec::new();
    let mut nodes = Vec::new();
    for raw in result["Items"].as_array().into_iter().flatten() {
        let item = Rb::from_attr(&json!({"M":raw})).to_json();
        let partition = item["object_id"].as_str().unwrap_or_default();
        let asset = partition
            .split_once('-')
            .map_or(partition, |(_, suffix)| suffix);
        let id = item["mutation_id"].as_str().unwrap_or_default();
        let node = json!({"__typename":"MutationLog","assetString":asset,"mutationId":id,"mutationName":item["mutation_name"],
            "timestamp":helpers::date_time_input(item.get("timestamp")).map(helpers::iso8601),
            "user":user(req,shard,&item["current_user_id"]).await?,
            "realUser":user(req,shard,&item["real_current_user_id"]).await?,
            "params":log_params(&Rb::from_attr(&raw["params"]))});
        edges.push(
            json!({"__typename":"MutationLogEdge","cursor":URL_SAFE_NO_PAD.encode(id),"node":node}),
        );
        nodes.push(node);
    }
    let info = json!({"__typename":"PageInfo","hasNextPage":!result["LastEvaluatedKey"].is_null(),"hasPreviousPage":false,
        "startCursor":edges.first().map(|e|&e["cursor"]),"endCursor":edges.last().map(|e|&e["cursor"])});
    Ok(json!({"__typename":"MutationLogConnection","edges":edges,"nodes":nodes,"pageInfo":info}))
}

async fn store(
    req: &GqlRequest,
    cfg: &yaml_rust2::Yaml,
) -> Result<(Client, String, i64), Fallback> {
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let region = cfg["region"].as_str().unwrap_or_default();
    let prefix = cfg["table_prefix"].as_str().unwrap_or_default();
    let creds = dynamodb::credentials(
        "auditors_creds",
        cfg["vault_credential_path"].as_str(),
        ctx.app.test_mode,
    )?;
    let endpoint = cfg["endpoint"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://dynamodb.{region}.amazonaws.com"));
    let client = Client {
        region: region.into(),
        endpoint,
        creds,
    };
    let table = canvas_db::settings::get(pool, "graphql_mutations_ddb_table_name")
        .await
        .map_err(db_err)?
        .unwrap_or_else(|| "graphql_mutations".into());
    let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;

    Ok((client, format!("{prefix}-{table}"), shard))
}

fn audit_param(v: &Value) -> Rb {
    match v {
        Value::Object(obj) => Rb::Map(
            obj.iter()
                .map(|(k, v)| {
                    let key = crate::inflector::underscore(k);
                    let param = if crate::api::error_report::FILTERED
                        .iter()
                        .any(|p| key.contains(*p))
                    {
                        Rb::Str("[FILTERED]".to_string())
                    } else {
                        audit_param(v)
                    };
                    (key, param)
                })
                .collect(),
        ),
        Value::Array(a) => Rb::List(a.iter().map(audit_param).collect()),
        Value::String(s) => Rb::Str(s.chars().take(256).collect()),
        _ => Rb::from_param(&crate::api::params::Param::from_json(v.clone())),
    }
}

/// AuditLogFieldExtension runs for each returned record, even when the
/// document selects only the errors field.
pub(super) async fn log(
    req: &GqlRequest,
    mutation: &str,
    params: &Value,
    entries: &[(i64, String)],
) -> Result<(), Fallback> {
    let Some(config) = crate::routes::auth::otp_mail::config_file("dynamodb") else {
        return Ok(());
    };
    let cfg = &config["auditors"];
    if cfg["region"].as_str().is_none() || cfg["table_prefix"].as_str().is_none() {
        return Ok(());
    }
    let (client, table, shard) = store(req, cfg).await?;
    let global = |id| crate::routes::gradebook::global_id(shard, id);
    let ctx = &req.call.ctx;
    let now = ctx.clock.now();
    let stamp = now.timestamp() as f64 + now.timestamp_subsec_nanos() as f64 / 1_000_000_000.0;
    let zone = crate::time_parse::request_zone(ctx).await?;
    let expires = zone
        .local_to_utc(zone.utc_to_local(now.naive_utc()) + chrono::Days::new(90))
        .and_utc()
        .timestamp();
    let real = ctx
        .login
        .as_ref()
        .and_then(|l| l.real.as_ref())
        .map_or(Rb::Nil, |r| Rb::Str(global(r.user.id).to_string()));
    let args = audit_param(params).to_attr();
    for (sequence, (root, asset)) in entries.iter().enumerate() {
        let body = json!({"TableName":table,"ReturnConsumedCapacity":"TOTAL","Item":{
            "object_id":{"S":format!("{}-{asset}",global(*root))},
            "mutation_id":{"S":format!("{stamp:?}-{}-#{}",ctx.request_id(),sequence+1)},
            "timestamp":{"S":helpers::iso8601(now.naive_utc())},
            "expires":{"N":expires.to_string()},
            "mutation_name":{"S":mutation},
            "current_user_id":{"S":global(req.user_id).to_string()},
            "real_current_user_id":real.to_attr(),
            "params":args
        }});
        if let Err((class, message)) = client.request("PutItem", &body, now).await? {
            tracing::error!(class, message, "Couldn't log mutation");
        }
    }
    Ok(())
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    root: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let Some(config) = crate::routes::auth::otp_mail::config_file("dynamodb") else {
        return Ok(Value::Null);
    };
    let cfg = &config["auditors"];
    if cfg.is_badvalue() || cfg.is_null() {
        return Ok(Value::Null);
    }
    let ctx = &req.call.ctx;
    for (key, label) in [("table_prefix", "table prefix"), ("region", "region")] {
        if cfg[key].as_str().is_none_or(|v| v.trim().is_empty()) {
            return Err(Fallback::raised(
                "Canvas::DynamoDB::DatabaseBuilder::InvalidConfig",
                format!("No {label} specified for: :auditors"),
            ));
        }
    }
    let account = ctx.domain_root_account.id;
    let me = UserId(req.user_id);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![me],
            ..Default::default()
        },
    )
    .await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account)),
                req.viewer_id().map(UserId),
                "manage_account_settings",
            )
        })
        .await?;
    let mut out = Map::new();
    for field in &root.children {
        if field.name == "__typename" {
            out.insert(field.key.clone(), json!("AuditLogs"));
            continue;
        }
        out.insert(field.key.clone(), Value::Null);
        if !allowed {
            continue;
        }
        let (client, table, shard) = store(req, cfg).await?;
        let args: Map<_, _> = field
            .args
            .iter()
            .filter_map(|(key, val)| {
                let v = super::argument(req, op, val)?;
                Some((key.clone(), v))
            })
            .collect();
        let args = Value::Object(args);
        let global = crate::routes::gradebook::global_id(shard, account);
        let partition = format!(
            "{}-{}",
            global,
            args["assetString"].as_str().unwrap_or_default()
        );
        let zone = crate::time_parse::request_zone(ctx).await?;
        let now = ctx.clock.now();
        let local = zone.utc_to_local(now.naive_utc());
        let stamp = |key: &str, default| {
            helpers::date_time_input(args.get(key))
                .unwrap_or_else(|| zone.local_to_utc(default))
                .and_utc()
                .timestamp()
                .to_string()
        };
        let start = stamp("startTime", local - Months::new(12));
        let end = stamp("endTime", local + Months::new(12));
        let mut query = json!({"TableName":table,
            "KeyConditionExpression":"object_id = :id AND mutation_id BETWEEN :start_time AND :end_time",
            "ExpressionAttributeValues":{":id":{"S":partition},":start_time":{"S":start},":end_time":{"S":end}},
            "ScanIndexForward":false});
        // DynamoQuery caches its first result. hasNextPage can trigger a
        // query before nodes apply the cursor and limit.
        let after = args["after"].as_str().filter(|s| !s.is_empty());
        let cursor = after.map(|s| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok());
        let mut sliced = None;
        let mut failed = Vec::new();
        for child in &field.children {
            let info = child.name == "pageInfo";
            let selections = if info {
                child.children.as_slice()
            } else {
                std::slice::from_ref(child)
            };
            for key in selections {
                match key.name.as_str() {
                    "hasNextPage" => {
                        sliced.get_or_insert(false);
                    }
                    "nodes" | "edges" | "startCursor" | "endCursor" => {
                        if let (Some(raw), Some(None)) = (after, &cursor) {
                            let mut path = vec![&root.key, &field.key, &child.key];
                            if info {
                                path.push(&key.key);
                            }
                            errors.push(json!({
                                "message":format!("Invalid input: {}", crate::api::raised::ruby_inspect_str(raw)),
                                "locations":[{"line":key.pos.line,"column":key.pos.column}],
                                "path":path
                            }));
                            failed.push((child, key));
                        } else {
                            sliced.get_or_insert(true);
                        }
                    }
                    _ => {}
                }
            }
        }
        if sliced == Some(true) {
            let max = helpers::DEFAULT_MAX_PAGE_SIZE as i64;
            if let Some(limit) = args["first"].as_i64().or_else(|| {
                args["last"]
                    .is_null()
                    .then_some(helpers::DEFAULT_PAGE_SIZE as i64)
            }) {
                query["Limit"] = json!(limit.clamp(0, max));
            }
            if let Some(Some(bytes)) = cursor {
                query["ExclusiveStartKey"] = json!({"object_id":{"S":partition},
                    "mutation_id":{"S":String::from_utf8_lossy(&bytes)}});
            }
        }
        let response = if sliced.is_some() {
            client.call("Query", &query, now).await?
        } else {
            Value::Null
        };
        let mut data = settings::select(field, &page(req, shard, response).await?);
        for (child, key) in failed {
            if child.name == "pageInfo" {
                data[&child.key][&key.key] = Value::Null;
            } else {
                data[&child.key] = Value::Null;
            }
        }
        out.insert(field.key.clone(), data);
    }
    Ok(Value::Object(out))
}
