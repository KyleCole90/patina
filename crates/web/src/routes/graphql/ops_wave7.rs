//! Wave 7 GraphQL operations owned by the graphql worker.
//!
//! 1. `UpdateUserDiscussionsSplitscreenView`
//! 2. `UpdateDiscussionTopicParticipant`

use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::dashboard_rows as ddb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, encode_relay_id};
use super::ops_discussions::{PREFERRED_LANGUAGES, resolve_topic_context};
use super::{GqlRequest, Outcome, flag_env};

const DOC_SPLITSCREEN_PLAIN: &str = r#"
  mutation UpdateUserDiscussionsSplitscreenView($discussionsSplitscreenView: Boolean!) {
    __typename
    updateUserDiscussionsSplitscreenView(
      input: {discussionsSplitscreenView: $discussionsSplitscreenView}
    ) {
      user {
        discussionsSplitscreenView
      }
    }
  }
"#;

const DOC_SPLITSCREEN_APOLLO: &str = r#"
  mutation UpdateUserDiscussionsSplitscreenView($discussionsSplitscreenView: Boolean!) {
    __typename
    updateUserDiscussionsSplitscreenView(
      input: {discussionsSplitscreenView: $discussionsSplitscreenView}
    ) {
      user {
        discussionsSplitscreenView
        __typename
      }
      __typename
    }
  }
"#;

const DOC_TOPIC_PARTICIPANT_PLAIN: &str = r#"
  mutation UpdateDiscussionTopicParticipant(
    $discussionTopicId: ID!
    $sortOrder: DiscussionSortOrderType
    $expanded: Boolean
    $summaryEnabled: Boolean
    $preferredLanguage: PreferredLanguageType
  ) {
    updateDiscussionTopicParticipant(
      input: {discussionTopicId: $discussionTopicId, sortOrder: $sortOrder, expanded: $expanded, summaryEnabled: $summaryEnabled, preferredLanguage: $preferredLanguage}
    ) {
      discussionTopic {
        id
        participant {
          id
          sortOrder
          expanded
          summaryEnabled
          preferredLanguage
        }
      }
    }
  }
"#;

const DOC_TOPIC_PARTICIPANT_APOLLO: &str = r#"
  mutation UpdateDiscussionTopicParticipant(
    $discussionTopicId: ID!
    $sortOrder: DiscussionSortOrderType
    $expanded: Boolean
    $summaryEnabled: Boolean
    $preferredLanguage: PreferredLanguageType
  ) {
    updateDiscussionTopicParticipant(
      input: {discussionTopicId: $discussionTopicId, sortOrder: $sortOrder, expanded: $expanded, summaryEnabled: $summaryEnabled, preferredLanguage: $preferredLanguage}
    ) {
      discussionTopic {
        id
        participant {
          id
          sortOrder
          expanded
          summaryEnabled
          preferredLanguage
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

struct Hashes {
    splitscreen_plain: String,
    splitscreen_apollo: String,
    topic_participant_plain: String,
    topic_participant_apollo: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        splitscreen_plain: doc_hash(DOC_SPLITSCREEN_PLAIN),
        splitscreen_apollo: doc_hash(DOC_SPLITSCREEN_APOLLO),
        topic_participant_plain: doc_hash(DOC_TOPIC_PARTICIPANT_PLAIN),
        topic_participant_apollo: doc_hash(DOC_TOPIC_PARTICIPANT_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "UpdateUserDiscussionsSplitscreenView" => {
            let apollo = if dh == h.splitscreen_plain {
                false
            } else if dh == h.splitscreen_apollo {
                true
            } else {
                return None;
            };
            Some(update_splitscreen(req, apollo).await)
        }
        "UpdateDiscussionTopicParticipant" => {
            let apollo = if dh == h.topic_participant_plain {
                false
            } else if dh == h.topic_participant_apollo {
                true
            } else {
                return None;
            };
            Some(update_topic_participant(req, apollo).await)
        }
        _ => None,
    }
}

fn typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

/// `Mutations::UpdateUserDiscussionsSplitscreenView`: sets
/// `preferences[:discussions_splitscreen_view]` and `save!`s the user.
async fn update_splitscreen(req: &GqlRequest, apollo: bool) -> Outcome {
    let Some(Value::Bool(on)) = req.variables.get("discussionsSplitscreenView") else {
        return Err(Fallback("graphql: splitscreen non-boolean variable"));
    };
    let on = *on;
    let pool = req.call.ctx.app.db.default_pool();
    let row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .ok_or(Fallback("graphql: user not found"))?;
    let mut pairs: Vec<(YVal, YVal)> = match row.preferences.as_deref() {
        Some(s) if !s.trim().is_empty() => match yaml::decode(s) {
            Ok(YVal::Hash(h)) => h,
            _ => return Err(Fallback("graphql: unparseable prefs yaml")),
        },
        _ => Vec::new(),
    };
    let key = "discussions_splitscreen_view";
    if pairs.iter().any(|(k, _)| matches!(k, YVal::Str(s) if s == key)) {
        return Err(Fallback("graphql: splitscreen string pref key"));
    }
    let new_val = YVal::Bool(on);
    let pos = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) if s == key));
    let changed = match pos {
        Some(i) if pairs[i].1 == new_val => false,
        Some(i) => {
            pairs[i].1 = new_val;
            true
        }
        None => {
            pairs.push((YVal::Symbol(key.into()), new_val));
            true
        }
    };
    if changed || row.preferences.is_none() {
        let dumped = yaml::encode(&YVal::Hash(pairs));
        let now = req.call.ctx.clock.now_naive();
        ddb::update_user_preferences(pool, req.user_id, &dumped, now)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
    }

    let mut user = Map::new();
    user.insert("discussionsSplitscreenView".into(), Value::Bool(on));
    typename(&mut user, apollo, "User");
    let mut payload = Map::new();
    payload.insert("user".into(), Value::Object(user));
    typename(&mut payload, apollo, "UpdateUserDiscussionsSplitscreenViewPayload");
    let mut data = Map::new();
    data.insert("__typename".into(), Value::String("Mutation".into()));
    data.insert(
        "updateUserDiscussionsSplitscreenView".into(),
        Value::Object(payload),
    );
    Ok(req.call.json(data_response(data)))
}

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: db error")
}

