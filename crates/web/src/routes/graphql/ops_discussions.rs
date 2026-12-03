//! Wave 5 GraphQL operations owned by the graphql-discussions worker:
//! 1. `GetDiscussionQuery` (350 cp4 reqs — plain & Apollo, with & without `pinnedEntries`)
//! 2. `GetDiscussionTopicForEdit` (120 cp4 reqs — plain & Apollo)
//! 3. `GetDiscussionSubentriesQuery` (33 cp4 reqs — plain & Apollo)
//! 4. `GetDiscussionEntryAllRootEntriesQuery` (28 cp4 reqs — plain & Apollo)

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use chrono::{DateTime, NaiveDateTime};
use serde_json::{Map, Value, json};

use canvas_db::graphql_discussions as ddb;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope, GroupContext, TopicContext};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::locked_for::{ContextModuleLock, LockInfo, datetime_string_event};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_relay_id, iso8601_utc, opt_iso8601_utc,
    paginate_connection, var_bool, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};

// ============================================================================
// Verified canonical SHA-256 document hashes (normalized via `doc::doc_hash`,
// generated from Canvas UI `graphql-tag` + Apollo `addTypenameToDocument`).
// ============================================================================

const HASH_GET_DISCUSSION_PLAIN: &str =
    "cbf8f9b8b9da72f9e799437fdd9e157f8bfa5887032ef34a1991581b6203787c";
const HASH_GET_DISCUSSION_APOLLO: &str =
    "c15b3e9db6b4caadc82410379b16964989bc57613fe1386b8e73bafe87d374dd";
const HASH_GET_DISCUSSION_PIN_PLAIN: &str =
    "41a0d58d985e88c988d77a68d37b54cb166ccaaf5d4d6797cfaa98fd25179803";
const HASH_GET_DISCUSSION_PIN_APOLLO: &str =
    "7b5094b4e396e2f1a5a944733fba7d6ded0194032269242fb38914ddc1922345";

const HASH_GET_SUBENTRIES_PLAIN: &str =
    "5db6f5d61ee926db1b879453ba81740489d4766813fc07d8438ad8b6b6388b1c";
const HASH_GET_SUBENTRIES_APOLLO: &str =
    "d0b651dcd7d8f4c90d5d656721c296b7c9246e6a3985200e151e22bec756b6f2";

const HASH_GET_ALL_ROOT_PLAIN: &str =
    "a0286f5236d0150a74c9d524b21bf5a7ab94f8196c6106bf06639daf75c4abb7";
const HASH_GET_ALL_ROOT_APOLLO: &str =
    "707cc1c886f9af6057729b926275ef4a791552c04324ac264683d3e6739e830d";

const HASH_GET_FOR_EDIT_PLAIN: &str =
    "016dbe580179b4a8306f6b02a87c8388db4926ad0d89a7870efe947285026434";
const HASH_GET_FOR_EDIT_APOLLO: &str =
    "96b3557eed0d5d4c0f0ebbff547c0496aa68fc391ea076cc53bfeb11f1d2da01";

pub(super) const PREFERRED_LANGUAGES: &[(&str, &str)] = &[
    ("ca", "CA"),
    ("zh-Hans", "ZH_HANS"),
    ("nl", "NL"),
    ("en", "EN"),
    ("fr", "FR"),
    ("de", "DE"),
    ("pt-BR", "PT_BR"),
    ("ru", "RU"),
    ("es", "ES"),
    ("sv", "SV"),
];

const PREFERRED_LANGUAGES_DESC: &[(&str, &str, &str)] = &[
    ("ca", "CA", "Catalan"),
    ("zh-Hans", "ZH_HANS", "Chinese (Simplified)"),
    ("nl", "NL", "Dutch"),
    ("en", "EN", "English"),
    ("fr", "FR", "French"),
    ("de", "DE", "German"),
    ("pt-BR", "PT_BR", "Portuguese (Brazil)"),
    ("ru", "RU", "Russian"),
    ("es", "ES", "Spanish"),
    ("sv", "SV", "Swedish"),
];

const DOC_GET_STUDENT_ENTRIES_PLAIN: &str = r#"
  query GetStudentEntriesDiscussionQuery(
    $discussionID: ID!
    $perPage: Int!
    $discussionPageAmount: Int!
    $userSearchId: String
    $cursor: String
  ) {
    legacyNode(_id: $discussionID, type: Discussion) {
      ... on Discussion {
        discussionEntriesConnection(userSearchId: $userSearchId, first: $perPage, after: $cursor) {
          nodes {
            _id
            rootEntryId
            rootEntryPageNumber(perPage: $discussionPageAmount)
          }
          pageInfo {
            endCursor
            hasNextPage
            hasPreviousPage
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_STUDENT_ENTRIES_APOLLO: &str = r#"
  query GetStudentEntriesDiscussionQuery(
    $discussionID: ID!
    $perPage: Int!
    $discussionPageAmount: Int!
    $userSearchId: String
    $cursor: String
  ) {
    legacyNode(_id: $discussionID, type: Discussion) {
      ... on Discussion {
        discussionEntriesConnection(userSearchId: $userSearchId, first: $perPage, after: $cursor) {
          nodes {
            _id
            rootEntryId
            rootEntryPageNumber(perPage: $discussionPageAmount)
            __typename
          }
          pageInfo {
            endCursor
            hasNextPage
            hasPreviousPage
            startCursor
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_GET_PREFERRED_LANG_PLAIN: &str = r#"
  query GetPreferredLanguage($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        id
        _id
        participant {
          id
          preferredLanguage
        }
      }
    }
    __type(name: "PreferredLanguageType") {
      name
      enumValues {
        name
        description
      }
    }
  }
"#;

const DOC_GET_PREFERRED_LANG_APOLLO: &str = r#"
  query GetPreferredLanguage($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        id
        _id
        participant {
          id
          preferredLanguage
          __typename
        }
        __typename
      }
      __typename
    }
    __type(name: "PreferredLanguageType") {
      name
      enumValues {
        name
        description
        __typename
      }
      __typename
    }
  }
"#;

struct Wave6ReadHashes {
    student_entries_plain: String,
    student_entries_apollo: String,
    preferred_lang_plain: String,
    preferred_lang_apollo: String,
}

fn wave6_read_hashes() -> &'static Wave6ReadHashes {
    static H: OnceLock<Wave6ReadHashes> = OnceLock::new();
    H.get_or_init(|| Wave6ReadHashes {
        student_entries_plain: doc_hash(DOC_GET_STUDENT_ENTRIES_PLAIN),
        student_entries_apollo: doc_hash(DOC_GET_STUDENT_ENTRIES_APOLLO),
        preferred_lang_plain: doc_hash(DOC_GET_PREFERRED_LANG_PLAIN),
        preferred_lang_apollo: doc_hash(DOC_GET_PREFERRED_LANG_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let op = req.op_name.as_str();
    let h = req.doc_hash.as_str();
    let w6 = wave6_read_hashes();

    if op.is_empty() || op == "GetDiscussionQuery" {
        match h {
            HASH_GET_DISCUSSION_PLAIN => {
                return Some(get_discussion_query(req, false, false).await);
            }
            HASH_GET_DISCUSSION_APOLLO => {
                return Some(get_discussion_query(req, true, false).await);
            }
            HASH_GET_DISCUSSION_PIN_PLAIN => {
                return Some(get_discussion_query(req, false, true).await);
            }
            HASH_GET_DISCUSSION_PIN_APOLLO => {
                return Some(get_discussion_query(req, true, true).await);
            }
            _ => {}
        }
    }

    if op.is_empty() || op == "GetDiscussionTopicForEdit" {
        match h {
            HASH_GET_FOR_EDIT_PLAIN => {
                return Some(get_discussion_topic_for_edit(req, false).await);
            }
            HASH_GET_FOR_EDIT_APOLLO => {
                return Some(get_discussion_topic_for_edit(req, true).await);
            }
            _ => {}
        }
    }

    if op.is_empty() || op == "GetDiscussionSubentriesQuery" {
        match h {
            HASH_GET_SUBENTRIES_PLAIN => {
                return Some(get_discussion_subentries_query(req, false).await);
            }
            HASH_GET_SUBENTRIES_APOLLO => {
                return Some(get_discussion_subentries_query(req, true).await);
            }
            _ => {}
        }
    }

    if op.is_empty() || op == "GetDiscussionEntryAllRootEntriesQuery" {
        match h {
            HASH_GET_ALL_ROOT_PLAIN => {
                return Some(get_discussion_entry_all_root_entries(req, false).await);
            }
            HASH_GET_ALL_ROOT_APOLLO => {
                return Some(get_discussion_entry_all_root_entries(req, true).await);
            }
            _ => {}
        }
    }

    if op.is_empty() || op == "GetStudentEntriesDiscussionQuery" {
        if h == w6.student_entries_plain {
            return Some(get_student_entries_discussion(req, false).await);
        }
        if h == w6.student_entries_apollo {
            return Some(get_student_entries_discussion(req, true).await);
        }
    }

    if op.is_empty() || op == "GetPreferredLanguage" {
        if h == w6.preferred_lang_plain {
            return Some(get_preferred_language(req, false).await);
        }
        if h == w6.preferred_lang_apollo {
            return Some(get_preferred_language(req, true).await);
        }
    }

    None
}

// ============================================================================
// Common helpers
// ============================================================================

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

fn null_legacy_node(req: &GqlRequest) -> Outcome {
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

fn is_utc(tz: Option<&str>) -> bool {
    matches!(tz, None | Some("") | Some("UTC") | Some("Etc/UTC"))
}

fn add_typename(m: &mut Map<String, Value>, with_typename: bool, name: &str) {
    if with_typename {
        m.insert("__typename".into(), Value::String(name.to_string()));
    }
}

fn base36(mut n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut buf = Vec::new();
    while n > 0 {
        buf.push(CHARS[(n % 36) as usize] as char);
        n /= 36;
    }
    buf.into_iter().rev().collect()
}

/// `DiscussionType#message`: `GraphQLHelpers::UserContent.process(object.message,
/// context: object.context, user: current_user, location: object.asset_string)`.
async fn topic_message(
    req: &GqlRequest,
    id: i64,
    message: Option<&str>,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<Value, Fallback> {
    if let Ok(v) = safe_topic_message(message) {
        return Ok(v);
    }
    let Some(msg) = message else {
        return Ok(Value::Null);
    };
    let location = format!("discussion_topic_{id}");
    let table = if ctx_type == "Group" { "groups" } else { "courses" };
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx: Some((table, ctx_id)),
        location: Some(&location),
        viewer: Some(req.user_id),
        is_public: false,
    };
    crate::user_content::rewrite(&req.call, msg, &c).await.map(Value::String)
}

/// Safe subset of `GraphQLHelpers::UserContent.process` / `api_user_content`:
/// returns `None`/empty/plain text or simple `<p>plain text</p>` unchanged.
fn safe_topic_message(msg: Option<&str>) -> Result<Value, Fallback> {
    let Some(s) = msg else {
        return Ok(Value::Null);
    };
    if s.trim().is_empty() {
        return Ok(Value::String(s.to_string()));
    }
    let plain = |t: &str| !t.contains(['<', '>', '&', '\r', '\0']);
    if plain(s) {
        return Ok(Value::String(s.to_string()));
    }
    if let Some(inner) = s.strip_prefix("<p>").and_then(|x| x.strip_suffix("</p>")) {
        if plain(inner) {
            return Ok(Value::String(s.to_string()));
        }
    }
    Err(Fallback("graphql: discussion message user_content"))
}

/// Collect numeric `data-mention="ID"` user IDs from entry HTML that triggers
/// `DiscussionEntryType#message`'s mention-name refresh.
fn collect_mention_ids_from_html(msg: &str, out: &mut HashSet<i64>) {
    if !msg.contains("<span class=\"mceNonEditable mention\"") {
        return;
    }
    let bytes = msg.as_bytes();
    let needle = b"data-mention=\"";
    let mut i = 0;
    while let Some(pos) = msg[i..].find("data-mention=\"") {
        let start = i + pos + needle.len();
        if let Some(end_rel) = msg[start..].find('"') {
            if let Ok(uid) = msg[start..start + end_rel].trim().parse::<i64>() {
                if uid > 0 {
                    out.insert(uid);
                }
            }
            i = start + end_rel + 1;
        } else {
            break;
        }
        let _ = bytes;
    }
}

fn escape_html_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Mirror `DiscussionEntryType#message` mention refresh:
/// when `msg` contains `<span class="mceNonEditable mention"`, rewrite the `@...`
/// text inside every `<span ... data-mention="ID">...</span>` to `@<user.name>`.
fn rewrite_mention_spans(
    msg: &str,
    users: &HashMap<i64, ddb::DiscussionUserRow>,
) -> Result<String, Fallback> {
    let mut out = String::with_capacity(msg.len() + 32);
    let mut pos = 0;
    while let Some(rel) = msg[pos..].find("<span") {
        let tag_start = pos + rel;
        let after_span = tag_start + 5;
        // Must be a `<span` tag followed by whitespace or `>`.
        if !msg[after_span..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_whitespace() || c == '>')
        {
            out.push_str(&msg[pos..after_span]);
            pos = after_span;
            continue;
        }
        let Some(gt_rel) = msg[after_span..].find('>') else {
            return Err(Fallback("graphql: discussion entry mentions"));
        };
        let tag_end = after_span + gt_rel + 1;
        let open_tag = &msg[tag_start..tag_end];
        let Some(dm_rel) = open_tag.find("data-mention=\"") else {
            out.push_str(&msg[pos..tag_end]);
            pos = tag_end;
            continue;
        };
        let val_start = dm_rel + "data-mention=\"".len();
        let Some(val_end_rel) = open_tag[val_start..].find('"') else {
            return Err(Fallback("graphql: discussion entry mentions"));
        };
        let uid: i64 = open_tag[val_start..val_start + val_end_rel]
            .trim()
            .parse()
            .map_err(|_| Fallback("graphql: discussion entry mentions"))?;
        let Some(close_rel) = msg[tag_end..].find("</span>") else {
            return Err(Fallback("graphql: discussion entry mentions"));
        };
        let inner = &msg[tag_end..tag_end + close_rel];
        if inner.contains('<') {
            return Err(Fallback("graphql: discussion entry mentions"));
        }
        out.push_str(&msg[pos..tag_end]);
        if inner.starts_with('@') {
            if let Some(name) = users.get(&uid).and_then(|u| u.name.as_deref()) {
                out.push('@');
                out.push_str(&escape_html_text(name));
            } else {
                out.push_str(inner);
            }
        } else {
            out.push_str(inner);
        }
        out.push_str("</span>");
        pos = tag_end + close_rel + "</span>".len();
    }
    out.push_str(&msg[pos..]);
    Ok(out)
}

/// `DiscussionEntryType#message`: returns nil for deleted entries; refreshes
/// `@mention` display names when `<span class="mceNonEditable mention"` is present;
/// falls back only when Canvas attachment/media link rewriting is required.
fn safe_entry_message(
    entry: &ddb::DiscussionEntryFullRow,
    users: &HashMap<i64, ddb::DiscussionUserRow>,
) -> Result<Value, Fallback> {
    if entry.deleted() {
        return Ok(Value::Null);
    }
    let Some(msg) = entry.message.as_deref() else {
        return Ok(Value::Null);
    };
    // `Api::Html::Content.collect_attachment_ids` matches file URLs / data-api-endpoint / instructure_file_link.
    if msg.contains("/files/")
        || msg.contains("data-api-endpoint")
        || msg.contains("instructure_file_link")
        || msg.contains("media_comment")
    {
        return Err(Fallback("graphql: discussion entry attachment links"));
    }
    if msg.contains("<span class=\"mceNonEditable mention\"") {
        let rewritten = rewrite_mention_spans(msg, users)?;
        return Ok(Value::String(rewritten));
    }
    Ok(Value::String(msg.to_string()))
}

fn check_avatar_safe(u: &ddb::DiscussionUserRow) -> Result<Value, Fallback> {
    if u.avatar_image_url.is_some() || u.avatar_image_source.as_deref() == Some("gravatar") {
        return Err(Fallback("graphql: discussion user custom avatar_url"));
    }
    Ok(Value::Null)
}

fn is_instructor_role(roles: Option<&Vec<String>>) -> bool {
    roles.is_some_and(|rs| {
        rs.iter().any(|r| {
            matches!(
                r.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            )
        })
    })
}

fn user_short_name(u: &ddb::DiscussionUserRow) -> Value {
    u.short_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(u.name.as_deref())
        .map_or(Value::Null, |s| Value::String(s.to_string()))
}

fn serialize_post_user(
    u: &ddb::DiscussionUserRow,
    origin: &str,
    course_id: Option<i64>,
    admin_group_id: Option<i64>,
    built_in_roles: Option<&Vec<String>>,
    with_typename: bool,
) -> Result<Value, Fallback> {
    let avatar_url = check_avatar_safe(u)?;
    let html_url = if let Some(gid) = admin_group_id {
        Value::String(format!("{origin}/groups/{gid}/users/{}", u.id))
    } else if let Some(cid) = course_id {
        Value::String(format!("{origin}/courses/{cid}/users/{}", u.id))
    } else {
        Value::Null
    };
    let course_roles = if course_id.is_none() {
        Value::Null
    } else {
        match built_in_roles {
            Some(rs) if !rs.is_empty() => {
                Value::Array(rs.iter().map(|r| Value::String(r.clone())).collect())
            }
            _ => Value::Null,
        }
    };
    let mut m = Map::new();
    m.insert("id".into(), Value::String(encode_relay_id("User", u.id)));
    m.insert("_id".into(), Value::String(u.id.to_string()));
    m.insert("avatarUrl".into(), avatar_url);
    m.insert("displayName".into(), user_short_name(u));
    m.insert("htmlUrl".into(), html_url);
    m.insert("courseRoles".into(), course_roles);
    m.insert(
        "pronouns".into(),
        u.pronouns
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    add_typename(&mut m, with_typename, "User");
    Ok(Value::Object(m))
}

fn serialize_anonymous_author(
    participant_id: Option<i64>,
    author_user_id: Option<i64>,
    current_user_id: i64,
    with_typename: bool,
) -> Value {
    let Some(pid) = participant_id else {
        return Value::Null;
    };
    let id_b36 = base36(pid as u64);
    let short_name = if author_user_id == Some(current_user_id) {
        "current_user".to_string()
    } else {
        id_b36.clone()
    };
    let mut m = Map::new();
    m.insert("id".into(), Value::String(id_b36));
    m.insert("avatarUrl".into(), Value::Null);
    m.insert("shortName".into(), Value::String(short_name));
    add_typename(&mut m, with_typename, "AnonymousUser");
    Value::Object(m)
}

struct AttachmentAdminRights {
    course_admin: bool,
    group_admin: bool,
    user_id: i64,
}

async fn compute_attachment_blocked(
    pool: &canvas_db::PgPool,
    att: &ddb::AttachmentFullRow,
    ctx: &ResolvedContext,
    rights: &AttachmentAdminRights,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let (is_admin, known_ctx) = match att.context_type.as_str() {
        "Course" if ctx.course.as_ref().is_some_and(|c| c.id == att.context_id) => {
            (rights.course_admin, true)
        }
        "Group" if ctx.group.as_ref().is_some_and(|g| g.id == att.context_id) => {
            (rights.group_admin, true)
        }
        "User" if att.context_id == rights.user_id => (true, true),
        _ => (false, false),
    };
    if is_admin {
        return Ok(false);
    }
    let mut locked = att.locked
        || att.unlock_at.is_some_and(|u| u > now)
        || att.lock_at.is_some_and(|l| l < now);
    if !locked {
        if let Some(fid) = att.folder_id {
            if ddb::folder_is_locked(pool, fid, now)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            {
                locked = true;
            }
        }
    }
    if locked {
        if !known_ctx {
            return Err(Fallback("graphql: discussion locked attachment"));
        }
        return Ok(true);
    }
    if att.could_be_locked
        && ddb::attachment_has_active_module_tags(pool, att.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    {
        if !known_ctx {
            return Err(Fallback("graphql: discussion locked attachment"));
        }
        return Err(Fallback("graphql: discussion module-locked attachment"));
    }
    Ok(false)
}

fn build_file_url_value(
    att: &ddb::AttachmentFullRow,
    blocked: bool,
    origin: &str,
    include_verifier: bool,
    location: Option<&str>,
) -> Value {
    if blocked {
        return Value::Null;
    }
    let path = format!("/files/{}/download", att.id);
    let mut params: Vec<(&str, String)> = vec![("download_frd", "1".to_string())];
    if let Some(loc) = location {
        params.push(("location", loc.to_string()));
    }
    if include_verifier {
        if let Some(uuid) = att.uuid.as_deref() {
            params.push(("verifier", uuid.to_string()));
        }
    }
    // Rails sorts query params alphabetically in url_for.
    params.sort_by(|a, b| a.0.cmp(b.0));
    let qs: String = params
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    Value::String(format!("{origin}{path}?{qs}"))
}

fn serialize_post_attachment(
    att: &ddb::AttachmentFullRow,
    blocked: bool,
    origin: &str,
    include_verifier: bool,
    location: Option<&str>,
    with_typename: bool,
) -> Value {
    let url = build_file_url_value(att, blocked, origin, include_verifier, location);
    let mut m = Map::new();
    m.insert("id".into(), Value::String(encode_relay_id("File", att.id)));
    m.insert("_id".into(), Value::String(att.id.to_string()));
    m.insert(
        "displayName".into(),
        att.display_name
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    m.insert("url".into(), url);
    add_typename(&mut m, with_typename, "File");
    Value::Object(m)
}

pub(super) struct ResolvedContext {
    pub(super) course: Option<ddb::CourseMetaRow>,
    pub(super) group: Option<ddb::GroupContextRow>,
    pub(super) admin_group_id: Option<i64>,
    pub(super) root_account_id: i64,
}

pub(super) async fn resolve_topic_context(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
) -> Result<ResolvedContext, Fallback> {
    match topic.context_type.as_str() {
        "Course" => {
            let Some(course) = ddb::find_course_meta(pool, topic.context_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return Err(Fallback("graphql: discussion missing course"));
            };
            let root_account_id = course.root_account_id;
            Ok(ResolvedContext {
                course: Some(course),
                group: None,
                admin_group_id: None,
                root_account_id,
            })
        }
        "Group" => {
            let Some(group) = ddb::find_group_context(pool, topic.context_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            else {
                return Err(Fallback("graphql: discussion missing group"));
            };
            if group.context_type == "Course" {
                let Some(course) = ddb::find_course_meta(pool, group.context_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
                else {
                    return Err(Fallback("graphql: discussion group missing course"));
                };
                let root_account_id = course.root_account_id;
                Ok(ResolvedContext {
                    course: Some(course),
                    group: Some(group),
                    admin_group_id: None,
                    root_account_id,
                })
            } else if group.context_type == "Account" {
                let gid = group.id;
                let root_account_id = group.root_account_id;
                Ok(ResolvedContext {
                    course: None,
                    group: Some(group),
                    admin_group_id: Some(gid),
                    root_account_id,
                })
            } else {
                Err(Fallback("graphql: unsupported group context"))
            }
        }
        _ => Err(Fallback("graphql: unsupported topic context")),
    }
}

async fn check_utc_timezones(
    pool: &canvas_db::PgPool,
    user_id: i64,
    ctx: &ResolvedContext,
) -> Result<(), Fallback> {
    if let Some(c) = &ctx.course {
        if !is_utc(c.time_zone.as_deref()) {
            return Err(Fallback("graphql: non-UTC course time zone"));
        }
    }
    let user_tz = canvas_db::graphql_rows::user_time_zone(pool, user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc(user_tz.as_deref()) {
        return Err(Fallback("graphql: non-UTC user time zone"));
    }
    let acct_tz = ddb::root_account_default_time_zone(pool, ctx.root_account_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc(acct_tz.as_deref()) {
        return Err(Fallback("graphql: non-UTC account time zone"));
    }
    Ok(())
}

fn module_has_no_prereqs(prereqs: Option<&str>) -> bool {
    match prereqs.map(str::trim) {
        None | Some("") | Some("[]") | Some("--- []") => true,
        _ => false,
    }
}

/// Evaluates `DiscussionTopic#low_level_locked_for?(user, check_policies: true)` for
/// English / UTC courses. Uses `canvas_policy::Policy::topic_overridden_dates`
/// when provided; falls back only on module prerequisite/sequential-progression locks.
async fn compute_topic_lock_info(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
    root_topic: Option<&ddb::DiscussionTopicFullRow>,
    assignment: Option<&ddb::DiscussionAssignmentRow>,
    overridden_dates: Option<(Option<NaiveDateTime>, Option<NaiveDateTime>)>,
    root_overridden_dates: Option<(Option<NaiveDateTime>, Option<NaiveDateTime>)>,
    course_paces_enabled: bool,
    can_read_as_admin: bool,
    now: NaiveDateTime,
) -> Result<Option<LockInfo>, Fallback> {
    if can_read_as_admin {
        return Ok(None);
    }

    let (unlock_at, lock_at) = if let Some(dates) = overridden_dates {
        dates
    } else if let Some(asgn) = assignment {
        (asgn.unlock_at, asgn.lock_at)
    } else {
        (topic.effective_delayed_post_at(), topic.lock_at)
    };

    let asset_string = format!("discussion_topic_{}", topic.id);
    if !course_paces_enabled && unlock_at.is_some_and(|u| u > now) {
        return Ok(Some(LockInfo {
            asset_string,
            unlock_at,
            lock_at: None,
            can_view: None,
            context_module: None,
            manually_locked: None,
            missing_permission: None,
        }));
    }
    if !course_paces_enabled && lock_at.is_some_and(|l| l < now) {
        return Ok(Some(LockInfo {
            asset_string,
            unlock_at: None,
            lock_at,
            can_view: Some(true),
            context_module: None,
            manually_locked: None,
            missing_permission: None,
        }));
    }
    if topic.could_be_locked {
        let tags = ddb::topic_module_tags_for_lock(pool, topic.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if !tags.is_empty() {
            // `locked_by_module_item?` only locks if ALL tags are locked.
            let any_definitely_unlocked = tags.iter().any(|t| {
                t.workflow_state != "unpublished"
                    && t.unlock_at.is_none_or(|u| u <= now)
                    && module_has_no_prereqs(t.prerequisites.as_deref())
                    && !t.require_sequential_progress.unwrap_or(false)
            });
            if !any_definitely_unlocked {
                let all_unpublished = tags.iter().all(|t| t.workflow_state == "unpublished");
                let all_time_locked = tags.iter().all(|t| {
                    t.workflow_state != "unpublished" && t.unlock_at.is_some_and(|u| u > now)
                });
                if all_unpublished || all_time_locked {
                    let first = &tags[0];
                    return Ok(Some(LockInfo {
                        asset_string,
                        unlock_at: None,
                        lock_at: None,
                        can_view: None,
                        context_module: Some(ContextModuleLock {
                            id: first.module_id,
                            name: first.module_name.clone(),
                            context_type: first.context_type.clone(),
                            context_id: first.context_id,
                            workflow_state: first.workflow_state.clone(),
                            unlock_at: first.unlock_at,
                        }),
                        manually_locked: None,
                        missing_permission: None,
                    }));
                }
                return Err(Fallback("graphql: GetDiscussionQuery module-locked topic"));
            }
        }
    }
    if topic.locked {
        return Ok(Some(LockInfo {
            asset_string,
            unlock_at: None,
            lock_at: None,
            can_view: Some(true),
            context_module: None,
            manually_locked: None,
            missing_permission: None,
        }));
    }
    if let Some(rt) = root_topic {
        return Box::pin(compute_topic_lock_info(
            pool,
            rt,
            None,
            None,
            root_overridden_dates,
            None,
            course_paces_enabled,
            can_read_as_admin,
            now,
        ))
        .await;
    }
    Ok(None)
}

fn html_escape_lock(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `Canvas::LockExplanation#lock_explanation(locked_info, "topic", object.context, { only_path: true, include_js: false })`
fn format_topic_lock_explanation(
    info: &LockInfo,
    course_id: Option<i64>,
    now: NaiveDateTime,
) -> String {
    if let Some(lock_at) = info.lock_at {
        let at = datetime_string_event(lock_at, now);
        return format!("This topic was locked {at}.");
    }
    if let Some(unlock_at) = info.unlock_at {
        let date = datetime_string_event(unlock_at, now);
        return format!("This topic is locked until {date}.");
    }
    if let Some(cm) = &info.context_module {
        let name = cm.name.as_deref().unwrap_or("");
        let mut html = if cm.workflow_state == "unpublished" {
            "This topic is part of an unpublished module and is not available yet.".to_string()
        } else if let Some(u) = cm.unlock_at.filter(|u| *u > now) {
            let unlock_time = datetime_string_event(u, now);
            let esc_name = html_escape_lock(name);
            format!(
                "This topic is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."
            )
        } else {
            let esc_name = html_escape_lock(name);
            format!(
                "This topic is part of the module <b>{esc_name}</b> and hasn't been unlocked yet."
            )
        };
        if let Some(cid) = course_id {
            if cm.workflow_state != "unpublished" {
                let modules_path = format!("/courses/{cid}/modules#module_{}", cm.id);
                let prereq_path = format!(
                    "/courses/{cid}/modules/{}/prerequisites/{}",
                    cm.id, info.asset_string
                );
                html.push_str("<br>");
                html.push_str("<div class=\"spinner\"></div>");
                html.push_str(&format!(
                    "<a  class='module_prerequisites_fallback' href='{modules_path}'>Visit the course modules page for information on how to unlock this content.</a>"
                ));
                html.push_str(&format!(
                    "<a x-canvaslms-trusted-url=\"{prereq_path}\" style=\"display: none;\" id=\"module_prerequisites_lookup_link\">&nbsp;</a>"
                ));
            }
        }
        return html;
    }
    "This topic is closed for comments.".to_string()
}

/// Computes `AssignmentOverrideApplicator.overridden_due_at(cp, overrides, user)` for a checkpoint
/// (`SubAssignment`) when `overrides` are active overrides applicable to the viewer.
fn compute_checkpoint_overridden_due_at(
    cp: &ddb::DiscussionAssignmentRow,
    overrides: &[ddb::AssignmentOverrideFullRow],
) -> Option<NaiveDateTime> {
    if overrides.is_empty() {
        return cp.due_at;
    }
    let all_module = overrides.iter().all(|o| o.context_module_id.is_some());
    let due_ovs: Vec<&ddb::AssignmentOverrideFullRow> = if all_module {
        overrides.iter().collect()
    } else {
        overrides.iter().filter(|o| o.due_at_overridden).collect()
    };
    if due_ovs.is_empty() {
        return cp.due_at;
    }
    // `select_override(due_ovs, :due_at, :max, user, cp)`
    let selected = if let Some(adhoc) = due_ovs.iter().find(|o| o.set_type == "ADHOC") {
        *adhoc
    } else if let Some(nil_ov) = due_ovs.iter().find(|o| o.due_at.is_none()) {
        *nil_ov
    } else {
        *due_ovs.iter().max_by_key(|o| o.due_at).unwrap()
    };
    if selected.unassign_item {
        cp.due_at
    } else {
        selected.due_at
    }
}

/// `Course#conditional_release?`: an inherited course setting. Account
/// values (and locks) aren't modeled, so `None` hands the request to Rails.
fn course_conditional_release(
    facts: &canvas_policy::facts::Facts,
    course_id: Option<i64>,
) -> Option<bool> {
    let Some(cid) = course_id else {
        return Some(false);
    };
    if facts
        .accounts
        .values()
        .any(|a| a.settings.get("conditional_release").is_some())
    {
        return None;
    }
    Some(
        facts
            .courses
            .get(&CourseId(cid))
            .is_some_and(|c| c.settings.truthy("conditional_release")),
    )
}

/// Orders active overrides like `AssignmentOverrideApplicator.overrides_for_assignment_and_user`
/// for admins: non-ADHOC first, then ADHOC (filtering `Noop` unless conditional release is enabled).
fn merge_admin_overrides(
    direct: &[ddb::AssignmentOverrideFullRow],
    module_ovs: &[ddb::AssignmentOverrideFullRow],
    conditional_release_enabled: bool,
) -> Vec<ddb::AssignmentOverrideFullRow> {
    let mut non_adhoc = Vec::new();
    let mut adhoc = Vec::new();
    let mut seen = HashSet::new();
    for o in direct.iter().chain(module_ovs.iter()) {
        if o.id > 0 && !seen.insert(o.id) {
            continue;
        }
        if !conditional_release_enabled && o.set_type == "Noop" {
            continue;
        }
        if o.set_type == "ADHOC" {
            adhoc.push(o.clone());
        } else {
            non_adhoc.push(o.clone());
        }
    }
    non_adhoc.extend(adhoc);
    non_adhoc
}

/// Evaluates `DiscussionTopic#initial_post_required?(user, session)`.
async fn compute_initial_post_required(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
    ctx: &ResolvedContext,
    user_id: i64,
    can_read_as_admin: bool,
) -> Result<bool, Fallback> {
    if !topic.require_initial_post || can_read_as_admin {
        return Ok(false);
    }
    let mut check_ids = vec![user_id];
    if let Some(course) = &ctx.course {
        let obs = ddb::observer_associated_user_ids(pool, course.id, user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        check_ids.extend(obs);
        if ddb::course_admin_enrollment_user_ids(pool, course.id, &check_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            return Ok(false);
        }
    }
    let has_posted = ddb::user_has_active_entry_in_topic(pool, topic.id, &check_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    Ok(!has_posted)
}

/// Evaluates `DiscussionTopic#subscription_hold(user, session).present?`.
pub(crate) async fn compute_subscription_hold(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
    user_id: i64,
    initial_post_required: bool,
) -> Result<bool, Fallback> {
    if initial_post_required {
        return Ok(true);
    }
    if topic.is_root_topic() {
        let ct = ddb::child_topic_for_user(pool, topic.id, user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if ct.is_none() {
            return Ok(true);
        }
    }
    if topic.context_type == "Group" {
        let member = ddb::user_is_group_member(pool, topic.context_id, user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if !member {
            return Ok(true);
        }
    }
    Ok(false)
}

fn preferred_language_enum(raw: Option<&str>) -> Value {
    let Some(code) = raw else {
        return Value::Null;
    };
    PREFERRED_LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(Value::Null, |(_, gql)| Value::String((*gql).to_string()))
}

// ============================================================================
// Shared DiscussionPermissions serializer
// ============================================================================

struct TopicPermsInput<'a> {
    topic: &'a ddb::DiscussionTopicFullRow,
    ctx: &'a ResolvedContext,
    assignment: Option<&'a ddb::DiscussionAssignmentRow>,
    checkpoints: &'a [ddb::DiscussionAssignmentRow],
    has_rubric: bool,
    editing_restricted: bool,
    course_large_roster: bool,
    course_concluded: bool,
}

fn serialize_discussion_permissions(
    p: &Policy<'_>,
    facts: &canvas_policy::facts::Facts,
    uid: UserId,
    inp: &TopicPermsInput<'_>,
    now: NaiveDateTime,
    with_typename: bool,
) -> Value {
    let dt = &facts.coursework.discussion_topics[&inp.topic.id];
    let can_dt = |r: &str| p.grants(dt, Some(uid), r);
    let can_ctx = |r: &str| match dt.context {
        TopicContext::Course(cid) => p.grants(&facts.courses[&cid], Some(uid), r),
        TopicContext::Group(gid) => facts
            .group_facts
            .groups
            .get(&gid)
            .is_some_and(|g| p.grants(g, Some(uid), r)),
        TopicContext::Other => false,
    };

    let can_delete = can_dt("delete") && !inp.editing_restricted;
    let can_moderate = can_dt("moderate_forum");

    // `DiscussionTopic#comments_disabled?`
    let comments_disabled = if !inp.topic.is_announcement() {
        false
    } else {
        match dt.context {
            TopicContext::Course(cid) => {
                let c = &facts.courses[&cid];
                c.settings.truthy("lock_all_announcements")
                    || p.inherited_setting(c.account, "lock_all_announcements", false)
                        .0
            }
            TopicContext::Group(gid) => {
                match facts.coursework.groups.get(&gid).map(|g| g.context) {
                    Some(GroupContext::Course(cid)) => {
                        let c = &facts.courses[&cid];
                        c.settings.truthy("lock_all_announcements")
                            || p.inherited_setting(c.account, "lock_all_announcements", false)
                                .0
                    }
                    Some(GroupContext::Account(aid)) => {
                        p.inherited_setting(aid, "lock_all_announcements", false).0
                    }
                    _ => false,
                }
            }
            TopicContext::Other => false,
        }
    };

    // `speedGrader`
    let speed_grader = if let Some(asgn) = inp.assignment {
        let asgn_published = asgn.workflow_state == "published";
        let base = !inp.course_large_roster && asgn_published;
        if let Some(course) = &inp.ctx.course {
            let c = &facts.courses[&CourseId(course.id)];
            if inp.course_concluded {
                base && p.grants(c, Some(uid), "read_as_admin")
            } else {
                base && (p.grants(c, Some(uid), "manage_grades")
                    || p.grants(c, Some(uid), "view_all_grades"))
            }
        } else {
            false
        }
    } else {
        false
    };

    // `peerReview`, `showRubric`, `addRubric`
    let (peer_review, show_rubric, add_rubric) = if let Some(asgn) = inp.assignment {
        let asgn_fact = facts.coursework.assignments.get(&asgn.id);
        let asgn_published = asgn.workflow_state == "published";
        let can_grade = asgn_fact.is_some_and(|a| p.grants(a, Some(uid), "grade"));
        let can_update = asgn_fact.is_some_and(|a| p.grants(a, Some(uid), "update"));
        (
            asgn_published && asgn.peer_reviews && can_grade,
            inp.has_rubric,
            !inp.has_rubric && can_update,
        )
    } else {
        (false, false, false)
    };

    // `openForComments` / `closeForComments`
    let open_for_comments = !comments_disabled && inp.topic.locked && can_moderate;
    let close_for_comments = if comments_disabled || inp.topic.locked {
        false
    } else if let Some(asgn) = inp.assignment {
        let mut can_lock = true;
        if let Some(due) = asgn.due_at {
            if due > now {
                can_lock = false;
            }
        }
        if can_lock && asgn.has_sub_assignments {
            for cp in inp.checkpoints {
                if let Some(due) = cp.due_at {
                    if due > now {
                        can_lock = false;
                        break;
                    }
                }
            }
        }
        can_lock && can_moderate
    } else {
        can_moderate
    };

    let mut m = Map::new();
    m.insert("attach".into(), Value::Bool(can_dt("attach")));
    m.insert("create".into(), Value::Bool(can_dt("create")));
    m.insert("delete".into(), Value::Bool(can_delete));
    m.insert("duplicate".into(), Value::Bool(can_dt("duplicate")));
    m.insert("rate".into(), Value::Bool(can_dt("rate")));
    m.insert("read".into(), Value::Bool(can_dt("read")));
    m.insert("readAsAdmin".into(), Value::Bool(can_dt("read_as_admin")));
    m.insert(
        "viewGroupPages".into(),
        Value::Bool(match dt.context {
            TopicContext::Course(cid) => {
                p.grants(&facts.courses[&cid], Some(uid), "view_group_pages")
            }
            _ => false,
        }),
    );
    m.insert(
        "manageCourseContentAdd".into(),
        Value::Bool(can_ctx("manage_course_content_add")),
    );
    m.insert(
        "manageCourseContentEdit".into(),
        Value::Bool(can_ctx("manage_course_content_edit")),
    );
    m.insert(
        "manageCourseContentDelete".into(),
        Value::Bool(can_ctx("manage_course_content_delete")),
    );
    m.insert("readReplies".into(), Value::Bool(can_dt("read_replies")));
    m.insert("reply".into(), Value::Bool(can_dt("reply")));
    m.insert("update".into(), Value::Bool(can_dt("update")));
    m.insert("speedGrader".into(), Value::Bool(speed_grader));
    m.insert(
        "studentReporting".into(),
        Value::Bool(can_dt("student_reporting")),
    );
    m.insert("peerReview".into(), Value::Bool(peer_review));
    m.insert("showRubric".into(), Value::Bool(show_rubric));
    m.insert("addRubric".into(), Value::Bool(add_rubric));
    m.insert("openForComments".into(), Value::Bool(open_for_comments));
    m.insert("closeForComments".into(), Value::Bool(close_for_comments));
    m.insert(
        "copyAndSendTo".into(),
        Value::Bool(can_ctx("read_as_admin")),
    );
    m.insert("moderateForum".into(), Value::Bool(can_moderate));
    m.insert(
        "manageAssignTo".into(),
        Value::Bool(can_dt("manage_assign_to")),
    );
    add_typename(&mut m, with_typename, "DiscussionPermissions");
    Value::Object(m)
}

// ============================================================================
// Shared DiscussionEntry batch preloader & serializer
// ============================================================================

struct EntrySerializerContext {
    users: HashMap<i64, ddb::DiscussionUserRow>,
    built_in_roles: HashMap<i64, Vec<String>>,
    all_roles: HashMap<i64, Vec<String>>,
    attachments: HashMap<i64, ddb::AttachmentFullRow>,
    attachment_blocked: HashMap<i64, bool>,
    entry_participants: HashMap<i64, ddb::EntryParticipantFullRow>,
    subentries_counts: HashMap<i64, i64>,
    root_counts: HashMap<i64, (i64, i64)>,
    last_replies: HashMap<i64, NaiveDateTime>,
    quoted_entries: HashMap<i64, ddb::DiscussionEntryFullRow>,
    versions: HashMap<i64, Vec<ddb::EntryVersionRow>>,
    report_counts: HashMap<i64, (i64, i64, i64)>,
    topic_participants_by_user: HashMap<i64, i64>,
    topic_is_threaded: bool,
}

#[allow(clippy::too_many_arguments)]
async fn load_entry_serializer_context(
    pool: &canvas_db::PgPool,
    topic: &ddb::DiscussionTopicFullRow,
    ctx: &ResolvedContext,
    entries: &[&ddb::DiscussionEntryFullRow],
    extra_user_ids: &[i64],
    extra_attachment_ids: &[i64],
    user_id: i64,
    viewer_is_instructor_or_admin: bool,
    att_rights: &AttachmentAdminRights,
    now: NaiveDateTime,
) -> Result<EntrySerializerContext, Fallback> {
    let mut entry_ids: Vec<i64> = Vec::with_capacity(entries.len());
    let mut root_ids: Vec<i64> = Vec::new();
    let mut quoted_ids: Vec<i64> = Vec::new();
    let mut user_id_set: HashSet<i64> = extra_user_ids.iter().copied().collect();
    let mut att_id_set: HashSet<i64> = extra_attachment_ids.iter().copied().collect();

    for e in entries {
        entry_ids.push(e.id);
        if e.root_entry_id.is_none() {
            root_ids.push(e.id);
        }
        if !e.deleted() {
            if let Some(qid) = e.quoted_entry_id {
                quoted_ids.push(qid);
            }
            if let Some(msg) = e.message.as_deref() {
                collect_mention_ids_from_html(msg, &mut user_id_set);
            }
        }
        if let Some(u) = e.user_id {
            user_id_set.insert(u);
        }
        if let Some(u) = e.editor_id {
            user_id_set.insert(u);
        }
        if let Some(u) = e.pinned_by_id {
            user_id_set.insert(u);
        }
        if let Some(a) = e.attachment_id {
            att_id_set.insert(a);
        }
    }

    let quoted_entries = ddb::entries_by_ids(pool, &quoted_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    for qe in quoted_entries.values() {
        if let Some(u) = qe.user_id {
            user_id_set.insert(u);
        }
        if let Some(u) = qe.editor_id {
            user_id_set.insert(u);
        }
        if !qe.deleted() {
            if let Some(msg) = qe.message.as_deref() {
                collect_mention_ids_from_html(msg, &mut user_id_set);
            }
        }
    }

    let all_user_ids: Vec<i64> = user_id_set.into_iter().collect();
    let all_att_ids: Vec<i64> = att_id_set.into_iter().collect();

    let users = ddb::users_by_ids(pool, &all_user_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let (built_in_roles, all_roles) = if let Some(course) = &ctx.course {
        let br = ddb::course_roles_for_users(pool, course.id, &all_user_ids, true)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let ar = if topic.anonymous() {
            ddb::course_roles_for_users(pool, course.id, &all_user_ids, false)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            HashMap::new()
        };
        (br, ar)
    } else {
        (HashMap::new(), HashMap::new())
    };
    let attachments = ddb::attachments_by_ids(pool, &all_att_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut attachment_blocked = HashMap::with_capacity(attachments.len());
    for (aid, att) in &attachments {
        let blocked = compute_attachment_blocked(pool, att, ctx, att_rights, now).await?;
        attachment_blocked.insert(*aid, blocked);
    }
    let entry_participants = ddb::entry_participants_for_user(pool, &entry_ids, user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let subentries_counts = ddb::subentries_counts_by_parent(pool, &entry_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let root_counts = ddb::entry_counts_for_roots(pool, &root_ids, user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let last_replies = ddb::last_reply_created_at_by_root(pool, &root_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let version_entry_ids: Vec<i64> = entries
        .iter()
        .filter(|e| !e.deleted() && (viewer_is_instructor_or_admin || e.user_id == Some(user_id)))
        .map(|e| e.id)
        .collect();
    let versions = ddb::entry_versions_for_entries(pool, &version_entry_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let report_counts = if viewer_is_instructor_or_admin {
        let non_del_ids: Vec<i64> = entries
            .iter()
            .filter(|e| !e.deleted())
            .map(|e| e.id)
            .collect();
        ddb::entry_report_type_counts(pool, &non_del_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };

    let topic_participants_by_user = if topic.anonymous() {
        ddb::find_topic_participants_by_users(pool, topic.id, &all_user_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };

    // Match `DiscussionTopic#threaded?`: threaded type, checkpoints, or existing threaded replies.
    let topic_is_threaded = if topic.discussion_type.as_deref() == Some("threaded") {
        true
    } else if ddb::topic_has_non_deleted_threaded_replies(pool, topic.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        true
    } else if let Some(aid) = topic.assignment_id {
        !ddb::sub_assignments_for_parent(pool, aid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .is_empty()
    } else {
        false
    };

    Ok(EntrySerializerContext {
        users,
        built_in_roles,
        all_roles,
        attachments,
        attachment_blocked,
        entry_participants,
        subentries_counts,
        root_counts,
        last_replies,
        quoted_entries,
        versions,
        report_counts,
        topic_participants_by_user,
        topic_is_threaded,
    })
}

#[allow(clippy::too_many_arguments)]
fn serialize_discussion_entry(
    entry: &ddb::DiscussionEntryFullRow,
    topic: &ddb::DiscussionTopicFullRow,
    ctx: &ResolvedContext,
    ec: &EntrySerializerContext,
    p: &Policy<'_>,
    facts: &canvas_policy::facts::Facts,
    uid: UserId,
    origin: &str,
    include_verifier: bool,
    include_asset_location: bool,
    viewer_is_instructor_or_admin: bool,
    include_anonymous_author_field: bool,
    with_typename: bool,
) -> Result<Value, Fallback> {
    let course_id = ctx.course.as_ref().map(|c| c.id);
    let msg = safe_entry_message(entry, &ec.users)?;

    // Author visibility with anonymity
    let show_author_user = |u_id: i64, is_anon_author: bool, is_author_field: bool| -> bool {
        if !topic.anonymous() {
            return true;
        }
        if is_author_field && is_anon_author {
            return false;
        }
        if !is_author_field && course_id.is_none() {
            return false;
        }
        is_instructor_role(ec.all_roles.get(&u_id))
            || (topic.anonymous_state.as_deref() == Some("partial_anonymity") && !is_anon_author)
    };

    let author_val = match entry.user_id {
        Some(u_id) if show_author_user(u_id, entry.is_anonymous_author, true) => {
            match ec.users.get(&u_id) {
                Some(u) => serialize_post_user(
                    u,
                    origin,
                    course_id,
                    ctx.admin_group_id,
                    ec.built_in_roles.get(&u_id),
                    with_typename,
                )?,
                None => Value::Null,
            }
        }
        _ => Value::Null,
    };

    let editor_val = match entry.editor_id {
        Some(u_id) if show_author_user(u_id, entry.is_anonymous_author, false) => {
            match ec.users.get(&u_id) {
                Some(u) => serialize_post_user(
                    u,
                    origin,
                    course_id,
                    None,
                    ec.built_in_roles.get(&u_id),
                    with_typename,
                )?,
                None => Value::Null,
            }
        }
        _ => Value::Null,
    };

    let pinned_by_val = match entry.pinned_by_id.and_then(|id| ec.users.get(&id)) {
        Some(u) => {
            let mut pm = Map::new();
            pm.insert("shortName".into(), user_short_name(u));
            add_typename(&mut pm, with_typename, "User");
            Value::Object(pm)
        }
        None => Value::Null,
    };

    let attachment_val = match entry.attachment_id.and_then(|aid| ec.attachments.get(&aid)) {
        Some(att) => {
            let blocked = ec.attachment_blocked.get(&att.id).copied().unwrap_or(false);
            let loc = include_asset_location.then(|| format!("discussion_entry_{}", entry.id));
            serialize_post_attachment(
                att,
                blocked,
                origin,
                include_verifier,
                loc.as_deref(),
                with_typename,
            )
        }
        None => Value::Null,
    };

    // `entryParticipant`
    let ep_val = {
        let mut epm = Map::new();
        if let Some(ep) = ec.entry_participants.get(&entry.id) {
            epm.insert("rating".into(), Value::Bool(ep.rating == Some(1)));
            epm.insert("read".into(), Value::Bool(ep.workflow_state == "read"));
            epm.insert(
                "forcedReadState".into(),
                ep.forced_read_state.map_or(Value::Null, Value::Bool),
            );
            epm.insert(
                "reportType".into(),
                ep.report_type
                    .as_ref()
                    .map_or(Value::Null, |s| Value::String(s.clone())),
            );
        } else {
            epm.insert("rating".into(), Value::Null);
            epm.insert("read".into(), Value::Bool(false));
            epm.insert("forcedReadState".into(), Value::Null);
            epm.insert("reportType".into(), Value::Null);
        }
        add_typename(&mut epm, with_typename, "EntryParticipant");
        Value::Object(epm)
    };

    // `rootEntryParticipantCounts` & `lastReply`
    let (root_counts_val, last_reply_val) = if entry.root_entry_id.is_none() {
        let (replies, unread) = ec.root_counts.get(&entry.id).copied().unwrap_or((0, 0));
        let mut rcm = Map::new();
        rcm.insert("unreadCount".into(), json!(unread));
        rcm.insert("repliesCount".into(), json!(replies));
        add_typename(&mut rcm, with_typename, "DiscussionEntryCounts");
        let lr = match ec.last_replies.get(&entry.id) {
            Some(dt) => {
                let mut lrm = Map::new();
                lrm.insert("createdAt".into(), Value::String(iso8601_utc(*dt)));
                add_typename(&mut lrm, with_typename, "DiscussionEntry");
                Value::Object(lrm)
            }
            None => Value::Null,
        };
        (Value::Object(rcm), lr)
    } else {
        (Value::Null, Value::Null)
    };

    // `permissions`
    let entry_fact = facts.coursework.discussion_entries.get(&entry.id);
    let can_e = |r: &str| entry_fact.is_some_and(|ef| p.grants(ef, Some(uid), r));
    let perms_val = {
        let mut pm = Map::new();
        pm.insert("attach".into(), Value::Bool(can_e("attach")));
        pm.insert("create".into(), Value::Bool(can_e("create")));
        pm.insert("delete".into(), Value::Bool(can_e("delete")));
        pm.insert("rate".into(), Value::Bool(can_e("rate")));
        pm.insert("read".into(), Value::Bool(can_e("read")));
        pm.insert(
            "reply".into(),
            Value::Bool(can_e("reply") && !entry.deleted() && ec.topic_is_threaded),
        );
        pm.insert("update".into(), Value::Bool(can_e("update")));
        pm.insert(
            "viewRating".into(),
            Value::Bool(topic.allow_rating && !entry.deleted()),
        );
        add_typename(&mut pm, with_typename, "DiscussionEntryPermissions");
        Value::Object(pm)
    };

    // `quotedEntry`
    let quoted_val = if entry.deleted() {
        Value::Null
    } else if let Some(qid) = entry.quoted_entry_id {
        if let Some(qe) = ec.quoted_entries.get(&qid) {
            let q_msg = safe_entry_message(qe, &ec.users)?;
            let short_user = |u_id: Option<i64>, is_author: bool| -> Value {
                match u_id {
                    Some(id) if show_author_user(id, qe.is_anonymous_author, is_author) => match ec
                        .users
                        .get(&id)
                    {
                        Some(u) => {
                            let mut um = Map::new();
                            um.insert("shortName".into(), user_short_name(u));
                            um.insert("id".into(), Value::String(encode_relay_id("User", u.id)));
                            add_typename(&mut um, with_typename, "User");
                            Value::Object(um)
                        }
                        None => Value::Null,
                    },
                    _ => Value::Null,
                }
            };
            let q_anon = if topic.anonymous_state.as_deref() == Some("full_anonymity")
                || (topic.anonymous_state.as_deref() == Some("partial_anonymity")
                    && qe.is_anonymous_author)
            {
                let pid = qe
                    .user_id
                    .and_then(|u| ec.topic_participants_by_user.get(&u).copied());
                match pid {
                    Some(pid) => {
                        let b36 = base36(pid as u64);
                        let sn = if qe.user_id == Some(uid.0) {
                            "current_user".to_string()
                        } else {
                            b36.clone()
                        };
                        let mut am = Map::new();
                        am.insert("shortName".into(), Value::String(sn));
                        am.insert("id".into(), Value::String(b36));
                        add_typename(&mut am, with_typename, "AnonymousUser");
                        Value::Object(am)
                    }
                    None => Value::Null,
                }
            } else {
                Value::Null
            };
            let mut qm = Map::new();
            qm.insert("_id".into(), Value::String(qe.id.to_string()));
            qm.insert(
                "createdAt".into(),
                Value::String(iso8601_utc(qe.created_at)),
            );
            qm.insert("message".into(), q_msg);
            qm.insert("author".into(), short_user(qe.user_id, true));
            qm.insert("anonymousAuthor".into(), q_anon);
            qm.insert("editor".into(), short_user(qe.editor_id, false));
            qm.insert("deleted".into(), Value::Bool(qe.deleted()));
            add_typename(&mut qm, with_typename, "DiscussionEntry");
            Value::Object(qm)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // `discussionEntryVersions`
    let versions_val =
        if !entry.deleted() && (viewer_is_instructor_or_admin || entry.user_id == Some(uid.0)) {
            let arr: Vec<Value> = ec
                .versions
                .get(&entry.id)
                .map(|vs| {
                    vs.iter()
                        .rev()
                        .map(|v| {
                            let mut vm = Map::new();
                            vm.insert("_id".into(), Value::String(v.id.to_string()));
                            vm.insert(
                                "id".into(),
                                Value::String(encode_relay_id("DiscussionEntryVersion", v.id)),
                            );
                            vm.insert("version".into(), json!(v.version.unwrap_or(0)));
                            vm.insert(
                                "message".into(),
                                Value::String(v.message.clone().unwrap_or_default()),
                            );
                            vm.insert("updatedAt".into(), Value::String(iso8601_utc(v.updated_at)));
                            vm.insert("createdAt".into(), Value::String(iso8601_utc(v.created_at)));
                            add_typename(&mut vm, with_typename, "DiscussionEntryVersion");
                            Value::Object(vm)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Value::Array(arr)
        } else {
            Value::Null
        };

    // `reportTypeCounts`
    let report_counts_val = if viewer_is_instructor_or_admin && !entry.deleted() {
        let (inapp, off, other) = ec
            .report_counts
            .get(&entry.id)
            .copied()
            .unwrap_or((0, 0, 0));
        let mut rm = Map::new();
        rm.insert("inappropriateCount".into(), json!(inapp));
        rm.insert("offensiveCount".into(), json!(off));
        rm.insert("otherCount".into(), json!(other));
        rm.insert("total".into(), json!(inapp + off + other));
        add_typename(&mut rm, with_typename, "DiscussionEntryReportTypeCounts");
        Value::Object(rm)
    } else {
        Value::Null
    };

    let mut m = Map::new();
    m.insert(
        "id".into(),
        Value::String(encode_relay_id("DiscussionEntry", entry.id)),
    );
    m.insert("_id".into(), Value::String(entry.id.to_string()));
    m.insert(
        "createdAt".into(),
        Value::String(iso8601_utc(entry.created_at)),
    );
    m.insert(
        "updatedAt".into(),
        Value::String(iso8601_utc(entry.updated_at)),
    );
    m.insert("editedAt".into(), opt_iso8601_utc(entry.edited_at));
    m.insert("deleted".into(), Value::Bool(entry.deleted()));
    m.insert("message".into(), msg);
    m.insert(
        "ratingCount".into(),
        entry.rating_count.map_or(Value::Null, |v| json!(v)),
    );
    m.insert(
        "ratingSum".into(),
        entry.rating_sum.map_or(Value::Null, |v| json!(v)),
    );
    m.insert(
        "subentriesCount".into(),
        ec.subentries_counts
            .get(&entry.id)
            .copied()
            .filter(|&c| c > 0)
            .map_or(Value::Null, |c| json!(c)),
    );
    m.insert(
        "pinType".into(),
        entry
            .pin_type
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    m.insert("pinnedBy".into(), pinned_by_val);
    m.insert("editor".into(), editor_val);
    m.insert("author".into(), author_val);
    m.insert("attachment".into(), attachment_val);
    m.insert("entryParticipant".into(), ep_val);
    m.insert("rootEntryParticipantCounts".into(), root_counts_val);
    m.insert("lastReply".into(), last_reply_val);
    m.insert("permissions".into(), perms_val);
    m.insert(
        "rootEntryId".into(),
        entry
            .root_entry_id
            .map_or(Value::Null, |id| Value::String(id.to_string())),
    );
    m.insert(
        "parentId".into(),
        entry
            .parent_id
            .map_or(Value::Null, |id| Value::String(id.to_string())),
    );
    m.insert("quotedEntry".into(), quoted_val);
    m.insert("discussionEntryVersions".into(), versions_val);
    m.insert("reportTypeCounts".into(), report_counts_val);
    m.insert(
        "depth".into(),
        entry.depth.map_or(Value::Null, |d| json!(d)),
    );
    // In Apollo `addTypenameToDocument`, `__typename` is appended to `fragment DiscussionEntry`
    // right after `depth`, before outer query fields (`anonymousAuthor`, `discussionSubentriesConnection`).
    add_typename(&mut m, with_typename, "DiscussionEntry");
    if include_anonymous_author_field {
        let anon_val = if topic.anonymous_state.as_deref() == Some("full_anonymity")
            || (topic.anonymous_state.as_deref() == Some("partial_anonymity")
                && entry.is_anonymous_author)
        {
            let pid = entry
                .user_id
                .and_then(|u| ec.topic_participants_by_user.get(&u).copied());
            serialize_anonymous_author(pid, entry.user_id, uid.0, with_typename)
        } else {
            Value::Null
        };
        m.insert("anonymousAuthor".into(), anon_val);
    }
    Ok(Value::Object(m))
}

// ============================================================================
// Shared Override & Assignment serializers
// ============================================================================

async fn serialize_post_assignment_overrides(
    pool: &canvas_db::PgPool,
    overrides: &[ddb::AssignmentOverrideFullRow],
    with_typename: bool,
) -> Result<Vec<Value>, Fallback> {
    if overrides.is_empty() {
        return Ok(Vec::new());
    }
    let ov_ids: Vec<i64> = overrides.iter().map(|o| o.id).collect();
    let adhoc_map = ddb::override_student_ids(pool, &ov_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut student_ids: Vec<i64> = Vec::new();
    let mut group_ids: Vec<i64> = Vec::new();
    for o in overrides {
        if o.set_type == "ADHOC" {
            if let Some(uids) = adhoc_map.get(&o.id) {
                student_ids.extend(uids.iter().copied());
            }
        } else if o.set_type == "Group" {
            if let Some(gid) = o.set_id {
                group_ids.push(gid);
            }
        }
    }
    let users = ddb::users_by_ids(pool, &student_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let groups = ddb::groups_by_ids_with_counts(pool, &group_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let mut nodes = Vec::with_capacity(overrides.len());
    for o in overrides {
        let set_val = match o.set_type.as_str() {
            "ADHOC" => {
                let stus: Vec<Value> = adhoc_map
                    .get(&o.id)
                    .map(|uids| {
                        uids.iter()
                            .filter_map(|uid| users.get(uid))
                            .map(|u| {
                                let mut um = Map::new();
                                um.insert("shortName".into(), user_short_name(u));
                                add_typename(&mut um, with_typename, "User");
                                Value::Object(um)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut sm = Map::new();
                sm.insert("students".into(), Value::Array(stus));
                add_typename(&mut sm, with_typename, "AdhocStudents");
                Value::Object(sm)
            }
            "Group" => match o.set_id.and_then(|gid| groups.get(&gid)) {
                Some(g) => {
                    let mut gm = Map::new();
                    gm.insert("id".into(), Value::String(encode_relay_id("Group", g.id)));
                    gm.insert("_id".into(), Value::String(g.id.to_string()));
                    gm.insert(
                        "name".into(),
                        g.name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    gm.insert("userCount".into(), json!(g.members_count));
                    add_typename(&mut gm, with_typename, "Group");
                    Value::Object(gm)
                }
                None => Value::Null,
            },
            "CourseSection" => {
                let mut sm = Map::new();
                add_typename(&mut sm, with_typename, "Section");
                Value::Object(sm)
            }
            "Course" => {
                let mut cm = Map::new();
                add_typename(&mut cm, with_typename, "Course");
                Value::Object(cm)
            }
            "Noop" => {
                let mut nm = Map::new();
                add_typename(&mut nm, with_typename, "Noop");
                Value::Object(nm)
            }
            _ => Value::Null,
        };
        let mut om = Map::new();
        om.insert(
            "id".into(),
            Value::String(encode_relay_id("AssignmentOverride", o.id)),
        );
        om.insert("_id".into(), Value::String(o.id.to_string()));
        om.insert("dueAt".into(), opt_iso8601_utc(o.due_at));
        om.insert("lockAt".into(), opt_iso8601_utc(o.lock_at));
        om.insert("unlockAt".into(), opt_iso8601_utc(o.unlock_at));
        om.insert(
            "title".into(),
            o.title
                .as_ref()
                .map_or(Value::Null, |s| Value::String(s.clone())),
        );
        om.insert("set".into(), set_val);
        add_typename(&mut om, with_typename, "AssignmentOverride");
        nodes.push(Value::Object(om));
    }
    Ok(nodes)
}

async fn serialize_edit_overrides(
    pool: &canvas_db::PgPool,
    overrides: &[ddb::AssignmentOverrideFullRow],
    course: Option<&ddb::CourseMetaRow>,
    with_typename: bool,
) -> Result<Vec<Value>, Fallback> {
    if overrides.is_empty() {
        return Ok(Vec::new());
    }
    let ov_ids: Vec<i64> = overrides
        .iter()
        .filter(|o| o.id > 0)
        .map(|o| o.id)
        .collect();
    let adhoc_map = ddb::override_student_ids(pool, &ov_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let mut student_ids: Vec<i64> = Vec::new();
    let mut section_ids: Vec<i64> = Vec::new();
    let mut group_ids: Vec<i64> = Vec::new();
    let mut module_ids: Vec<i64> = Vec::new();
    for o in overrides {
        if let Some(mid) = o.context_module_id {
            module_ids.push(mid);
        }
        match o.set_type.as_str() {
            "ADHOC" => {
                if let Some(uids) = adhoc_map.get(&o.id) {
                    student_ids.extend(uids.iter().copied());
                }
            }
            "CourseSection" => {
                if let Some(sid) = o.set_id {
                    section_ids.push(sid);
                }
            }
            "Group" => {
                if let Some(gid) = o.set_id {
                    group_ids.push(gid);
                }
            }
            _ => {}
        }
    }
    let users = ddb::users_by_ids(pool, &student_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let sections = ddb::course_sections_by_ids(pool, &section_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let groups = ddb::groups_by_ids_with_counts(pool, &group_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let modules = ddb::context_modules_by_ids(pool, &module_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let mut nodes = Vec::with_capacity(overrides.len());
    for o in overrides {
        let cm_val = match o.context_module_id.and_then(|mid| modules.get(&mid)) {
            Some(cm) => {
                let mut cmm = Map::new();
                cmm.insert("_id".into(), Value::String(cm.id.to_string()));
                cmm.insert("id".into(), Value::String(encode_relay_id("Module", cm.id)));
                cmm.insert(
                    "name".into(),
                    cm.name
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                add_typename(&mut cmm, with_typename, "Module");
                Value::Object(cmm)
            }
            None => Value::Null,
        };

        let set_val = match o.set_type.as_str() {
            "ADHOC" => {
                let stus: Vec<Value> = adhoc_map
                    .get(&o.id)
                    .map(|uids| {
                        uids.iter()
                            .filter_map(|uid| users.get(uid))
                            .map(|u| {
                                let mut um = Map::new();
                                um.insert("_id".into(), Value::String(u.id.to_string()));
                                um.insert(
                                    "id".into(),
                                    Value::String(encode_relay_id("User", u.id)),
                                );
                                um.insert(
                                    "name".into(),
                                    u.name
                                        .as_ref()
                                        .map_or(Value::Null, |s| Value::String(s.clone())),
                                );
                                add_typename(&mut um, with_typename, "User");
                                Value::Object(um)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut sm = Map::new();
                sm.insert("__typename".into(), Value::String("AdhocStudents".into()));
                sm.insert("students".into(), Value::Array(stus));
                Value::Object(sm)
            }
            "Course" => match course {
                Some(c) => {
                    let mut cm = Map::new();
                    cm.insert("__typename".into(), Value::String("Course".into()));
                    cm.insert("id".into(), Value::String(encode_relay_id("Course", c.id)));
                    cm.insert(
                        "name".into(),
                        c.name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    cm.insert("_id".into(), Value::String(c.id.to_string()));
                    Value::Object(cm)
                }
                None => Value::Null,
            },
            "CourseSection" => match o.set_id.and_then(|sid| sections.get(&sid)) {
                Some(s) => {
                    let mut sm = Map::new();
                    sm.insert("__typename".into(), Value::String("Section".into()));
                    sm.insert("id".into(), Value::String(encode_relay_id("Section", s.id)));
                    sm.insert("_id".into(), Value::String(s.id.to_string()));
                    sm.insert("name".into(), Value::String(s.name.clone()));
                    Value::Object(sm)
                }
                None => Value::Null,
            },
            "Noop" => {
                let mut nm = Map::new();
                nm.insert("__typename".into(), Value::String("Noop".into()));
                nm.insert(
                    "_id".into(),
                    Value::String(o.set_id.unwrap_or(0).to_string()),
                );
                Value::Object(nm)
            }
            "Group" => match o.set_id.and_then(|gid| groups.get(&gid)) {
                Some(g) => {
                    let mut gm = Map::new();
                    gm.insert("id".into(), Value::String(encode_relay_id("Group", g.id)));
                    gm.insert(
                        "name".into(),
                        g.name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    gm.insert(
                        "nonCollaborative".into(),
                        g.non_collaborative.map_or(Value::Null, Value::Bool),
                    );
                    gm.insert("_id".into(), Value::String(g.id.to_string()));
                    add_typename(&mut gm, with_typename, "Group");
                    Value::Object(gm)
                }
                None => Value::Null,
            },
            _ => Value::Null,
        };

        let mut om = Map::new();
        if o.id > 0 {
            om.insert("_id".into(), Value::String(o.id.to_string()));
            om.insert(
                "id".into(),
                Value::String(encode_relay_id("AssignmentOverride", o.id)),
            );
        } else {
            // Non-persisted dummy override from DiscussionTopicSectionVisibility
            om.insert("_id".into(), Value::Null);
            om.insert("id".into(), Value::Null);
        }
        om.insert("dueAt".into(), opt_iso8601_utc(o.due_at));
        om.insert("lockAt".into(), opt_iso8601_utc(o.lock_at));
        om.insert("unlockAt".into(), opt_iso8601_utc(o.unlock_at));
        om.insert("unassignItem".into(), Value::Bool(o.unassign_item));
        om.insert("contextModule".into(), cm_val);
        om.insert("set".into(), set_val);
        add_typename(&mut om, with_typename, "AssignmentOverride");
        nodes.push(Value::Object(om));
    }
    Ok(nodes)
}

pub(super) fn compute_submission_status(s: &ddb::SubAssignmentSubmissionRow) -> &'static str {
    // Check `cached_tardiness` / `late_policy_status` / `workflow_state`
    if s.cached_tardiness.as_deref() == Some("missing")
        || s.late_policy_status.as_deref() == Some("missing")
    {
        return "missing";
    }
    if s.cached_tardiness.as_deref() == Some("late")
        || s.late_policy_status.as_deref() == Some("late")
    {
        return "late";
    }
    if s.workflow_state == "submitted"
        || s.workflow_state == "graded"
        || s.workflow_state == "pending_review"
        || s.submission_type.is_some()
    {
        "submitted"
    } else {
        "unsubmitted"
    }
}

fn serialize_section(s: &ddb::CourseSectionFullRow, user_count: i64, with_typename: bool) -> Value {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(s.id.to_string()));
    m.insert("createdAt".into(), Value::String(iso8601_utc(s.created_at)));
    m.insert("id".into(), Value::String(encode_relay_id("Section", s.id)));
    m.insert("name".into(), Value::String(s.name.clone()));
    m.insert("updatedAt".into(), Value::String(iso8601_utc(s.updated_at)));
    m.insert("userCount".into(), json!(user_count));
    add_typename(&mut m, with_typename, "Section");
    Value::Object(m)
}

fn serialize_post_group(g: &ddb::GroupWithCountRow, with_typename: bool) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::String(encode_relay_id("Group", g.id)));
    m.insert("_id".into(), Value::String(g.id.to_string()));
    m.insert(
        "name".into(),
        g.name
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    m.insert("userCount".into(), json!(g.members_count));
    add_typename(&mut m, with_typename, "Group");
    Value::Object(m)
}

fn serialize_post_group_set(
    cat: &ddb::GroupCategoryInfoRow,
    groups: &[ddb::GroupWithCountRow],
    user_group_ids: &HashSet<i64>,
    include_groups_list: bool,
    can_manage_groups: bool,
    with_typename: bool,
) -> Value {
    let current_group = groups
        .iter()
        .find(|g| user_group_ids.contains(&g.id))
        .map_or(Value::Null, |g| serialize_post_group(g, with_typename));

    let mut m = Map::new();
    m.insert(
        "id".into(),
        Value::String(encode_relay_id("GroupSet", cat.id)),
    );
    m.insert("_id".into(), Value::String(cat.id.to_string()));
    m.insert(
        "name".into(),
        cat.name
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    m.insert("currentGroup".into(), current_group);
    add_typename(&mut m, with_typename, "GroupSet");
    if include_groups_list {
        let groups_val = if can_manage_groups {
            Value::Array(
                groups
                    .iter()
                    .map(|g| serialize_post_group(g, with_typename))
                    .collect(),
            )
        } else {
            Value::Null
        };
        m.insert("groups".into(), groups_val);
    }
    Value::Object(m)
}

// ============================================================================
// 1. GetDiscussionQuery (350 cp4 reqs)
// ============================================================================

async fn get_discussion_query(
    req: &GqlRequest,
    with_typename: bool,
    include_pinned_entries: bool,
) -> Outcome {
    match discussion_node(req, &req.variables, with_typename, include_pinned_entries).await? {
        Some(dm) => {
            let mut data = Map::new();
            data.insert("legacyNode".into(), Value::Object(dm));
            Ok(req.call.json(data_response(data)))
        }
        None => null_legacy_node(req),
    }
}

/// `GetDiscussionQuery`'s `legacyNode(type: Discussion)` for `vars`, or
/// `None` where Rails returns a null node (unreadable or deleted).
pub(super) async fn discussion_node(
    req: &GqlRequest,
    vars: &Map<String, Value>,
    with_typename: bool,
    include_pinned_entries: bool,
) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some(raw_id) = var_id(vars, "discussionID") else {
        return Err(Fallback("graphql: missing discussionID variable"));
    };
    let Some(per_page) = var_i64(vars, "perPage") else {
        return Err(Fallback("graphql: missing perPage variable"));
    };
    if per_page <= 0 {
        return Err(Fallback("graphql: non-positive perPage"));
    }

    let page_cursor = var_str(vars, "page");
    let search_term = var_str(vars, "searchTerm").filter(|s| !s.is_empty());
    let root_entries_only = var_bool(vars, "rootEntries").unwrap_or(false);
    let filter = var_str(vars, "filter");
    let unread_before = var_str(vars, "unreadBefore").filter(|s| !s.is_empty());
    let user_search_id = match var_str(vars, "userSearchId") {
        Some(s) if !s.is_empty() => match s.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => return Err(Fallback("graphql: non-integer userSearchId")),
        },
        _ => None,
    };

    if filter == Some("drafts") {
        return Err(Fallback("graphql: GetDiscussionQuery drafts filter"));
    }

    let Some(topic_id) = parse_legacy_id(&raw_id) else {
        return Ok(None);
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = ddb::find_topic(pool, topic_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion not found"));
    };
    if topic.workflow_state == "deleted" {
        return Ok(None);
    }

    let ctx = resolve_topic_context(pool, &topic).await?;
    check_utc_timezones(pool, req.user_id, &ctx).await?;

    // Load root topic if this is a group child topic
    let root_topic = if let Some(rt_id) = topic.root_topic_id {
        ddb::find_topic(pool, rt_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };

    // Load assignment & checkpoints if graded
    let effective_assignment_id = topic
        .assignment_id
        .or_else(|| root_topic.as_ref().and_then(|rt| rt.assignment_id));
    let assignment = if let Some(aid) = effective_assignment_id {
        ddb::find_assignment_for_discussion(pool, aid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };
    let checkpoints = if let Some(asgn) = &assignment {
        if asgn.has_sub_assignments {
            ddb::sub_assignments_for_parent(pool, asgn.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    // Load policy facts for topic (and root topic, assignment, course/group)
    let mut topic_ids_for_policy = vec![topic.id];
    if let Some(rt) = &root_topic {
        topic_ids_for_policy.push(rt.id);
    }
    let mut asgn_ids_for_policy = Vec::new();
    if let Some(asgn) = &assignment {
        asgn_ids_for_policy.push(asgn.id);
        asgn_ids_for_policy.extend(checkpoints.iter().map(|c| c.id));
    }

    // Load initial entries (needed to evaluate entry permissions in the same policy pass!)
    let mut topic_participant_opt = ddb::find_topic_participant(pool, topic.id, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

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

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    // First settle topic-level `read` and `read_as_admin` BEFORE loading entries or creating participant!
    let cw_scope_topic = CourseworkScope {
        discussion_topics: topic_ids_for_policy.clone(),
        assignments: asgn_ids_for_policy.clone(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope_topic)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let (can_read, can_read_as_admin, course_paces_enabled, topic_dates, root_dates) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(dt) = facts.coursework.discussion_topics.get(&topic.id) else {
                return (false, false, false, None, None);
            };
            let uid = Some(UserId(req.user_id));
            let r = p.grants(dt, uid, "read");
            let ra = p.grants(dt, uid, "read_as_admin");
            let paced = ctx.course.as_ref().is_some_and(|c| {
                facts.courses[&CourseId(c.id)]
                    .settings
                    .truthy("enable_course_paces")
            });
            let td = if ra {
                None
            } else {
                Some(p.topic_overridden_dates(dt, uid))
            };
            let rd = if ra {
                None
            } else {
                root_topic.as_ref().and_then(|rt| {
                    facts
                        .coursework
                        .discussion_topics
                        .get(&rt.id)
                        .map(|rdt| p.topic_overridden_dates(rdt, uid))
                })
            };
            (r, ra, paced, td, rd)
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !can_read {
        return Ok(None);
    }

    // Evaluate `DiscussionTopic#locked_for?(current_user, check_policies: true)`.
    let lock_info = compute_topic_lock_info(
        pool,
        &topic,
        root_topic.as_ref(),
        assignment.as_ref(),
        topic_dates,
        root_dates,
        course_paces_enabled,
        can_read_as_admin,
        now,
    )
    .await?;
    let available_for_user = lock_info.as_ref().is_none_or(|li| li.unlock_at.is_none());
    let lock_information_str = lock_info
        .as_ref()
        .map(|li| format_topic_lock_explanation(li, ctx.course.as_ref().map(|c| c.id), now));
    let lock_information_val = lock_information_str
        .as_ref()
        .map_or(Value::Null, |s| Value::String(s.clone()));

    // Check topic message safety early before any DB write (like creating participant).
    let topic_message_val = if lock_info
        .as_ref()
        .is_some_and(|li| li.can_view != Some(true))
    {
        lock_information_val.clone()
    } else {
        topic_message(req, topic.id, topic.message.as_deref(), &topic.context_type, topic.context_id).await?
    };

    // Compute `initialPostRequiredForCurrentUser` & `subscriptionHold`
    let initial_post_required =
        compute_initial_post_required(pool, &topic, &ctx, req.user_id, can_read_as_admin).await?;
    let sub_hold =
        compute_subscription_hold(pool, &topic, req.user_id, initial_post_required).await?;

    // `entryCounts` for this topic
    let topic_counts_map = ddb::entry_counts_for_topics(pool, &[topic.id], req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let (topic_replies_count, topic_unread_count) =
        topic_counts_map.get(&topic.id).copied().unwrap_or((0, 0));

    // Resolve `sort_order_for_user`
    let sort_order_str: &str = if topic.sort_order_locked {
        topic.sort_order.as_str()
    } else {
        match topic_participant_opt
            .as_ref()
            .map(|tp| tp.sort_order.as_str())
        {
            Some("asc") => "asc",
            Some("desc") => "desc",
            Some("inherit") => topic.sort_order.as_str(),
            // When participant didn't exist yet, `update_or_create_participant` creates one
            // with `sort_order: "inherit"`, so `sort_order_for_user` resolves to `topic.sort_order`
            // AFTER `participant` is resolved, OR before if `discussionEntriesConnection` runs first.
            // Wait: in `GetDiscussionQuery`, `...Discussion` (which includes `participant`) runs
            // before `discussionEntriesConnection`, OR if `participant` is created with `inherit`,
            // `topic.sort_order` is used!
            None => topic.sort_order.as_str(),
            _ => "desc",
        }
    };
    let sort_asc = sort_order_str == "asc";

    // Fetch entries and filter them for `discussionEntriesConnection`, `entriesTotalPages`, `searchEntryCount`
    let all_entries = if initial_post_required || !available_for_user {
        Vec::new()
    } else {
        ddb::all_entries_for_topic(pool, topic.id, sort_asc)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    };

    // Preload entry participants & author names if needed for `unread` or `searchTerm` filters
    let filter_entry_ids: Vec<i64> = all_entries.iter().map(|e| e.id).collect();
    let filter_eps = if filter == Some("unread") {
        ddb::entry_participants_for_user(pool, &filter_entry_ids, req.user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let search_users = if search_term.is_some() && !topic.anonymous() {
        let uids: Vec<i64> = all_entries.iter().filter_map(|e| e.user_id).collect();
        ddb::users_by_ids(pool, &uids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };

    let unread_before_dt: Option<NaiveDateTime> = if filter == Some("unread") {
        match unread_before {
            Some(s) => {
                let dt = DateTime::parse_from_rfc3339(s)
                    .map(|d| d.naive_utc())
                    .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
                    .map_err(|_| Fallback("graphql: unparseable unreadBefore"))?;
                Some(dt)
            }
            None => None,
        }
    } else {
        None
    };

    let filter_entries = |root_only: bool,
                          use_unread_before: bool,
                          use_user_search: bool|
     -> Vec<&ddb::DiscussionEntryFullRow> {
        let cutoff_default =
            NaiveDateTime::parse_from_str("2022-10-28 00:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let search_lower = search_term.map(|s| s.to_lowercase());
        all_entries
            .iter()
            .filter(|e| {
                if root_only && e.parent_id.is_some() {
                    return false;
                }
                if let Some(ref needle) = search_lower {
                    if e.deleted() {
                        return false;
                    }
                    let msg_match = e
                        .message
                        .as_deref()
                        .is_some_and(|m| m.to_lowercase().contains(needle));
                    let user_match = if !topic.anonymous() {
                        e.user_id
                            .and_then(|uid| search_users.get(&uid))
                            .and_then(|u| u.name.as_deref())
                            .is_some_and(|n| n.to_lowercase().contains(needle))
                    } else {
                        false
                    };
                    if !msg_match && !user_match {
                        return false;
                    }
                }
                if filter == Some("unread") {
                    if e.deleted() {
                        return false;
                    }
                    let cutoff_opt = if use_unread_before {
                        unread_before_dt
                    } else {
                        None
                    };
                    let is_unread = match filter_eps.get(&e.id) {
                        None => true,
                        Some(ep) => {
                            ep.workflow_state == "unread"
                                || (ep.workflow_state == "read"
                                    && cutoff_opt.is_some_and(|cutoff| {
                                        ep.read_at.unwrap_or(cutoff_default) >= cutoff
                                    }))
                        }
                    };
                    if !is_unread {
                        return false;
                    }
                } else if filter == Some("deleted") && !e.deleted() {
                    return false;
                }
                if use_user_search {
                    if let Some(uid) = user_search_id {
                        if e.user_id != Some(uid) {
                            return false;
                        }
                    }
                }
                true
            })
            .collect()
    };

    let conn_entries = filter_entries(root_entries_only, true, true);
    let total_pages_entries = filter_entries(root_entries_only, true, false);
    let search_count_entries = filter_entries(false, false, false);

    let entries_total_pages =
        ((total_pages_entries.len() as f64) / (per_page as f64)).ceil() as i64;
    let search_entry_count = search_count_entries.len() as i64;

    let page = paginate_connection(
        &conn_entries,
        Some(per_page),
        page_cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let page_entries: Vec<&ddb::DiscussionEntryFullRow> =
        page.edges.iter().map(|(_, e)| **e).collect();

    // Pinned entries (only if `include_pinned_entries` and feature enabled)
    let pinned_entries = if include_pinned_entries {
        let pin_enabled = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                if let Some(c) = &ctx.course {
                    p.feature_enabled(AccountId(c.account_id), "discussion_pin_post")
                } else {
                    p.feature_enabled(AccountId(ctx.root_account_id), "discussion_pin_post")
                }
            })
            .await
            .map_err(|_| Fallback("graphql: flag eval error"))?;
        if pin_enabled {
            ddb::pinned_entries_for_topic(pool, topic.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    // Load entry policy facts for all entries we will serialize!
    let mut serialize_entries: Vec<&ddb::DiscussionEntryFullRow> = Vec::new();
    let mut seen_eids: HashSet<i64> = HashSet::new();
    for e in page_entries.iter().copied().chain(pinned_entries.iter()) {
        if seen_eids.insert(e.id) {
            serialize_entries.push(e);
        }
    }
    if !serialize_entries.is_empty() {
        let cw_entries = CourseworkScope {
            discussion_entries: serialize_entries.iter().map(|e| e.id).collect(),
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw_entries)
            .await
            .map_err(|_| Fallback("graphql: entry policy load error"))?;
    }

    // Load extra metadata for topic serialization
    let mut extra_user_ids: Vec<i64> = Vec::new();
    if let Some(u) = topic.user_id {
        extra_user_ids.push(u);
    }
    if let Some(u) = topic.editor_id {
        extra_user_ids.push(u);
    }
    let mut extra_att_ids: Vec<i64> = Vec::new();
    if let Some(a) = topic.attachment_id {
        extra_att_ids.push(a);
    }

    // Check if viewer is instructor or admin (for versions / reportTypeCounts / courseSections / overrides)
    let viewer_roles = if let Some(c) = &ctx.course {
        ddb::course_roles_for_users(pool, c.id, &[req.user_id], false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let viewer_is_instructor = is_instructor_role(viewer_roles.get(&req.user_id));

    let (
        viewer_is_ctx_admin,
        can_update_course,
        can_manage_groups,
        can_manage_assignments,
        restrict_quant_data,
        disc_checkpoints_enabled,
        disable_uuid_verifier,
        _file_assoc_access,
        course_files_admin,
        group_files_admin,
        cond_release_enabled,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let ctx_admin = match dt.context {
                TopicContext::Course(cid) => {
                    p.grants(&facts.courses[&cid], Some(uid), "read_as_admin")
                }
                TopicContext::Group(gid) => facts
                    .group_facts
                    .groups
                    .get(&gid)
                    .is_some_and(|g| p.grants(g, Some(uid), "read_as_admin")),
                TopicContext::Other => false,
            };
            let upd_course = ctx
                .course
                .as_ref()
                .is_some_and(|c| p.grants(&facts.courses[&CourseId(c.id)], Some(uid), "update"));
            let mg_groups = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "manage_groups_add")
                    || p.grants(cf, Some(uid), "manage_groups_delete")
                    || p.grants(cf, Some(uid), "manage_groups_manage")
            });
            let mg_asgns = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "manage_assignments_add")
                    || p.grants(cf, Some(uid), "manage_assignments_edit")
                    || p.grants(cf, Some(uid), "manage_assignments_delete")
            });
            let rqd = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                let root_rqd = p
                    .feature_enabled(AccountId(c.root_account_id), "restrict_quantitative_data")
                    && p.inherited_setting(
                        AccountId(c.account_id),
                        "restrict_quantitative_data",
                        false,
                    )
                    .0;
                let course_rqd = cf.settings.truthy("restrict_quantitative_data");
                if !(root_rqd || course_rqd) {
                    return false;
                }
                let is_acct_admin =
                    p.grants(p.account(AccountId(c.account_id)), Some(uid), "manage");
                let has_extra = p.grants(cf, Some(uid), "read_as_admin")
                    || p.grants(cf, Some(uid), "manage_grades")
                    || mg_asgns
                    || p.grants(cf, Some(uid), "manage_course_content_add")
                    || p.grants(cf, Some(uid), "manage_course_content_edit")
                    || p.grants(cf, Some(uid), "manage_course_content_delete");
                !(is_acct_admin || has_extra)
            });
            let cp_enabled = ctx.course.as_ref().is_some_and(|c| {
                p.feature_enabled(AccountId(c.account_id), "discussion_checkpoints")
            });
            let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
            let disable_ver = p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
            let file_assoc = p.feature_enabled(domain_aid, "file_association_access_conversation")
                || p.feature_enabled(domain_aid, "file_association_access");
            let c_fadmin = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "read_as_admin")
                    || p.grants(cf, Some(uid), "manage_files_add")
            });
            let g_fadmin = ctx.group.as_ref().is_some_and(|g| {
                facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                    p.grants(gf, Some(uid), "read_as_admin")
                        || p.grants(gf, Some(uid), "manage_files_add")
                })
            });
            let cond_rel = course_conditional_release(&facts, ctx.course.as_ref().map(|c| c.id));
            (
                ctx_admin,
                upd_course,
                mg_groups,
                mg_asgns,
                rqd,
                cp_enabled,
                disable_ver,
                file_assoc,
                c_fadmin,
                g_fadmin,
                cond_rel,
            )
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    let cond_release_enabled =
        cond_release_enabled.ok_or(Fallback("graphql: discussion account conditional_release"))?;

    let viewer_is_instructor_or_admin = viewer_is_instructor || viewer_is_ctx_admin;
    let include_verifier = !disable_uuid_verifier;
    let att_rights = AttachmentAdminRights {
        course_admin: course_files_admin,
        group_admin: group_files_admin,
        user_id: req.user_id,
    };

    // Load entry serializer context (users, roles, attachments, participants, counts, versions, reports)
    let ec = load_entry_serializer_context(
        pool,
        &topic,
        &ctx,
        &serialize_entries,
        &extra_user_ids,
        &extra_att_ids,
        req.user_id,
        viewer_is_instructor_or_admin,
        &att_rights,
        now,
    )
    .await?;

    // Pre-validate topic attachment & assignment overrides before doing any participant write!
    let topic_att_val = match topic.attachment_id.and_then(|aid| ec.attachments.get(&aid)) {
        Some(att) => {
            let blocked = ec.attachment_blocked.get(&att.id).copied().unwrap_or(false);
            serialize_post_attachment(
                att,
                blocked,
                &req.call.origin,
                include_verifier,
                None,
                with_typename,
            )
        }
        None => Value::Null,
    };

    // Assignment serialization (if graded)
    let mut has_rubric = false;
    let assignment_val = if let Some(asgn) = &assignment {
        has_rubric = ddb::assignment_has_rubric(pool, asgn.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let mut all_aids = vec![asgn.id];
        for cp in &checkpoints {
            all_aids.push(cp.id);
        }
        let all_ovs = ddb::active_overrides_for_assignments(pool, &all_aids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let (asgn_mod_ids, _, asgn_has_mod_ov) =
            ddb::assignment_module_ids_without_overrides(pool, asgn.id, topic.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
        let mod_ovs = if asgn_has_mod_ov {
            ddb::active_overrides_for_modules(pool, &asgn_mod_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        };
        // For non-managers with overrides on the assignment or checkpoints, fall back so
        // `AssignmentOverrideApplicator` computes exact student-specific dates & overrides.
        // Students: `AssignmentOverrideApplicator` dates and
        // `overrides_for_assignment_and_user` from the policy port.
        let mut student_dates = None;
        let mut student_ov_ids: Option<Vec<i64>> = None;
        let mut student_cp: Option<HashMap<i64, (Vec<i64>, Option<NaiveDateTime>)>> = None;
        if (!all_ovs.is_empty() || !mod_ovs.is_empty())
            && !(can_read_as_admin || can_manage_assignments)
        {
            let me = Some(UserId(req.user_id));
            let cp_ids: Vec<i64> = checkpoints.iter().map(|c| c.id).collect();
            let cp_res: Option<Vec<(Vec<i64>, Option<NaiveDateTime>)>> = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    cp_ids
                        .iter()
                        .map(|id| {
                            facts.coursework.assignments.get(id).map(|a| {
                                (p.assignment_overrides_for_user(a, me), p.assignment_overridden_dates(a, me).2)
                            })
                        })
                        .collect()
                })
                .await
                .map_err(|_| Fallback("graphql: policy settle error"))?;
            let Some(cp_res) = cp_res else {
                return Err(Fallback("graphql: GetDiscussionQuery student checkpoint overrides"));
            };
            if cp_res.iter().any(|(ids, _)| ids.len() > 1) {
                return Err(Fallback("graphql: GetDiscussionQuery several student overrides"));
            }
            student_cp = Some(cp_ids.into_iter().zip(cp_res).collect::<HashMap<_, _>>());
            let (ids, dates) = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    match facts.coursework.assignments.get(&asgn.id) {
                        Some(a) => (
                            Some(p.assignment_overrides_for_user(a, me)),
                            Some(p.assignment_overridden_dates(a, me)),
                        ),
                        None => (None, None),
                    }
                })
                .await
                .map_err(|_| Fallback("graphql: policy settle error"))?;
            let (Some(ids), Some(dates)) = (ids, dates) else {
                return Err(Fallback("graphql: GetDiscussionQuery student assignment overrides"));
            };
            // Section and group overrides are loaded with no ORDER BY.
            if ids.len() > 1 {
                return Err(Fallback("graphql: GetDiscussionQuery several student overrides"));
            }
            student_dates = Some(dates);
            student_ov_ids = Some(ids);
        }
        let main_direct: Vec<ddb::AssignmentOverrideFullRow> = all_ovs
            .iter()
            .filter(|o| o.assignment_id == Some(asgn.id))
            .cloned()
            .collect();
        let main_ovs = match &student_ov_ids {
            Some(ids) => ids
                .iter()
                .filter_map(|id| all_ovs.iter().chain(mod_ovs.iter()).find(|o| o.id == *id).cloned())
                .collect(),
            None => merge_admin_overrides(&main_direct, &mod_ovs, cond_release_enabled),
        };
        if student_ov_ids.as_ref().is_some_and(|ids| ids.len() != main_ovs.len()) {
            return Err(Fallback("graphql: GetDiscussionQuery student override rows"));
        }
        let main_ov_nodes =
            serialize_post_assignment_overrides(pool, &main_ovs, with_typename).await?;
        let mut ov_conn = Map::new();
        ov_conn.insert("nodes".into(), Value::Array(main_ov_nodes));
        add_typename(&mut ov_conn, with_typename, "AssignmentOverrideConnection");

        let cp_val = if disc_checkpoints_enabled {
            let mut cp_arr = Vec::with_capacity(checkpoints.len());
            for cp in &checkpoints {
                let cp_direct: Vec<ddb::AssignmentOverrideFullRow> = all_ovs
                    .iter()
                    .filter(|o| o.assignment_id == Some(cp.id))
                    .cloned()
                    .collect();
                let (cp_ovs, cp_due_at) = match student_cp.as_ref().and_then(|m| m.get(&cp.id)) {
                    Some((ids, due)) => {
                        let rows: Vec<ddb::AssignmentOverrideFullRow> = ids
                            .iter()
                            .filter_map(|id| all_ovs.iter().chain(mod_ovs.iter()).find(|o| o.id == *id).cloned())
                            .collect();
                        if rows.len() != ids.len() {
                            return Err(Fallback("graphql: GetDiscussionQuery student override rows"));
                        }
                        (rows, *due)
                    }
                    None => {
                        let cp_ovs = merge_admin_overrides(&cp_direct, &mod_ovs, cond_release_enabled);
                        let due = compute_checkpoint_overridden_due_at(cp, &cp_ovs);
                        (cp_ovs, due)
                    }
                };
                let cp_ov_nodes =
                    serialize_post_assignment_overrides(pool, &cp_ovs, with_typename).await?;
                let mut cp_ov_conn = Map::new();
                cp_ov_conn.insert("nodes".into(), Value::Array(cp_ov_nodes));
                add_typename(
                    &mut cp_ov_conn,
                    with_typename,
                    "AssignmentOverrideConnection",
                );
                let mut cpm = Map::new();
                cpm.insert(
                    "name".into(),
                    cp.title
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                cpm.insert(
                    "tag".into(),
                    Value::String(cp.sub_assignment_tag.clone().unwrap_or_default()),
                );
                cpm.insert(
                    "pointsPossible".into(),
                    json!(cp.points_possible.unwrap_or(0.0)),
                );
                cpm.insert("dueAt".into(), opt_iso8601_utc(cp_due_at));
                cpm.insert(
                    "onlyVisibleToOverrides".into(),
                    Value::Bool(cp.only_visible_to_overrides),
                );
                cpm.insert("assignmentOverrides".into(), Value::Object(cp_ov_conn));
                add_typename(&mut cpm, with_typename, "Checkpoint");
                cp_arr.push(Value::Object(cpm));
            }
            Value::Array(cp_arr)
        } else {
            Value::Null
        };

        let sub_subs = if asgn.has_sub_assignments {
            ddb::sub_assignment_submissions_for_user(pool, asgn.id, req.user_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        };
        let sub_nodes: Vec<Value> = sub_subs
            .iter()
            .map(|s| {
                let mut sm = Map::new();
                sm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("Submission", s.id)),
                );
                sm.insert("_id".into(), Value::String(s.id.to_string()));
                sm.insert(
                    "submissionStatus".into(),
                    Value::String(compute_submission_status(s).to_string()),
                );
                sm.insert(
                    "subAssignmentTag".into(),
                    s.sub_assignment_tag
                        .as_ref()
                        .map_or(Value::Null, |t| Value::String(t.clone())),
                );
                sm.insert("cachedDueDate".into(), opt_iso8601_utc(s.cached_due_date));
                sm.insert("submittedAt".into(), opt_iso8601_utc(s.submitted_at));
                add_typename(&mut sm, with_typename, "Submission");
                Value::Object(sm)
            })
            .collect();
        let mut sub_conn = Map::new();
        sub_conn.insert("nodes".into(), Value::Array(sub_nodes));
        add_typename(&mut sub_conn, with_typename, "SubmissionConnection");

        let ars = if asgn.peer_reviews {
            if let Some(c) = &ctx.course {
                ddb::assessment_requests_for_assignment_and_user(pool, asgn.id, c.id, req.user_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let ar_arr: Vec<Value> = ars
            .iter()
            .map(|ar| {
                let mut um = Map::new();
                um.insert("_id".into(), Value::String(ar.user_id.to_string()));
                um.insert(
                    "displayName".into(),
                    ar.user_short_name
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                add_typename(&mut um, with_typename, "User");
                let mut arm = Map::new();
                arm.insert("_id".into(), Value::String(ar.id.to_string()));
                arm.insert(
                    "createdAt".into(),
                    Value::String(iso8601_utc(ar.created_at)),
                );
                arm.insert(
                    "updatedAt".into(),
                    Value::String(iso8601_utc(ar.updated_at)),
                );
                arm.insert("user".into(), Value::Object(um));
                arm.insert(
                    "workflowState".into(),
                    Value::String(ar.workflow_state.clone()),
                );
                add_typename(&mut arm, with_typename, "AssessmentRequest");
                Value::Object(arm)
            })
            .collect();

        let mut prm = Map::new();
        prm.insert("dueAt".into(), opt_iso8601_utc(asgn.peer_reviews_due_at));
        add_typename(&mut prm, with_typename, "PeerReviews");

        let mut am = Map::new();
        am.insert(
            "id".into(),
            Value::String(encode_relay_id("Assignment", asgn.id)),
        );
        am.insert("_id".into(), Value::String(asgn.id.to_string()));
        let (unlock_at, lock_at, due_at) =
            student_dates.unwrap_or((asgn.unlock_at, asgn.lock_at, asgn.due_at));
        am.insert("dueAt".into(), opt_iso8601_utc(due_at));
        am.insert("lockAt".into(), opt_iso8601_utc(lock_at));
        am.insert("unlockAt".into(), opt_iso8601_utc(unlock_at));
        am.insert(
            "onlyVisibleToOverrides".into(),
            Value::Bool(asgn.only_visible_to_overrides),
        );
        am.insert(
            "pointsPossible".into(),
            asgn.points_possible.map_or(Value::Null, |v| json!(v)),
        );
        am.insert(
            "restrictQuantitativeData".into(),
            Value::Bool(restrict_quant_data),
        );
        am.insert("assignmentOverrides".into(), Value::Object(ov_conn));
        am.insert("checkpoints".into(), cp_val);
        am.insert(
            "mySubAssignmentSubmissionsConnection".into(),
            Value::Object(sub_conn),
        );
        am.insert(
            "assessmentRequestsForCurrentUser".into(),
            Value::Array(ar_arr),
        );
        am.insert("peerReviews".into(), Value::Object(prm));
        add_typename(&mut am, with_typename, "Assignment");
        Value::Object(am)
    } else {
        Value::Null
    };

    // Pre-serialize entries BEFORE participant insert so any entry fallback aborts cleanly with zero DB writes!
    let mut entry_nodes = Vec::with_capacity(page_entries.len());
    let mut pinned_nodes = Vec::with_capacity(pinned_entries.len());

    // Author / editor on topic
    let course_id = ctx.course.as_ref().map(|c| c.id);
    let show_topic_user = |u_id: i64| -> bool {
        if !topic.anonymous() {
            return true;
        }
        if course_id.is_none() {
            return false;
        }
        is_instructor_role(ec.all_roles.get(&u_id))
            || (topic.anonymous_state.as_deref() == Some("partial_anonymity")
                && !topic.is_anonymous_author)
    };
    let topic_author_val = match topic.user_id {
        Some(u_id) if show_topic_user(u_id) => match ec.users.get(&u_id) {
            Some(u) => serialize_post_user(
                u,
                &req.call.origin,
                course_id,
                ctx.admin_group_id,
                ec.built_in_roles.get(&u_id),
                with_typename,
            )?,
            None => Value::Null,
        },
        _ => Value::Null,
    };
    let topic_editor_val = match topic.editor_id {
        Some(u_id) if show_topic_user(u_id) => match ec.users.get(&u_id) {
            Some(u) => serialize_post_user(
                u,
                &req.call.origin,
                course_id,
                None,
                ec.built_in_roles.get(&u_id),
                with_typename,
            )?,
            None => Value::Null,
        },
        _ => Value::Null,
    };

    // Evaluate all permissions and serialize entries using settled policy
    let editing_restricted = ddb::topic_has_master_course_restrictions(pool, topic.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let course_large_roster = if let Some(c) = &ctx.course {
        let cs = Settings::parse(c.settings.as_deref());
        let root_settings_raw = ddb::account_settings_by_id(pool, c.root_account_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let rs = Settings::parse(root_settings_raw.as_deref());
        cs.truthy("large_roster") || rs.truthy("large_course_rosters")
    } else {
        false
    };
    let course_concluded = ctx.course.as_ref().is_some_and(|c| {
        c.workflow_state == "completed" || c.conclude_at.is_some_and(|dt| dt < now)
    });

    let mut topic_perms_val = Value::Null;
    let mut root_topic_perms_val = Value::Null;
    let mut entry_err: Option<Fallback> = None;

    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);

            topic_perms_val = serialize_discussion_permissions(
                &p,
                &facts,
                uid,
                &TopicPermsInput {
                    topic: &topic,
                    ctx: &ctx,
                    assignment: assignment.as_ref(),
                    checkpoints: &checkpoints,
                    has_rubric,
                    editing_restricted,
                    course_large_roster,
                    course_concluded,
                },
                now,
                with_typename,
            );

            if let Some(rt) = &root_topic {
                root_topic_perms_val = serialize_discussion_permissions(
                    &p,
                    &facts,
                    uid,
                    &TopicPermsInput {
                        topic: rt,
                        ctx: &ctx,
                        assignment: assignment.as_ref(),
                        checkpoints: &checkpoints,
                        has_rubric,
                        editing_restricted: false,
                        course_large_roster,
                        course_concluded,
                    },
                    now,
                    with_typename,
                );
            }

            entry_nodes.clear();
            pinned_nodes.clear();
            entry_err = None;
            for e in &page_entries {
                match serialize_discussion_entry(
                    e,
                    &topic,
                    &ctx,
                    &ec,
                    &p,
                    &facts,
                    uid,
                    &req.call.origin,
                    include_verifier,
                    _file_assoc_access,
                    viewer_is_instructor_or_admin,
                    true,
                    with_typename,
                ) {
                    Ok(v) => entry_nodes.push(v),
                    Err(fb) => {
                        entry_err = Some(fb);
                        return;
                    }
                }
            }
            for e in &pinned_entries {
                match serialize_discussion_entry(
                    e,
                    &topic,
                    &ctx,
                    &ec,
                    &p,
                    &facts,
                    uid,
                    &req.call.origin,
                    include_verifier,
                    _file_assoc_access,
                    viewer_is_instructor_or_admin,
                    false,
                    with_typename,
                ) {
                    Ok(v) => pinned_nodes.push(v),
                    Err(fb) => {
                        entry_err = Some(fb);
                        return;
                    }
                }
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if let Some(fb) = entry_err {
        return Err(fb);
    }

    // All fallbacks passed — now safe to create default participant if absent (`DiscussionType#participant`)
    let participant = match topic_participant_opt.take() {
        Some(tp) => tp,
        None => {
            let default_sub = topic.user_id == Some(req.user_id) && !sub_hold;
            // write-safety: default topic participant; Rails' rerun finds it
            ddb::insert_default_topic_participant(
                pool,
                topic.id,
                req.user_id,
                topic.root_account_id,
                topic_unread_count as i32,
                default_sub,
                topic.summary_enabled,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?
        }
    };

    // `childTopics`
    let child_topic_rows = if topic.is_root_topic() {
        ddb::child_topics_for_root(pool, topic.id)
            .await
            .map_err(crate::api::Fallback::after_write)?
    } else {
        Vec::new()
    };
    let child_topic_ids: Vec<i64> = child_topic_rows.iter().map(|c| c.id).collect();
    let child_counts = ddb::entry_counts_for_topics(pool, &child_topic_ids, req.user_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let serialize_child_topics =
        |rows: &[ddb::ChildTopicRow], counts: &HashMap<i64, (i64, i64)>| -> Vec<Value> {
            rows.iter()
                .map(|ct| {
                    let (_, unread) = counts.get(&ct.id).copied().unwrap_or((0, 0));
                    let mut ecm = Map::new();
                    ecm.insert("unreadCount".into(), json!(unread));
                    add_typename(&mut ecm, with_typename, "DiscussionEntryCounts");
                    let mut cm = Map::new();
                    cm.insert(
                        "id".into(),
                        Value::String(encode_relay_id("Discussion", ct.id)),
                    );
                    cm.insert("_id".into(), Value::String(ct.id.to_string()));
                    cm.insert(
                        "contextName".into(),
                        ct.context_name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    cm.insert("contextId".into(), Value::String(ct.context_id.to_string()));
                    cm.insert("entryCounts".into(), Value::Object(ecm));
                    add_typename(&mut cm, with_typename, "Discussion");
                    Value::Object(cm)
                })
                .collect()
        };
    let child_topics_val = Value::Array(serialize_child_topics(&child_topic_rows, &child_counts));

    // `subscribed`
    let subscribed = {
        let child_part_opt = if topic.is_root_topic() {
            ddb::find_child_topic_participant(pool, &child_topic_ids, req.user_id)
                .await
                .map_err(crate::api::Fallback::after_write)?
        } else {
            None
        };
        let sub_part: &ddb::TopicParticipantFullRow =
            child_part_opt.as_ref().unwrap_or(&participant);
        match sub_part.subscribed {
            Some(b) => b,
            None => {
                let is_poster = topic.user_id == Some(req.user_id)
                    || ddb::user_has_active_entry_in_topic(pool, topic.id, &[req.user_id])
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                is_poster && !sub_hold
            }
        }
    };

    // `canUnpublish`
    let can_unpublish = if let Some(asgn) = &assignment {
        !ddb::assignment_has_any_submissions(pool, asgn.id)
            .await
            .map_err(crate::api::Fallback::after_write)?
    } else {
        !ddb::topic_has_student_entries(
            pool,
            &[topic.id],
            ctx.course.as_ref().map(|c| c.id),
            ctx.group.as_ref().map(|g| g.id),
        )
        .await
        .map_err(crate::api::Fallback::after_write)?
    };

    // `canReplyAnonymously`
    let can_reply_anonymously = if topic.context_type == "Course" {
        !viewer_is_instructor
    } else {
        false
    };

    // `userCount`
    let user_count = if let Some(c) = &ctx.course {
        ddb::course_user_count(pool, c.id)
            .await
            .map_err(crate::api::Fallback::after_write)?
    } else {
        0
    };

    // `courseSections`
    let section_filter_uid = if ctx.course.is_some() && !(can_update_course || viewer_is_instructor)
    {
        Some(req.user_id)
    } else {
        None
    };
    let section_rows = ddb::topic_course_sections(pool, topic.id, section_filter_uid)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let sec_ids: Vec<i64> = section_rows.iter().map(|s| s.id).collect();
    let sec_counts = ddb::section_user_counts(pool, &sec_ids)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let course_sections_val = Value::Array(
        section_rows
            .iter()
            .map(|s| {
                serialize_section(
                    s,
                    sec_counts.get(&s.id).copied().unwrap_or(0),
                    with_typename,
                )
            })
            .collect(),
    );

    // `groupSet` (note: GetDiscussionQuery selects `groupSet { ...DiscussionPostGroupSet groups { ...DiscussionPostGroup } }`)
    let group_set_val = if let Some(gc_id) = topic.group_category_id {
        if let Some(cat) = ddb::find_group_category(pool, gc_id)
            .await
            .map_err(crate::api::Fallback::after_write)?
        {
            let groups = ddb::active_groups_in_category(pool, gc_id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let user_gids: HashSet<i64> =
                ddb::user_accepted_group_ids_in_category(pool, gc_id, req.user_id)
                    .await
                    .map_err(crate::api::Fallback::after_write)?
                    .into_iter()
                    .collect();
            serialize_post_group_set(
                &cat,
                &groups,
                &user_gids,
                true,
                can_manage_groups,
                with_typename,
            )
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // `rootTopic` (when this is a group child topic)
    let root_topic_val = if let Some(rt) = &root_topic {
        let rt_children = ddb::child_topics_for_root(pool, rt.id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let rt_cids: Vec<i64> = rt_children.iter().map(|c| c.id).collect();
        let rt_ccounts = ddb::entry_counts_for_topics(pool, &rt_cids, req.user_id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let rt_gs = if let Some(gc_id) = rt.group_category_id {
            if let Some(cat) = ddb::find_group_category(pool, gc_id)
                .await
                .map_err(crate::api::Fallback::after_write)?
            {
                let groups = ddb::active_groups_in_category(pool, gc_id)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                let user_gids: HashSet<i64> =
                    ddb::user_accepted_group_ids_in_category(pool, gc_id, req.user_id)
                        .await
                        .map_err(crate::api::Fallback::after_write)?
                        .into_iter()
                        .collect();
                serialize_post_group_set(
                    &cat,
                    &groups,
                    &user_gids,
                    false,
                    can_manage_groups,
                    with_typename,
                )
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };
        let mut rtm = Map::new();
        rtm.insert(
            "id".into(),
            Value::String(encode_relay_id("Discussion", rt.id)),
        );
        rtm.insert("_id".into(), Value::String(rt.id.to_string()));
        rtm.insert("permissions".into(), root_topic_perms_val);
        rtm.insert("groupSet".into(), rt_gs);
        rtm.insert(
            "childTopics".into(),
            Value::Array(serialize_child_topics(&rt_children, &rt_ccounts)),
        );
        add_typename(&mut rtm, with_typename, "Discussion");
        Value::Object(rtm)
    } else {
        Value::Null
    };

    // `participant`
    let posted = ddb::user_has_top_level_entry_in_topic(pool, topic.id, req.user_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let eff_sort_order = if topic.sort_order_locked {
        topic.sort_order.as_str()
    } else {
        match participant.sort_order.as_str() {
            "asc" => "asc",
            "desc" => "desc",
            "inherit" => topic.sort_order.as_str(),
            _ => "desc",
        }
    };
    let eff_expanded = if topic.expanded_locked {
        topic.expanded
    } else {
        participant.expanded.unwrap_or(topic.expanded)
    };
    let mut part_m = Map::new();
    part_m.insert(
        "id".into(),
        Value::String(encode_relay_id("DiscussionParticipant", participant.id)),
    );
    part_m.insert(
        "sortOrder".into(),
        Value::String(eff_sort_order.to_string()),
    );
    part_m.insert("expanded".into(), Value::Bool(eff_expanded));
    part_m.insert(
        "summaryEnabled".into(),
        Value::Bool(participant.summary_enabled),
    );
    part_m.insert(
        "preferredLanguage".into(),
        preferred_language_enum(participant.preferred_language.as_deref()),
    );
    part_m.insert("posted".into(), Value::Bool(posted));
    add_typename(&mut part_m, with_typename, "DiscussionParticipant");

    // `entryCounts`
    let mut ec_m = Map::new();
    ec_m.insert("unreadCount".into(), json!(topic_unread_count));
    ec_m.insert("repliesCount".into(), json!(topic_replies_count));
    add_typename(&mut ec_m, with_typename, "DiscussionEntryCounts");

    // `anonymousAuthor` on topic
    let topic_anon_author = if topic.anonymous_state.as_deref() == Some("full_anonymity")
        || (topic.anonymous_state.as_deref() == Some("partial_anonymity")
            && topic.is_anonymous_author)
    {
        let pid = topic
            .user_id
            .and_then(|u| ec.topic_participants_by_user.get(&u).copied());
        serialize_anonymous_author(pid, topic.user_id, req.user_id, with_typename)
    } else {
        Value::Null
    };

    // `discussionEntriesConnection`
    let mut pi_m = Map::new();
    pi_m.insert(
        "endCursor".into(),
        page.end_cursor.map_or(Value::Null, Value::String),
    );
    pi_m.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi_m.insert(
        "hasPreviousPage".into(),
        Value::Bool(page.has_previous_page),
    );
    pi_m.insert(
        "startCursor".into(),
        page.start_cursor.map_or(Value::Null, Value::String),
    );
    add_typename(&mut pi_m, with_typename, "PageInfo");

    let mut conn_m = Map::new();
    conn_m.insert("nodes".into(), Value::Array(entry_nodes));
    conn_m.insert("pageInfo".into(), Value::Object(pi_m));
    add_typename(&mut conn_m, with_typename, "DiscussionEntryConnection");

    let reply_req_count = root_topic
        .as_ref()
        .map_or(topic.reply_to_entry_required_count, |rt| {
            rt.reply_to_entry_required_count
        });

    let sub_disabled = if topic.is_announcement() {
        Value::Bool(false)
    } else if sub_hold {
        Value::Bool(true)
    } else {
        Value::Null
    };

    let mut dm = Map::new();
    dm.insert(
        "id".into(),
        Value::String(encode_relay_id("Discussion", topic.id)),
    );
    dm.insert("_id".into(), Value::String(topic.id.to_string()));
    dm.insert(
        "title".into(),
        topic
            .title
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert("message".into(), topic_message_val);
    dm.insert(
        "createdAt".into(),
        Value::String(iso8601_utc(topic.created_at)),
    );
    dm.insert(
        "updatedAt".into(),
        Value::String(iso8601_utc(topic.updated_at)),
    );
    dm.insert("editedAt".into(), opt_iso8601_utc(topic.edited_at));
    dm.insert("postedAt".into(), opt_iso8601_utc(topic.posted_at));
    dm.insert(
        "requireInitialPost".into(),
        Value::Bool(topic.require_initial_post),
    );
    dm.insert(
        "initialPostRequiredForCurrentUser".into(),
        Value::Bool(initial_post_required),
    );
    dm.insert(
        "isSectionSpecific".into(),
        Value::Bool(topic.is_section_specific),
    );
    dm.insert(
        "isAnnouncement".into(),
        Value::Bool(topic.is_announcement()),
    );
    dm.insert(
        "discussionType".into(),
        topic
            .discussion_type
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert(
        "anonymousState".into(),
        topic
            .anonymous_state
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert("allowRating".into(), Value::Bool(topic.allow_rating));
    dm.insert(
        "onlyGradersCanRate".into(),
        Value::Bool(topic.only_graders_can_rate),
    );
    dm.insert(
        "delayedPostAt".into(),
        opt_iso8601_utc(topic.effective_delayed_post_at()),
    );
    dm.insert("subscribed".into(), Value::Bool(subscribed));
    dm.insert("published".into(), Value::Bool(topic.published()));
    dm.insert("canUnpublish".into(), Value::Bool(can_unpublish));
    dm.insert(
        "canReplyAnonymously".into(),
        Value::Bool(can_reply_anonymously),
    );
    dm.insert("lockAt".into(), opt_iso8601_utc(topic.lock_at));
    dm.insert("availableForUser".into(), Value::Bool(available_for_user));
    dm.insert("userCount".into(), json!(user_count));
    dm.insert("replyToEntryRequiredCount".into(), json!(reply_req_count));
    dm.insert(
        "contextType".into(),
        Value::String(topic.context_type.clone()),
    );
    dm.insert("lockInformation".into(), lock_information_val);
    dm.insert("subscriptionDisabledForUser".into(), sub_disabled);
    dm.insert(
        "sortOrderLocked".into(),
        Value::Bool(topic.sort_order_locked),
    );
    dm.insert("expandedLocked".into(), Value::Bool(topic.expanded_locked));
    dm.insert("editor".into(), topic_editor_val);
    dm.insert("author".into(), topic_author_val);
    dm.insert("entryCounts".into(), Value::Object(ec_m));
    dm.insert("attachment".into(), topic_att_val);
    dm.insert("assignment".into(), assignment_val);
    dm.insert("permissions".into(), topic_perms_val);
    dm.insert("courseSections".into(), course_sections_val);
    dm.insert("childTopics".into(), child_topics_val);
    dm.insert("groupSet".into(), group_set_val);
    dm.insert("rootTopic".into(), root_topic_val);
    dm.insert("participant".into(), Value::Object(part_m));
    add_typename(&mut dm, with_typename, "Discussion");
    dm.insert("anonymousAuthor".into(), topic_anon_author);
    dm.insert("discussionEntriesConnection".into(), Value::Object(conn_m));
    dm.insert("entriesTotalPages".into(), json!(entries_total_pages));
    dm.insert("searchEntryCount".into(), json!(search_entry_count));
    if include_pinned_entries {
        dm.insert("pinnedEntries".into(), Value::Array(pinned_nodes));
    }

    Ok(Some(dm))
}

// ============================================================================
// 2. GetDiscussionTopicForEdit (120 cp4 reqs)
// ============================================================================

async fn get_discussion_topic_for_edit(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionTopicId") else {
        return Err(Fallback("graphql: missing discussionTopicId variable"));
    };
    let Some(topic_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = ddb::find_topic(pool, topic_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion not found"));
    };
    if topic.workflow_state == "deleted" {
        return null_legacy_node(req);
    }

    let ctx = resolve_topic_context(pool, &topic).await?;
    check_utc_timezones(pool, req.user_id, &ctx).await?;

    let root_topic = if let Some(rt_id) = topic.root_topic_id {
        ddb::find_topic(pool, rt_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };

    let assignment = if let Some(aid) = topic.assignment_id {
        ddb::find_assignment_for_discussion(pool, aid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };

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
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: assignment.iter().map(|a| a.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (
        can_read,
        can_read_as_admin,
        can_update_course,
        can_manage_groups,
        can_manage_assignments,
        disc_checkpoints_enabled,
        lti_asset_proc_enabled,
        disable_uuid_verifier,
        _file_assoc_access,
        course_files_admin,
        group_files_admin,
        course_paces_enabled,
        cond_release_enabled,
        topic_dates,
        root_dates,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let Some(dt) = facts.coursework.discussion_topics.get(&topic.id) else {
                return (
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    Some(false),
                    None,
                    None,
                );
            };
            let r = p.grants(dt, Some(uid), "read");
            let ra = p.grants(dt, Some(uid), "read_as_admin");
            let upd = ctx
                .course
                .as_ref()
                .is_some_and(|c| p.grants(&facts.courses[&CourseId(c.id)], Some(uid), "update"));
            let mg_groups = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "manage_groups_add")
                    || p.grants(cf, Some(uid), "manage_groups_delete")
                    || p.grants(cf, Some(uid), "manage_groups_manage")
            });
            let mg_asgns = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "manage_assignments_add")
                    || p.grants(cf, Some(uid), "manage_assignments_edit")
                    || p.grants(cf, Some(uid), "manage_assignments_delete")
            });
            let cp_en = ctx.course.as_ref().is_some_and(|c| {
                p.feature_enabled(AccountId(c.account_id), "discussion_checkpoints")
            });
            let lti_ap = ctx.course.as_ref().is_some_and(|c| {
                p.feature_enabled(AccountId(c.root_account_id), "lti_asset_processor")
            });
            let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
            let disable_ver = p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
            let file_assoc = p.feature_enabled(domain_aid, "file_association_access_conversation")
                || p.feature_enabled(domain_aid, "file_association_access");
            let c_fadmin = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "read_as_admin")
                    || p.grants(cf, Some(uid), "manage_files_add")
            });
            let g_fadmin = ctx.group.as_ref().is_some_and(|g| {
                facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                    p.grants(gf, Some(uid), "read_as_admin")
                        || p.grants(gf, Some(uid), "manage_files_add")
                })
            });
            let paced = ctx.course.as_ref().is_some_and(|c| {
                facts.courses[&CourseId(c.id)]
                    .settings
                    .truthy("enable_course_paces")
            });
            let cond_rel = course_conditional_release(&facts, ctx.course.as_ref().map(|c| c.id));
            let td = if ra {
                None
            } else {
                Some(p.topic_overridden_dates(dt, Some(uid)))
            };
            let rd = if ra {
                None
            } else {
                root_topic.as_ref().and_then(|rt| {
                    facts
                        .coursework
                        .discussion_topics
                        .get(&rt.id)
                        .map(|rdt| p.topic_overridden_dates(rdt, Some(uid)))
                })
            };
            (
                r,
                ra,
                upd,
                mg_groups,
                mg_asgns,
                cp_en,
                lti_ap,
                disable_ver,
                file_assoc,
                c_fadmin,
                g_fadmin,
                paced,
                cond_rel,
                td,
                rd,
            )
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    let cond_release_enabled =
        cond_release_enabled.ok_or(Fallback("graphql: discussion account conditional_release"))?;

    if !can_read {
        return null_legacy_node(req);
    }

    let lock_info = compute_topic_lock_info(
        pool,
        &topic,
        root_topic.as_ref(),
        assignment.as_ref(),
        topic_dates,
        root_dates,
        course_paces_enabled,
        can_read_as_admin,
        now,
    )
    .await?;
    let topic_message_val =
        if let Some(li) = lock_info.as_ref().filter(|li| li.can_view != Some(true)) {
            Value::String(format_topic_lock_explanation(
                li,
                ctx.course.as_ref().map(|c| c.id),
                now,
            ))
        } else {
            topic_message(req, topic.id, topic.message.as_deref(), &topic.context_type, topic.context_id).await?
        };

    let att_rights = AttachmentAdminRights {
        course_admin: course_files_admin,
        group_admin: group_files_admin,
        user_id: req.user_id,
    };

    let viewer_roles = if let Some(c) = &ctx.course {
        ddb::course_roles_for_users(pool, c.id, &[req.user_id], false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let viewer_is_instructor = is_instructor_role(viewer_roles.get(&req.user_id));

    // `courseSections`
    let section_filter_uid = if ctx.course.is_some() && !(can_update_course || viewer_is_instructor)
    {
        Some(req.user_id)
    } else {
        None
    };
    let section_rows = ddb::topic_course_sections(pool, topic.id, section_filter_uid)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let sec_ids: Vec<i64> = section_rows.iter().map(|s| s.id).collect();
    let sec_counts = ddb::section_user_counts(pool, &sec_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let course_sections_val = Value::Array(
        section_rows
            .iter()
            .map(|s| {
                serialize_section(
                    s,
                    sec_counts.get(&s.id).copied().unwrap_or(0),
                    with_typename,
                )
            })
            .collect(),
    );

    // `groupSet` (EditV2GroupSet: _id, id, name, groups { _id id name })
    let group_set_val = if let Some(gc_id) = topic.group_category_id {
        if let Some(cat) = ddb::find_group_category(pool, gc_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
        {
            let groups_val = if can_manage_groups {
                let groups = ddb::active_groups_in_category(pool, gc_id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?;
                Value::Array(
                    groups
                        .iter()
                        .map(|g| {
                            let mut gm = Map::new();
                            gm.insert("_id".into(), Value::String(g.id.to_string()));
                            gm.insert("id".into(), Value::String(encode_relay_id("Group", g.id)));
                            gm.insert(
                                "name".into(),
                                g.name
                                    .as_ref()
                                    .map_or(Value::Null, |s| Value::String(s.clone())),
                            );
                            add_typename(&mut gm, with_typename, "Group");
                            Value::Object(gm)
                        })
                        .collect(),
                )
            } else {
                Value::Null
            };
            let mut gsm = Map::new();
            gsm.insert("_id".into(), Value::String(cat.id.to_string()));
            gsm.insert(
                "id".into(),
                Value::String(encode_relay_id("GroupSet", cat.id)),
            );
            gsm.insert(
                "name".into(),
                cat.name
                    .as_ref()
                    .map_or(Value::Null, |s| Value::String(s.clone())),
            );
            gsm.insert("groups".into(), groups_val);
            add_typename(&mut gsm, with_typename, "GroupSet");
            Value::Object(gsm)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // `attachment` (EditV2Attachment: id, _id, displayName, url, usageRights)
    let attachment_val = if let Some(aid) = topic.attachment_id {
        let atts = ddb::attachments_by_ids(pool, &[aid])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if let Some(att) = atts.get(&aid) {
            let blocked = compute_attachment_blocked(pool, att, &ctx, &att_rights, now).await?;
            let url =
                build_file_url_value(att, blocked, &req.call.origin, !disable_uuid_verifier, None);
            let ur_val = if let Some(ur_id) = att.usage_rights_id {
                let urs = ddb::usage_rights_by_ids(pool, &[ur_id])
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?;
                match urs.get(&ur_id) {
                    Some(ur) => {
                        let mut urm = Map::new();
                        urm.insert(
                            "id".into(),
                            Value::String(encode_relay_id("UsageRights", ur.id)),
                        );
                        urm.insert(
                            "legalCopyright".into(),
                            ur.legal_copyright
                                .as_ref()
                                .map_or(Value::Null, |s| Value::String(s.clone())),
                        );
                        urm.insert(
                            "license".into(),
                            ur.license
                                .as_ref()
                                .map_or(Value::Null, |s| Value::String(s.clone())),
                        );
                        urm.insert(
                            "useJustification".into(),
                            ur.use_justification
                                .as_ref()
                                .map_or(Value::Null, |s| Value::String(s.clone())),
                        );
                        urm.insert("_id".into(), Value::String(ur.id.to_string()));
                        add_typename(&mut urm, with_typename, "UsageRights");
                        Value::Object(urm)
                    }
                    None => Value::Null,
                }
            } else {
                Value::Null
            };
            let mut am = Map::new();
            am.insert("id".into(), Value::String(encode_relay_id("File", att.id)));
            am.insert("_id".into(), Value::String(att.id.to_string()));
            am.insert(
                "displayName".into(),
                att.display_name
                    .as_ref()
                    .map_or(Value::Null, |s| Value::String(s.clone())),
            );
            am.insert("url".into(), url);
            am.insert("usageRights".into(), ur_val);
            add_typename(&mut am, with_typename, "File");
            Value::Object(am)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // `canGroup` (= `DiscussionTopic#can_unpublish?`; false for Announcements)
    let mut asgn_has_subs = false;
    let can_group = if topic.is_announcement() {
        false
    } else if let Some(asgn) = &assignment {
        asgn_has_subs = ddb::assignment_has_any_submissions(pool, asgn.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        !asgn_has_subs
    } else {
        let check_topic_ids = if topic.is_root_topic() {
            ddb::child_topics_for_root(pool, topic.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
                .into_iter()
                .map(|c| c.id)
                .collect()
        } else {
            vec![topic.id]
        };
        !ddb::topic_has_student_entries(
            pool,
            &check_topic_ids,
            ctx.course.as_ref().map(|c| c.id),
            ctx.group.as_ref().map(|g| g.id),
        )
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    };

    // `visibleToEveryone` and `ungradedDiscussionOverrides` on topic
    let topic_ovs = ddb::active_overrides_for_topic(pool, topic.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let (topic_mod_ids, topic_mods_without_ov, topic_has_mod_ov) =
        ddb::topic_module_ids_without_overrides(pool, topic.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
    let topic_mod_ovs = if topic_has_mod_ov {
        ddb::active_overrides_for_modules(pool, &topic_mod_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        Vec::new()
    };
    let topic_has_course_ov = topic_ovs.iter().any(|o| o.set_type == "Course");
    let topic_visible_to_everyone = topic_has_course_ov
        || (!topic.only_visible_to_overrides
            && !topic.is_section_specific
            && (topic_mod_ids.is_empty() || topic_mods_without_ov));

    let ungraded_ovs_val = if assignment.is_some()
        || topic.context_type == "Group"
        || topic.is_announcement()
    {
        Value::Null
    } else {
        if (!topic_ovs.is_empty() || !topic_mod_ovs.is_empty())
            && !(can_read_as_admin || can_manage_assignments)
        {
            return Err(Fallback(
                "graphql: GetDiscussionTopicForEdit student ungraded overrides",
            ));
        }
        let mut combined = merge_admin_overrides(&topic_ovs, &topic_mod_ovs, cond_release_enabled);
        if topic.is_section_specific {
            let existing_sec_ids: HashSet<i64> = combined
                .iter()
                .filter(|o| o.set_type == "CourseSection")
                .filter_map(|o| o.set_id)
                .collect();
            for s in &section_rows {
                if !existing_sec_ids.contains(&s.id) {
                    combined.push(ddb::AssignmentOverrideFullRow {
                        id: 0,
                        assignment_id: None,
                        discussion_topic_id: Some(topic.id),
                        set_type: "CourseSection".to_string(),
                        set_id: Some(s.id),
                        title: None,
                        due_at: None,
                        due_at_overridden: false,
                        unlock_at: topic.unlock_at,
                        unlock_at_overridden: topic.unlock_at.is_some(),
                        lock_at: topic.lock_at,
                        lock_at_overridden: topic.lock_at.is_some(),
                        unassign_item: false,
                        context_module_id: None,
                    });
                }
            }
        }
        let nodes =
            serialize_edit_overrides(pool, &combined, ctx.course.as_ref(), with_typename).await?;
        let mut m = Map::new();
        m.insert("nodes".into(), Value::Array(nodes));
        add_typename(&mut m, with_typename, "AssignmentOverrideConnection");
        Value::Object(m)
    };

    // `assignment` (EditV2Assignment)
    let assignment_val = if let Some(asgn) = &assignment {
        if lti_asset_proc_enabled
            && ddb::assignment_has_lti_asset_processors(pool, asgn.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        {
            return Err(Fallback(
                "graphql: GetDiscussionTopicForEdit lti asset processors",
            ));
        }

        let checkpoints = if asgn.has_sub_assignments {
            ddb::sub_assignments_for_parent(pool, asgn.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        };
        let mut all_aids = vec![asgn.id];
        for cp in &checkpoints {
            all_aids.push(cp.id);
        }
        let all_ovs = ddb::active_overrides_for_assignments(pool, &all_aids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        let (asgn_mod_ids, asgn_mods_without_ov, asgn_has_mod_ov) =
            ddb::assignment_module_ids_without_overrides(pool, asgn.id, topic.id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
        let asgn_mod_ovs = if asgn_has_mod_ov {
            ddb::active_overrides_for_modules(pool, &asgn_mod_ids)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
        } else {
            Vec::new()
        };
        if (!all_ovs.is_empty() || !asgn_mod_ovs.is_empty())
            && !(can_read_as_admin || can_manage_assignments)
        {
            return Err(Fallback(
                "graphql: GetDiscussionTopicForEdit student assignment overrides",
            ));
        }

        let main_direct: Vec<ddb::AssignmentOverrideFullRow> = all_ovs
            .iter()
            .filter(|o| o.assignment_id == Some(asgn.id))
            .cloned()
            .collect();
        let main_ovs = merge_admin_overrides(&main_direct, &asgn_mod_ovs, cond_release_enabled);
        let main_ov_nodes =
            serialize_edit_overrides(pool, &main_ovs, ctx.course.as_ref(), with_typename).await?;
        let mut ov_conn = Map::new();
        ov_conn.insert("nodes".into(), Value::Array(main_ov_nodes));
        add_typename(&mut ov_conn, with_typename, "AssignmentOverrideConnection");

        let asgn_has_course_ov = main_direct.iter().any(|o| o.set_type == "Course");
        let asgn_visible_to_everyone = asgn_has_course_ov
            || (!asgn.only_visible_to_overrides
                && (asgn_mod_ids.is_empty() || asgn_mods_without_ov));

        let gs_val = match asgn.grading_standard_id {
            Some(gs_id) => {
                let mut gsm = Map::new();
                gsm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("GradingStandard", gs_id)),
                );
                gsm.insert("_id".into(), Value::String(gs_id.to_string()));
                add_typename(&mut gsm, with_typename, "GradingStandard");
                Value::Object(gsm)
            }
            None => Value::Null,
        };

        let mut prm = Map::new();
        prm.insert(
            "anonymousReviews".into(),
            Value::Bool(asgn.anonymous_peer_reviews),
        );
        prm.insert(
            "automaticReviews".into(),
            Value::Bool(asgn.automatic_peer_reviews),
        );
        prm.insert(
            "count".into(),
            asgn.peer_review_count.map_or(Value::Null, |v| json!(v)),
        );
        prm.insert("dueAt".into(), opt_iso8601_utc(asgn.peer_reviews_due_at));
        prm.insert("enabled".into(), Value::Bool(asgn.peer_reviews));
        prm.insert(
            "intraReviews".into(),
            Value::Bool(asgn.intra_group_peer_reviews),
        );
        add_typename(&mut prm, with_typename, "PeerReviews");

        let ag_val = if let Some(ag_id) = asgn.assignment_group_id {
            match ddb::find_assignment_group_simple(pool, ag_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
            {
                Some(ag) => {
                    let mut agm = Map::new();
                    agm.insert("_id".into(), Value::String(ag.id.to_string()));
                    agm.insert(
                        "id".into(),
                        Value::String(encode_relay_id("AssignmentGroup", ag.id)),
                    );
                    agm.insert(
                        "name".into(),
                        ag.name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    add_typename(&mut agm, with_typename, "AssignmentGroup");
                    Value::Object(agm)
                }
                None => Value::Null,
            }
        } else {
            Value::Null
        };

        let cp_val = if disc_checkpoints_enabled {
            let mut cp_arr = Vec::with_capacity(checkpoints.len());
            for cp in &checkpoints {
                let cp_direct: Vec<ddb::AssignmentOverrideFullRow> = all_ovs
                    .iter()
                    .filter(|o| o.assignment_id == Some(cp.id))
                    .cloned()
                    .collect();
                let cp_ovs = merge_admin_overrides(&cp_direct, &asgn_mod_ovs, cond_release_enabled);
                let cp_ov_nodes =
                    serialize_edit_overrides(pool, &cp_ovs, ctx.course.as_ref(), with_typename)
                        .await?;
                let mut cp_ov_conn = Map::new();
                cp_ov_conn.insert("nodes".into(), Value::Array(cp_ov_nodes));
                add_typename(
                    &mut cp_ov_conn,
                    with_typename,
                    "AssignmentOverrideConnection",
                );

                let mut cpm = Map::new();
                cpm.insert("dueAt".into(), opt_iso8601_utc(cp.due_at));
                cpm.insert("unlockAt".into(), opt_iso8601_utc(cp.unlock_at));
                cpm.insert("lockAt".into(), opt_iso8601_utc(cp.lock_at));
                cpm.insert(
                    "name".into(),
                    cp.title
                        .as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone())),
                );
                cpm.insert(
                    "onlyVisibleToOverrides".into(),
                    Value::Bool(cp.only_visible_to_overrides),
                );
                cpm.insert(
                    "pointsPossible".into(),
                    json!(cp.points_possible.unwrap_or(0.0)),
                );
                cpm.insert(
                    "tag".into(),
                    Value::String(cp.sub_assignment_tag.clone().unwrap_or_default()),
                );
                cpm.insert("assignmentOverrides".into(), Value::Object(cp_ov_conn));
                add_typename(&mut cpm, with_typename, "Checkpoint");
                cp_arr.push(Value::Object(cpm));
            }
            Value::Array(cp_arr)
        } else {
            Value::Null
        };

        let lti_ap_val = if lti_asset_proc_enabled {
            let mut lm = Map::new();
            lm.insert("nodes".into(), Value::Array(Vec::new()));
            add_typename(&mut lm, with_typename, "LtiAssetProcessorConnection");
            Value::Object(lm)
        } else {
            Value::Null
        };

        let mut am = Map::new();
        am.insert(
            "id".into(),
            Value::String(encode_relay_id("Assignment", asgn.id)),
        );
        am.insert("_id".into(), Value::String(asgn.id.to_string()));
        am.insert(
            "name".into(),
            asgn.title
                .as_ref()
                .map_or(Value::Null, |s| Value::String(s.clone())),
        );
        am.insert(
            "postToSis".into(),
            asgn.post_to_sis.map_or(Value::Null, Value::Bool),
        );
        am.insert(
            "pointsPossible".into(),
            asgn.points_possible.map_or(Value::Null, |v| json!(v)),
        );
        am.insert(
            "gradingType".into(),
            asgn.grading_type
                .as_ref()
                .map_or(Value::Null, |s| Value::String(s.clone())),
        );
        am.insert("importantDates".into(), Value::Bool(asgn.important_dates));
        am.insert(
            "onlyVisibleToOverrides".into(),
            Value::Bool(asgn.only_visible_to_overrides),
        );
        am.insert(
            "visibleToEveryone".into(),
            Value::Bool(asgn_visible_to_everyone),
        );
        am.insert("dueAt".into(), opt_iso8601_utc(asgn.due_at));
        am.insert("unlockAt".into(), opt_iso8601_utc(asgn.unlock_at));
        am.insert("lockAt".into(), opt_iso8601_utc(asgn.lock_at));
        am.insert("gradingStandard".into(), gs_val);
        am.insert("peerReviews".into(), Value::Object(prm));
        am.insert("assignmentGroup".into(), ag_val);
        am.insert("assignmentOverrides".into(), Value::Object(ov_conn));
        am.insert(
            "hasSubAssignments".into(),
            Value::Bool(asgn.has_sub_assignments),
        );
        am.insert("checkpoints".into(), cp_val);
        am.insert("hasSubmittedSubmissions".into(), Value::Bool(asgn_has_subs));
        am.insert(
            "suppressAssignment".into(),
            Value::Bool(asgn.suppress_assignment),
        );
        am.insert("ltiAssetProcessorsConnection".into(), lti_ap_val);
        add_typename(&mut am, with_typename, "Assignment");
        Value::Object(am)
    } else {
        Value::Null
    };

    let counts_map = ddb::entry_counts_for_topics(pool, &[topic.id], req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let (replies_count, _) = counts_map.get(&topic.id).copied().unwrap_or((0, 0));
    let mut ecm = Map::new();
    ecm.insert("repliesCount".into(), json!(replies_count));
    add_typename(&mut ecm, with_typename, "DiscussionEntryCounts");

    let reply_req_count = root_topic
        .as_ref()
        .map_or(topic.reply_to_entry_required_count, |rt| {
            rt.reply_to_entry_required_count
        });

    let mut dm = Map::new();
    dm.insert("_id".into(), Value::String(topic.id.to_string()));
    dm.insert(
        "id".into(),
        Value::String(encode_relay_id("Discussion", topic.id)),
    );
    dm.insert(
        "title".into(),
        topic
            .title
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert("message".into(), topic_message_val);
    dm.insert(
        "requireInitialPost".into(),
        Value::Bool(topic.require_initial_post),
    );
    dm.insert("podcastEnabled".into(), Value::Bool(topic.podcast_enabled));
    dm.insert(
        "podcastHasStudentPosts".into(),
        Value::Bool(topic.podcast_has_student_posts),
    );
    dm.insert(
        "isSectionSpecific".into(),
        Value::Bool(topic.is_section_specific),
    );
    dm.insert(
        "isAnnouncement".into(),
        Value::Bool(topic.is_announcement()),
    );
    dm.insert(
        "discussionType".into(),
        topic
            .discussion_type
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert(
        "anonymousState".into(),
        topic
            .anonymous_state
            .as_ref()
            .map_or(Value::Null, |s| Value::String(s.clone())),
    );
    dm.insert("allowRating".into(), Value::Bool(topic.allow_rating));
    dm.insert("todoDate".into(), opt_iso8601_utc(topic.todo_date));
    dm.insert(
        "onlyGradersCanRate".into(),
        Value::Bool(topic.only_graders_can_rate),
    );
    dm.insert(
        "delayedPostAt".into(),
        opt_iso8601_utc(topic.effective_delayed_post_at()),
    );
    dm.insert("lockAt".into(), opt_iso8601_utc(topic.lock_at));
    dm.insert("locked".into(), Value::Bool(topic.locked));
    dm.insert("published".into(), Value::Bool(topic.published()));
    dm.insert("canGroup".into(), Value::Bool(can_group));
    dm.insert("replyToEntryRequiredCount".into(), json!(reply_req_count));
    dm.insert("expanded".into(), Value::Bool(topic.expanded));
    dm.insert("expandedLocked".into(), Value::Bool(topic.expanded_locked));
    dm.insert("sortOrder".into(), Value::String(topic.sort_order.clone()));
    dm.insert(
        "sortOrderLocked".into(),
        Value::Bool(topic.sort_order_locked),
    );
    dm.insert(
        "visibleToEveryone".into(),
        Value::Bool(topic_visible_to_everyone),
    );
    dm.insert(
        "onlyVisibleToOverrides".into(),
        Value::Bool(topic.only_visible_to_overrides),
    );
    dm.insert("courseSections".into(), course_sections_val);
    dm.insert("groupSet".into(), group_set_val);
    dm.insert("attachment".into(), attachment_val);
    dm.insert("assignment".into(), assignment_val);
    dm.insert("ungradedDiscussionOverrides".into(), ungraded_ovs_val);
    dm.insert("entryCounts".into(), Value::Object(ecm));
    add_typename(&mut dm, with_typename, "Discussion");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(dm));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 3. GetDiscussionSubentriesQuery (33 cp4 reqs)
// ============================================================================

async fn get_discussion_subentries_query(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionEntryID") else {
        return Err(Fallback("graphql: missing discussionEntryID variable"));
    };
    let Some(entry_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req);
    };

    let after = var_str(&req.variables, "after");
    let before = var_str(&req.variables, "before");
    let first = var_i64(&req.variables, "first");
    let last = var_i64(&req.variables, "last");
    let relative_entry_id = match var_id(&req.variables, "relativeEntryId") {
        Some(s) if !s.is_empty() => {
            Some(parse_legacy_id(&s).ok_or(Fallback("graphql: non-integer relativeEntryId"))?)
        }
        _ => None,
    };
    let include_relative = var_bool(&req.variables, "includeRelativeEntry").unwrap_or(true);
    let before_relative = var_bool(&req.variables, "beforeRelativeEntry").unwrap_or(true);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = ddb::find_entry(pool, entry_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion entry not found"));
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return null_legacy_node(req);
    };
    let Some(topic) = ddb::find_topic(pool, topic_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion not found"));
    };
    if topic.workflow_state == "deleted" {
        return null_legacy_node(req);
    }

    let ctx = resolve_topic_context(pool, &topic).await?;
    check_utc_timezones(pool, req.user_id, &ctx).await?;

    // Fetch subentries (`DiscussionEntryLoader`: `root_discussion_replies` if root entry, else `discussion_subentries`, ordered ASC)
    let mut subentries = if entry.root_entry_id.is_none() {
        ddb::root_discussion_replies(pool, entry.id, true)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        ddb::child_discussion_subentries(pool, entry.id, true)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    };

    if let Some(rel_id) = relative_entry_id {
        let Some(rel_entry) = subentries.iter().find(|e| e.id == rel_id).cloned() else {
            return Err(Fallback("graphql: relative entry not found"));
        };
        let target_ts = rel_entry.created_at;
        subentries.retain(|e| match (before_relative, include_relative) {
            (true, true) => e.created_at <= target_ts,
            (true, false) => e.created_at < target_ts,
            (false, true) => e.created_at >= target_ts,
            (false, false) => e.created_at > target_ts,
        });
    }

    let page = paginate_connection(
        &subentries,
        first,
        after,
        last,
        before,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let page_subentries: Vec<&ddb::DiscussionEntryFullRow> =
        page.edges.iter().map(|(_, e)| *e).collect();

    let mut all_serialize: Vec<&ddb::DiscussionEntryFullRow> = vec![&entry];
    all_serialize.extend(page_subentries.iter().copied());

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
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: all_serialize.iter().map(|e| e.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (
        can_read_entry,
        viewer_is_ctx_admin,
        disable_uuid_verifier,
        _file_assoc_access,
        course_files_admin,
        group_files_admin,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let can_r = facts
                .coursework
                .discussion_entries
                .get(&entry.id)
                .is_some_and(|ef| p.grants(ef, Some(uid), "read"));
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let ctx_admin = match dt.context {
                TopicContext::Course(cid) => {
                    p.grants(&facts.courses[&cid], Some(uid), "read_as_admin")
                }
                TopicContext::Group(gid) => facts
                    .group_facts
                    .groups
                    .get(&gid)
                    .is_some_and(|g| p.grants(g, Some(uid), "read_as_admin")),
                TopicContext::Other => false,
            };
            let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
            let disable_ver = p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
            let file_assoc = p.feature_enabled(domain_aid, "file_association_access_conversation")
                || p.feature_enabled(domain_aid, "file_association_access");
            let c_fadmin = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "read_as_admin")
                    || p.grants(cf, Some(uid), "manage_files_add")
            });
            let g_fadmin = ctx.group.as_ref().is_some_and(|g| {
                facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                    p.grants(gf, Some(uid), "read_as_admin")
                        || p.grants(gf, Some(uid), "manage_files_add")
                })
            });
            (
                can_r,
                ctx_admin,
                disable_ver,
                file_assoc,
                c_fadmin,
                g_fadmin,
            )
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !can_read_entry {
        return null_legacy_node(req);
    }

    let viewer_roles = if let Some(c) = &ctx.course {
        ddb::course_roles_for_users(pool, c.id, &[req.user_id], false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let viewer_is_instructor_or_admin =
        is_instructor_role(viewer_roles.get(&req.user_id)) || viewer_is_ctx_admin;
    let att_rights = AttachmentAdminRights {
        course_admin: course_files_admin,
        group_admin: group_files_admin,
        user_id: req.user_id,
    };

    let ec = load_entry_serializer_context(
        pool,
        &topic,
        &ctx,
        &all_serialize,
        &[],
        &[],
        req.user_id,
        viewer_is_instructor_or_admin,
        &att_rights,
        now,
    )
    .await?;

    let mut parent_val = Value::Null;
    let mut sub_nodes = Vec::with_capacity(page_subentries.len());
    let mut ser_err: Option<Fallback> = None;

    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            ser_err = None;
            sub_nodes.clear();
            match serialize_discussion_entry(
                &entry,
                &topic,
                &ctx,
                &ec,
                &p,
                &facts,
                uid,
                &req.call.origin,
                !disable_uuid_verifier,
                _file_assoc_access,
                viewer_is_instructor_or_admin,
                true,
                with_typename,
            ) {
                Ok(v) => parent_val = v,
                Err(fb) => {
                    ser_err = Some(fb);
                    return;
                }
            }
            for se in &page_subentries {
                match serialize_discussion_entry(
                    se,
                    &topic,
                    &ctx,
                    &ec,
                    &p,
                    &facts,
                    uid,
                    &req.call.origin,
                    !disable_uuid_verifier,
                    _file_assoc_access,
                    viewer_is_instructor_or_admin,
                    true,
                    with_typename,
                ) {
                    Ok(v) => sub_nodes.push(v),
                    Err(fb) => {
                        ser_err = Some(fb);
                        return;
                    }
                }
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if let Some(fb) = ser_err {
        return Err(fb);
    }

    let mut pi_m = Map::new();
    pi_m.insert(
        "endCursor".into(),
        page.end_cursor.map_or(Value::Null, Value::String),
    );
    pi_m.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi_m.insert(
        "hasPreviousPage".into(),
        Value::Bool(page.has_previous_page),
    );
    pi_m.insert(
        "startCursor".into(),
        page.start_cursor.map_or(Value::Null, Value::String),
    );
    add_typename(&mut pi_m, with_typename, "PageInfo");

    let mut sub_conn = Map::new();
    sub_conn.insert("nodes".into(), Value::Array(sub_nodes));
    sub_conn.insert("pageInfo".into(), Value::Object(pi_m));
    add_typename(&mut sub_conn, with_typename, "DiscussionEntryConnection");

    if let Value::Object(ref mut m) = parent_val {
        m.insert(
            "discussionSubentriesConnection".into(),
            Value::Object(sub_conn),
        );
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), parent_val);
    Ok(req.call.json(data_response(data)))
}

/// Loads `topic`'s context and serializes `entries` with the `DiscussionEntry`
/// fragment for the requesting user, as the entry mutations return them.
/// Returns `Ok(None)` when the user lacks `right` on any entry. With
/// `serialize == false` it only runs that check and returns an empty list.
pub(super) async fn view_entries(
    req: &GqlRequest,
    topic: &ddb::DiscussionTopicFullRow,
    entries: &[&ddb::DiscussionEntryFullRow],
    right: &str,
    serialize: bool,
    include_anonymous_author_field: bool,
    with_typename: bool,
) -> Result<Option<Vec<Value>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let ctx = resolve_topic_context(pool, topic).await?;
    check_utc_timezones(pool, req.user_id, &ctx).await?;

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
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: entries.iter().map(|e| e.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_all, viewer_is_ctx_admin, disable_uuid_verifier, file_assoc_access, course_files_admin, group_files_admin) =
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let uid = UserId(req.user_id);
                let can_r = entries.iter().all(|e| {
                    facts
                        .coursework
                        .discussion_entries
                        .get(&e.id)
                        .is_some_and(|ef| p.grants(ef, Some(uid), right))
                });
                let dt = &facts.coursework.discussion_topics[&topic.id];
                let ctx_admin = match dt.context {
                    TopicContext::Course(cid) => {
                        p.grants(&facts.courses[&cid], Some(uid), "read_as_admin")
                    }
                    TopicContext::Group(gid) => facts
                        .group_facts
                        .groups
                        .get(&gid)
                        .is_some_and(|g| p.grants(g, Some(uid), "read_as_admin")),
                    TopicContext::Other => false,
                };
                let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
                let disable_ver =
                    p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
                let file_assoc = p.feature_enabled(domain_aid, "file_association_access_conversation")
                    || p.feature_enabled(domain_aid, "file_association_access");
                let c_fadmin = ctx.course.as_ref().is_some_and(|c| {
                    let cf = &facts.courses[&CourseId(c.id)];
                    p.grants(cf, Some(uid), "read_as_admin")
                        || p.grants(cf, Some(uid), "manage_files_add")
                });
                let g_fadmin = ctx.group.as_ref().is_some_and(|g| {
                    facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                        p.grants(gf, Some(uid), "read_as_admin")
                            || p.grants(gf, Some(uid), "manage_files_add")
                    })
                });
                (can_r, ctx_admin, disable_ver, file_assoc, c_fadmin, g_fadmin)
            })
            .await
            .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !can_read_all {
        return Ok(None);
    }
    if !serialize {
        return Ok(Some(Vec::new()));
    }

    let viewer_roles = if let Some(c) = &ctx.course {
        ddb::course_roles_for_users(pool, c.id, &[req.user_id], false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let viewer_is_instructor_or_admin =
        is_instructor_role(viewer_roles.get(&req.user_id)) || viewer_is_ctx_admin;
    let att_rights = AttachmentAdminRights {
        course_admin: course_files_admin,
        group_admin: group_files_admin,
        user_id: req.user_id,
    };
    let ec = load_entry_serializer_context(
        pool,
        topic,
        &ctx,
        entries,
        &[],
        &[],
        req.user_id,
        viewer_is_instructor_or_admin,
        &att_rights,
        now,
    )
    .await?;

    let mut nodes = Vec::with_capacity(entries.len());
    let mut ser_err: Option<Fallback> = None;
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            ser_err = None;
            nodes.clear();
            for e in entries {
                match serialize_discussion_entry(
                    e,
                    topic,
                    &ctx,
                    &ec,
                    &p,
                    &facts,
                    uid,
                    &req.call.origin,
                    !disable_uuid_verifier,
                    file_assoc_access,
                    viewer_is_instructor_or_admin,
                    include_anonymous_author_field,
                    with_typename,
                ) {
                    Ok(v) => nodes.push(v),
                    Err(fb) => {
                        ser_err = Some(fb);
                        return;
                    }
                }
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if let Some(fb) = ser_err {
        return Err(fb);
    }
    Ok(Some(nodes))
}

// ============================================================================
// 4. GetDiscussionEntryAllRootEntriesQuery (28 cp4 reqs)
// ============================================================================

async fn get_discussion_entry_all_root_entries(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionEntryID") else {
        return Err(Fallback("graphql: missing discussionEntryID variable"));
    };
    let Some(entry_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req);
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = ddb::find_entry(pool, entry_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion entry not found"));
    };
    let Some(topic_id) = entry.discussion_topic_id else {
        return null_legacy_node(req);
    };
    let Some(topic) = ddb::find_topic(pool, topic_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: discussion not found"));
    };
    if topic.workflow_state == "deleted" {
        return null_legacy_node(req);
    }

    let ctx = resolve_topic_context(pool, &topic).await?;
    check_utc_timezones(pool, req.user_id, &ctx).await?;

    let flattened = if entry.root_entry_id.is_none() {
        ddb::flattened_subentries_for_root(pool, entry.id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        Vec::new()
    };

    let mut all_serialize: Vec<&ddb::DiscussionEntryFullRow> = vec![&entry];
    all_serialize.extend(flattened.iter());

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
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
        discussion_entries: all_serialize.iter().map(|e| e.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (
        can_read_entry,
        viewer_is_ctx_admin,
        disable_uuid_verifier,
        _file_assoc_access,
        course_files_admin,
        group_files_admin,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            let can_r = facts
                .coursework
                .discussion_entries
                .get(&entry.id)
                .is_some_and(|ef| p.grants(ef, Some(uid), "read"));
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let ctx_admin = match dt.context {
                TopicContext::Course(cid) => {
                    p.grants(&facts.courses[&cid], Some(uid), "read_as_admin")
                }
                TopicContext::Group(gid) => facts
                    .group_facts
                    .groups
                    .get(&gid)
                    .is_some_and(|g| p.grants(g, Some(uid), "read_as_admin")),
                TopicContext::Other => false,
            };
            let domain_aid = AccountId(req.call.ctx.domain_root_account.id);
            let disable_ver = p.feature_enabled(domain_aid, "disable_adding_uuid_verifier_in_api");
            let file_assoc = p.feature_enabled(domain_aid, "file_association_access_conversation")
                || p.feature_enabled(domain_aid, "file_association_access");
            let c_fadmin = ctx.course.as_ref().is_some_and(|c| {
                let cf = &facts.courses[&CourseId(c.id)];
                p.grants(cf, Some(uid), "read_as_admin")
                    || p.grants(cf, Some(uid), "manage_files_add")
            });
            let g_fadmin = ctx.group.as_ref().is_some_and(|g| {
                facts.group_facts.groups.get(&g.id).is_some_and(|gf| {
                    p.grants(gf, Some(uid), "read_as_admin")
                        || p.grants(gf, Some(uid), "manage_files_add")
                })
            });
            (
                can_r,
                ctx_admin,
                disable_ver,
                file_assoc,
                c_fadmin,
                g_fadmin,
            )
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !can_read_entry {
        return null_legacy_node(req);
    }

    let viewer_roles = if let Some(c) = &ctx.course {
        ddb::course_roles_for_users(pool, c.id, &[req.user_id], false)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        HashMap::new()
    };
    let viewer_is_instructor_or_admin =
        is_instructor_role(viewer_roles.get(&req.user_id)) || viewer_is_ctx_admin;
    let att_rights = AttachmentAdminRights {
        course_admin: course_files_admin,
        group_admin: group_files_admin,
        user_id: req.user_id,
    };

    let ec = load_entry_serializer_context(
        pool,
        &topic,
        &ctx,
        &all_serialize,
        &[],
        &[],
        req.user_id,
        viewer_is_instructor_or_admin,
        &att_rights,
        now,
    )
    .await?;

    let mut flat_nodes = Vec::with_capacity(flattened.len());
    let mut ser_err: Option<Fallback> = None;

    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = UserId(req.user_id);
            ser_err = None;
            flat_nodes.clear();
            for fe in &flattened {
                match serialize_discussion_entry(
                    fe,
                    &topic,
                    &ctx,
                    &ec,
                    &p,
                    &facts,
                    uid,
                    &req.call.origin,
                    !disable_uuid_verifier,
                    _file_assoc_access,
                    viewer_is_instructor_or_admin,
                    true,
                    with_typename,
                ) {
                    Ok(v) => flat_nodes.push(v),
                    Err(fb) => {
                        ser_err = Some(fb);
                        return;
                    }
                }
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if let Some(fb) = ser_err {
        return Err(fb);
    }

    let root_counts_val = if entry.root_entry_id.is_none() {
        let (replies, unread) = ec.root_counts.get(&entry.id).copied().unwrap_or((0, 0));
        let mut rcm = Map::new();
        rcm.insert("repliesCount".into(), json!(replies));
        rcm.insert("unreadCount".into(), json!(unread));
        add_typename(&mut rcm, with_typename, "DiscussionEntryCounts");
        Value::Object(rcm)
    } else {
        Value::Null
    };

    let mut m = Map::new();
    m.insert(
        "id".into(),
        Value::String(encode_relay_id("DiscussionEntry", entry.id)),
    );
    m.insert("_id".into(), Value::String(entry.id.to_string()));
    m.insert("allRootEntries".into(), Value::Array(flat_nodes));
    m.insert(
        "subentriesCount".into(),
        ec.subentries_counts
            .get(&entry.id)
            .copied()
            .filter(|&c| c > 0)
            .map_or(Value::Null, |c| json!(c)),
    );
    m.insert("rootEntryParticipantCounts".into(), root_counts_val);
    add_typename(&mut m, with_typename, "DiscussionEntry");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(m));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. GetStudentEntriesDiscussionQuery (66 cp5 proxied reqs — Course + Group + locked/gated)
// ============================================================================

async fn get_student_entries_discussion(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionID") else {
        return Err(Fallback("graphql: missing discussionID variable"));
    };
    let Some(per_page) = var_i64(&req.variables, "perPage") else {
        return Err(Fallback("graphql: missing perPage variable"));
    };
    let Some(page_amount) = var_i64(&req.variables, "discussionPageAmount") else {
        return Err(Fallback("graphql: missing discussionPageAmount variable"));
    };
    if per_page <= 0 || page_amount <= 0 {
        return Err(Fallback("graphql: non-positive pagination size"));
    }
    let user_search_id = match var_str(&req.variables, "userSearchId") {
        Some(s) if !s.is_empty() => match s.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => return Err(Fallback("graphql: non-integer userSearchId")),
        },
        _ => None,
    };
    let cursor = var_str(&req.variables, "cursor");

    let Some(topic_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = ddb::find_topic(pool, topic_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_legacy_node(req);
    };
    if topic.workflow_state == "deleted" {
        return null_legacy_node(req);
    }

    let ctx = resolve_topic_context(pool, &topic).await?;

    let root_topic = if let Some(rt_id) = topic.root_topic_id {
        ddb::find_topic(pool, rt_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };
    let effective_assignment_id = topic
        .assignment_id
        .or_else(|| root_topic.as_ref().and_then(|rt| rt.assignment_id));
    let assignment = if let Some(aid) = effective_assignment_id {
        ddb::find_assignment_for_discussion(pool, aid)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    } else {
        None
    };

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
    let mut topic_ids_for_policy = vec![topic.id];
    if let Some(rt) = &root_topic {
        topic_ids_for_policy.push(rt.id);
    }
    let cw_scope = CourseworkScope {
        discussion_topics: topic_ids_for_policy,
        assignments: assignment.iter().map(|a| a.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(|_| Fallback("graphql: coursework policy load error"))?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_read_as_admin, course_paces_enabled, own_unlock, root_unlock) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(dt) = facts.coursework.discussion_topics.get(&topic.id) else {
                return (false, false, false, None, None);
            };
            let uid = Some(UserId(req.user_id));
            let r = p.grants(dt, uid, "read");
            let ra = p.grants(dt, uid, "read_as_admin");
            let paced = ctx.course.as_ref().is_some_and(|c| {
                facts.courses[&CourseId(c.id)]
                    .settings
                    .truthy("enable_course_paces")
            });
            let ou = if ra {
                None
            } else {
                p.topic_overridden_dates(dt, uid).0
            };
            let ru = if ra {
                None
            } else {
                root_topic.as_ref().and_then(|rt| {
                    facts
                        .coursework
                        .discussion_topics
                        .get(&rt.id)
                        .and_then(|rdt| p.topic_overridden_dates(rdt, uid).0)
                })
            };
            (r, ra, paced, ou, ru)
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !can_read {
        return null_legacy_node(req);
    }

    // `DiscussionType#available_for_user` only returns `false` when `locked_info[:unlock_at]` is present!
    // `DiscussionTopic#low_level_locked_for?` ONLY sets `:unlock_at` on `overridden_unlock_at > now` (not module/locked/lock_at).
    let available_for_user = if can_read_as_admin {
        true
    } else {
        let own_locked = !course_paces_enabled && own_unlock.is_some_and(|u| u > now);
        let root_locked = !own_locked && !course_paces_enabled && root_unlock.is_some_and(|u| u > now);
        !(own_locked || root_locked)
    };

    let initial_post_required =
        compute_initial_post_required(pool, &topic, &ctx, req.user_id, can_read_as_admin).await?;

    // Compute `sort_order_for_user` without creating a participant row (`DiscussionTopic#sort_order_for_user`).
    let sort_asc = if topic.sort_order_locked {
        topic.sort_order == "asc"
    } else {
        let part = ddb::find_topic_participant(pool, topic.id, req.user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        match part.as_ref().map(|p| p.sort_order.as_str()) {
            Some("asc") => true,
            Some("desc") => false,
            Some("inherit") => topic.sort_order == "asc",
            _ => false,
        }
    };

    let all_entries = if initial_post_required || !available_for_user {
        Vec::new()
    } else {
        ddb::all_entries_for_topic(pool, topic.id, sort_asc)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    };

    let root_positions: HashMap<i64, usize> = all_entries
        .iter()
        .filter(|e| e.parent_id.is_none())
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();

    let filtered: Vec<&ddb::DiscussionEntryFullRow> = match user_search_id {
        Some(uid) => all_entries
            .iter()
            .filter(|e| e.user_id == Some(uid))
            .collect(),
        None => all_entries.iter().collect(),
    };

    let page = paginate_connection(
        &filtered,
        Some(per_page),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let pa = page_amount as usize;
    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, entry)| {
            let root_id = entry.root_entry_id.unwrap_or(entry.id);
            let idx = root_positions.get(&root_id).copied().unwrap_or(0);
            let page_num = (idx / pa) as i64;
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(entry.id.to_string()));
            m.insert(
                "rootEntryId".into(),
                entry
                    .root_entry_id
                    .map_or(Value::Null, |r| Value::String(r.to_string())),
            );
            m.insert("rootEntryPageNumber".into(), json!(page_num));
            add_typename(&mut m, with_typename, "DiscussionEntry");
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map_or(Value::Null, Value::String),
    );
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "hasPreviousPage".into(),
        Value::Bool(page.has_previous_page),
    );
    pi.insert(
        "startCursor".into(),
        page.start_cursor.map_or(Value::Null, Value::String),
    );
    add_typename(&mut pi, with_typename, "PageInfo");

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    add_typename(&mut conn, with_typename, "DiscussionEntryConnection");

    let mut node = Map::new();
    node.insert("discussionEntriesConnection".into(), Value::Object(conn));
    add_typename(&mut node, with_typename, "Discussion");

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. GetPreferredLanguage (22 cp5 proxied reqs — Course + Group + auto-create participant)
// ============================================================================

async fn get_preferred_language(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionTopicId") else {
        return Err(Fallback("graphql: missing discussionTopicId variable"));
    };
    let pool = req.call.ctx.app.db.default_pool();

    let legacy_node = match parse_legacy_id(&raw_id) {
        None => Value::Null,
        Some(topic_id) => {
            let topic_opt = ddb::find_topic(pool, topic_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            match topic_opt {
                None => Value::Null,
                Some(t) if t.workflow_state == "deleted" => Value::Null,
                Some(topic) => {
                    let ctx = resolve_topic_context(pool, &topic).await?;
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
                    let cw_scope = CourseworkScope {
                        discussion_topics: vec![topic.id],
                        ..Default::default()
                    };
                    coursework_facts::load(pool, &mut facts, &cw_scope)
                        .await
                        .map_err(|_| Fallback("graphql: coursework policy load error"))?;
                    let env = flag_env(&req.call).await?;
                    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
                    let now = req.call.ctx.clock.now_naive();
                    let (can_read, can_read_as_admin) = flags
                        .settle(&env, |f| {
                            let p = Policy::new(&facts, f, now);
                            let Some(dt) = facts.coursework.discussion_topics.get(&topic.id) else {
                                return (false, false);
                            };
                            (
                                p.grants(dt, Some(UserId(req.user_id)), "read"),
                                p.grants(dt, Some(UserId(req.user_id)), "read_as_admin"),
                            )
                        })
                        .await
                        .map_err(|_| Fallback("graphql: policy eval error"))?;
                    if !can_read {
                        Value::Null
                    } else {
                        let part = match ddb::find_topic_participant(pool, topic.id, req.user_id)
                            .await
                            .map_err(|_| Fallback("graphql: db error"))?
                        {
                            Some(p) => p,
                            None => {
                                let initial_post_req = compute_initial_post_required(
                                    pool,
                                    &topic,
                                    &ctx,
                                    req.user_id,
                                    can_read_as_admin,
                                )
                                .await?;
                                let sub_hold = compute_subscription_hold(
                                    pool,
                                    &topic,
                                    req.user_id,
                                    initial_post_req,
                                )
                                .await?;
                                let counts =
                                    ddb::entry_counts_for_topics(pool, &[topic.id], req.user_id)
                                        .await
                                        .map_err(|_| Fallback("graphql: db error"))?;
                                let (_, unread_cnt) =
                                    counts.get(&topic.id).copied().unwrap_or((0, 0));
                                let default_sub = topic.user_id == Some(req.user_id) && !sub_hold;
                                ddb::insert_default_topic_participant(
                                    pool,
                                    topic.id,
                                    req.user_id,
                                    topic.root_account_id,
                                    unread_cnt as i32,
                                    default_sub,
                                    topic.summary_enabled,
                                )
                                .await
                                .map_err(crate::api::Fallback::after_write)?
                            }
                        };
                        let mut pm = Map::new();
                        pm.insert(
                            "id".into(),
                            Value::String(encode_relay_id("DiscussionParticipant", part.id)),
                        );
                        pm.insert(
                            "preferredLanguage".into(),
                            preferred_language_enum(part.preferred_language.as_deref()),
                        );
                        add_typename(&mut pm, with_typename, "DiscussionParticipant");

                        let mut dm = Map::new();
                        dm.insert(
                            "id".into(),
                            Value::String(encode_relay_id("Discussion", topic.id)),
                        );
                        dm.insert("_id".into(), Value::String(topic.id.to_string()));
                        dm.insert("participant".into(), Value::Object(pm));
                        add_typename(&mut dm, with_typename, "Discussion");
                        Value::Object(dm)
                    }
                }
            }
        }
    };

    let enum_vals: Vec<Value> = PREFERRED_LANGUAGES_DESC
        .iter()
        .map(|(_, name, desc)| {
            let mut ev = Map::new();
            ev.insert("name".into(), Value::String((*name).to_string()));
            ev.insert("description".into(), Value::String((*desc).to_string()));
            add_typename(&mut ev, with_typename, "__EnumValue");
            Value::Object(ev)
        })
        .collect();
    let mut ty_obj = Map::new();
    ty_obj.insert("name".into(), Value::String("PreferredLanguageType".into()));
    ty_obj.insert("enumValues".into(), Value::Array(enum_vals));
    add_typename(&mut ty_obj, with_typename, "__Type");

    let mut data = Map::new();
    data.insert("legacyNode".into(), legacy_node);
    data.insert("__type".into(), Value::Object(ty_obj));
    Ok(req.call.json(data_response(data)))
}