/// `Mutations::UpdateDiscussionTopicParticipant`: requires `:read` on the
/// topic, then `update_or_create_participant` with the given input keys.
async fn update_topic_participant(req: &GqlRequest, apollo: bool) -> Outcome {
    let vars = &req.variables;
    let topic_id = match vars.get("discussionTopicId") {
        Some(Value::String(s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<i64>().map_err(|_| Fallback("graphql: topic participant id"))?
        }
        _ => return Err(Fallback("graphql: topic participant non-legacy id")),
    };
    let sort_order = match vars.get("sortOrder") {
        None => None,
        Some(Value::String(s)) if s == "asc" || s == "desc" => Some(s.as_str()),
        Some(_) => return Err(Fallback("graphql: topic participant sortOrder")),
    };
    let expanded = match vars.get("expanded") {
        None => None,
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(Value::Null) => Some(None),
        Some(_) => return Err(Fallback("graphql: topic participant expanded")),
    };
    let summary_enabled = match vars.get("summaryEnabled") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(Fallback("graphql: topic participant summaryEnabled")),
    };
    let preferred_language = match vars.get("preferredLanguage") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(g)) => match PREFERRED_LANGUAGES.iter().find(|(_, e)| e == g) {
            Some((code, _)) => Some(Some(*code)),
            None => return Err(Fallback("graphql: topic participant preferredLanguage")),
        },
        Some(_) => return Err(Fallback("graphql: topic participant preferredLanguage")),
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return Err(Fallback("graphql: topic participant topic not found"));
    };
    if topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: topic participant deleted topic"));
    }
    let ctx = resolve_topic_context(pool, &topic).await?;
    let mut topic_ids = vec![topic.id];
    topic_ids.extend(topic.root_topic_id);
    let root_assignment = match topic.root_topic_id {
        Some(rt) => gdisc::find_topic(pool, rt).await.map_err(db_err)?.and_then(|t| t.assignment_id),
        None => None,
    };
    let assignments: Vec<i64> = topic.assignment_id.or(root_assignment).into_iter().collect();
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: ctx.course.iter().map(|c| CourseId(c.id)).collect(),
        groups: ctx.group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(ctx.root_account_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    let cw = CourseworkScope {
        discussion_topics: topic_ids,
        assignments,
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|t| p.grants(t, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        // GraphQL::ExecutionError locations depend on the sent text
        return Err(Fallback("graphql: topic participant insufficient permission"));
    }
    let Some(mut part) = gdisc::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(db_err)?
    else {
        return Err(Fallback("graphql: topic participant create"));
    };

    let mut changed = false;
    if let Some(e) = expanded {
        changed |= part.expanded != e;
        part.expanded = e;
    }
    if let Some(l) = preferred_language {
        changed |= part.preferred_language.as_deref() != l;
        part.preferred_language = l.map(str::to_string);
    }
    if let Some(s) = sort_order {
        changed |= part.sort_order != s;
        part.sort_order = s.to_string();
    }
    if let Some(s) = summary_enabled {
        changed |= part.summary_enabled != s;
        part.summary_enabled = s;
    }
    if changed {
        gw7::update_topic_participant_prefs(
            pool,
            part.id,
            part.expanded,
            part.preferred_language.as_deref(),
            &part.sort_order,
            part.summary_enabled,
            now,
        )
        .await
        .map_err(db_err)?;
    }

    // `sort_order_for_user` / `expanded_for_user`
    let eff_sort = if topic.sort_order_locked || part.sort_order == "inherit" {
        topic.sort_order.clone()
    } else {
        part.sort_order.clone()
    };
    let eff_expanded = if topic.expanded_locked {
        topic.expanded
    } else {
        part.expanded.unwrap_or(topic.expanded)
    };
    let lang = part
        .preferred_language
        .as_deref()
        .and_then(|c| PREFERRED_LANGUAGES.iter().find(|(code, _)| *code == c))
        .map_or(Value::Null, |(_, g)| Value::String((*g).to_string()));

    let mut pm = Map::new();
    pm.insert("id".into(), Value::String(encode_relay_id("DiscussionParticipant", part.id)));
    pm.insert("sortOrder".into(), Value::String(eff_sort));
    pm.insert("expanded".into(), Value::Bool(eff_expanded));
    pm.insert("summaryEnabled".into(), Value::Bool(part.summary_enabled));
    pm.insert("preferredLanguage".into(), lang);
    typename(&mut pm, apollo, "DiscussionParticipant");
    let mut tm = Map::new();
    tm.insert("id".into(), Value::String(encode_relay_id("Discussion", topic.id)));
    tm.insert("participant".into(), Value::Object(pm));
    typename(&mut tm, apollo, "Discussion");
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(tm));
    typename(&mut payload, apollo, "UpdateDiscussionTopicParticipantPayload");
    let mut data = Map::new();
    data.insert("updateDiscussionTopicParticipant".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}
