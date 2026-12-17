//! Full `AcademicBenchmark::Converter` (`OutcomeData::FromApi` & `OutcomeData::FromFile`),
//! matching `gems/plugins/academic_benchmark` and `academic_benchmarks` gem v1.1.3.

use super::convert::{ConvertOptions, ConvertResult, build_overview};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::worker::{Env, JobError};
use canvas_policy::{
    Policy,
    ids::UserId,
    load::{Scope, load as load_policy},
};
use canvas_web_core::canvas_http;
use hmac::{Hmac, Mac};
use indexmap::IndexMap;
use serde_json::{Map, Value as V, json};
use sha2::Sha256;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_BASE_URL: &str = "https://api.abconnect.certicaconnect.com/rest/v4.1";
const DEFAULT_PER_PAGE: usize = 100;
const STANDARDS_FIELDS: &str = "guid,education_levels.grades.code,label,level,section.guid,section.descr,number.prefix_enhanced,status,disciplines.subjects.code,document.guid,document.descr,document.adopt_year,document.publication.descr,document.publication.guid,document.publication.authorities,statement.descr,utilizations.type,parent";

// =========================================================================
// Models matching `academic_benchmarks` gem v1.1.3 + `ab_gem_extensions`
// =========================================================================

#[derive(Debug, Clone)]
pub struct AbAuthority {
    pub guid: String,
    pub acronym: Option<String>,
    pub descr: String,
}

impl AbAuthority {
    pub fn from_value(v: &V) -> Self {
        Self {
            guid: v.get("guid").and_then(V::as_str).unwrap_or_default().to_string(),
            acronym: v.get("acronym").and_then(V::as_str).map(String::from),
            descr: v.get("descr").and_then(V::as_str).unwrap_or_default().to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AbPublication {
    pub guid: String,
    pub acronym: Option<String>,
    pub descr: String,
}

impl AbPublication {
    pub fn from_value(v: &V) -> Self {
        Self {
            guid: v.get("guid").and_then(V::as_str).unwrap_or_default().to_string(),
            acronym: v.get("acronym").and_then(V::as_str).map(String::from),
            descr: v.get("descr").and_then(V::as_str).unwrap_or_default().to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AbDocument {
    pub guid: String,
    pub descr: String,
    pub adopt_year: Option<String>,
    pub publication: Option<AbPublication>,
}

impl AbDocument {
    pub fn from_value(v: &V) -> Self {
        Self {
            guid: v.get("guid").and_then(V::as_str).unwrap_or_default().to_string(),
            descr: v.get("descr").and_then(V::as_str).unwrap_or_default().to_string(),
            adopt_year: v.get("adopt_year").and_then(V::as_str).map(String::from),
            publication: v
                .get("publication")
                .filter(|p| p.is_object())
                .map(AbPublication::from_value),
        }
    }

    pub fn description_with_year(&self) -> String {
        match self.adopt_year.as_deref() {
            Some(y) if !y.trim().is_empty() => format!("{} ({y})", self.descr),
            _ => self.descr.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AbSection {
    pub guid: String,
    pub descr: String,
}

impl AbSection {
    pub fn from_value(v: &V) -> Self {
        Self {
            guid: v.get("guid").and_then(V::as_str).unwrap_or_default().to_string(),
            descr: v.get("descr").and_then(V::as_str).unwrap_or_default().to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AbStandard {
    pub guid: String,
    pub parent_guid: Option<String>,
    pub statement_descr: Option<String>,
    pub number_prefix_enhanced: Option<String>,
    pub grades: Option<Vec<String>>,
    pub utilizations: Vec<String>,
    pub document: Option<AbDocument>,
    pub section: Option<AbSection>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
}

impl AbStandard {
    pub fn from_value(data: &V) -> Self {
        let attrs = data.get("attributes").unwrap_or(&V::Null);
        let guid = attrs
            .get("guid")
            .and_then(V::as_str)
            .or_else(|| data.get("id").and_then(V::as_str))
            .unwrap_or_default()
            .to_string();
        let parent_guid = data
            .pointer("/relationships/parent/data/id")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let statement_descr = attrs
            .pointer("/statement/descr")
            .and_then(V::as_str)
            .map(String::from);
        let number_prefix_enhanced = attrs
            .pointer("/number/prefix_enhanced")
            .and_then(V::as_str)
            .map(String::from);
        let grades = attrs
            .get("education_levels")
            .filter(|e| e.is_object())
            .map(|el| {
                el.get("grades")
                    .and_then(V::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|g| g.get("code").and_then(V::as_str).map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            });
        let utilizations = attrs
            .get("utilizations")
            .and_then(V::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| u.get("type").and_then(V::as_str).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let document = attrs
            .get("document")
            .filter(|d| d.is_object())
            .map(AbDocument::from_value);
        let section = attrs
            .get("section")
            .filter(|s| s.is_object())
            .map(AbSection::from_value);
        Self {
            guid,
            parent_guid,
            statement_descr,
            number_prefix_enhanced,
            grades,
            utilizations,
            document,
            section,
            children: Vec::new(),
            parent: None,
        }
    }

    pub fn is_clarification(&self) -> bool {
        self.utilizations.iter().any(|u| u == "clarification")
    }
}

/// Ruby `Standard.crop(text)`: `text && text[/.{0,50}/u]`.
/// In Ruby regex without `/m`, `.` stops before `\n`.
pub fn crop_description(text: Option<&str>) -> String {
    match text {
        Some(s) => s.split('\n').next().unwrap_or("").chars().take(50).collect(),
        None => String::new(),
    }
}

pub struct StandardsForest {
    pub items: Vec<AbStandard>,
    pub roots: Vec<usize>,
    pub orphans: Vec<usize>,
}

impl StandardsForest {
    pub fn from_raw(raw_items: &[V]) -> Self {
        // Match Ruby `@guid_to_standard[item.guid] = item` preserving insertion order
        let mut by_guid: IndexMap<String, AbStandard> = IndexMap::new();
        for raw in raw_items {
            let std_item = AbStandard::from_value(raw);
            by_guid.insert(std_item.guid.clone(), std_item);
        }
        let mut guid_to_idx: HashMap<String, usize> = HashMap::with_capacity(by_guid.len());
        let mut items: Vec<AbStandard> = Vec::with_capacity(by_guid.len());
        for (guid, item) in by_guid {
            let idx = items.len();
            guid_to_idx.insert(guid, idx);
            items.push(item);
        }

        let mut roots = Vec::new();
        let mut orphans = Vec::new();
        for idx in 0..items.len() {
            if let Some(pguid) = items[idx].parent_guid.clone() {
                if let Some(&pidx) = guid_to_idx.get(&pguid) {
                    if pidx != idx {
                        items[idx].parent = Some(pidx);
                        items[pidx].children.push(idx);
                    }
                } else {
                    orphans.push(idx);
                }
            } else {
                roots.push(idx);
            }
        }
        Self {
            items,
            roots,
            orphans,
        }
    }

    fn effective_grades(&self, idx: usize) -> Option<&[String]> {
        let mut cur = Some(idx);
        let mut depth = 0;
        while let Some(i) = cur {
            if let Some(ref g) = self.items[i].grades {
                return Some(g.as_slice());
            }
            cur = self.items[i].parent;
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn build_standard_outcomes(&self, idx: usize, ratings_overrides: &Map<String, V>) -> V {
        let item = &self.items[idx];
        let grades = self.effective_grades(idx);
        let low_grade = grades.and_then(|g| g.first()).cloned();
        let high_grade = grades.and_then(|g| g.last()).cloned();
        let desc = item.statement_descr.as_deref();

        let has_children = !item.children.is_empty();
        let all_clarification =
            has_children && item.children.iter().all(|&c| self.items[c].is_clarification());

        let num = item
            .number_prefix_enhanced
            .as_deref()
            .filter(|s| !s.trim().is_empty());

        let mut hash = Map::new();
        hash.insert("migration_id".into(), json!(item.guid));
        hash.insert("vendor_guid".into(), json!(item.guid));
        hash.insert(
            "low_grade".into(),
            low_grade.map_or(V::Null, V::String),
        );
        hash.insert(
            "high_grade".into(),
            high_grade.map_or(V::Null, V::String),
        );
        hash.insert("is_global_standard".into(), json!(true));

        if has_children && !all_clarification {
            hash.insert(
                "description".into(),
                desc.map_or(V::Null, |d| V::String(d.to_string())),
            );
            hash.insert("type".into(), json!("learning_outcome_group"));
            let cropped = crop_description(desc);
            let title = match num {
                Some(n) => format!("{n} - {cropped}"),
                None => cropped,
            };
            hash.insert("title".into(), json!(title));
            let children_out: Vec<V> = item
                .children
                .iter()
                .map(|&c| self.build_standard_outcomes(c, ratings_overrides))
                .collect();
            hash.insert("outcomes".into(), V::Array(children_out));
        } else {
            let full_desc = if all_clarification {
                let mut parts: Vec<&str> = Vec::with_capacity(1 + item.children.len());
                parts.push(desc.unwrap_or(""));
                for &c in &item.children {
                    parts.push(self.items[c].statement_descr.as_deref().unwrap_or(""));
                }
                V::String(parts.join(" "))
            } else {
                desc.map_or(V::Null, |d| V::String(d.to_string()))
            };
            hash.insert("description".into(), full_desc);
            hash.insert("type".into(), json!("learning_outcome"));
            let title = match num {
                Some(n) => n.to_string(),
                None => crop_description(desc),
            };
            hash.insert("title".into(), json!(title));
            hash.insert(
                "ratings".into(),
                json!([
                    { "description": "Exceeds Expectations", "points": 5 },
                    { "description": "Meets Expectations", "points": 3 },
                    { "description": "Does Not Meet Expectations", "points": 0 }
                ]),
            );
            hash.insert("mastery_points".into(), json!(3));
            hash.insert("points_possible".into(), json!(5));
            for (k, v) in ratings_overrides {
                hash.insert(k.clone(), v.clone());
            }
        }
        V::Object(hash)
    }

    /// `FromFile`: each root standard tree in the forest becomes a top-level entry in `learning_outcomes`.
    pub fn build_forest_outcomes(&self, ratings_overrides: &Map<String, V>) -> Vec<V> {
        self.roots
            .iter()
            .map(|&r| self.build_standard_outcomes(r, ratings_overrides))
            .collect()
    }

    /// `Authority#rebranch_children` + `Authority#build_outcomes`:
    /// `Authority -> Publication -> Document -> Section -> Standard`
    pub fn build_under_authority(
        &self,
        auth: &AbAuthority,
        ratings_overrides: &Map<String, V>,
    ) -> V {
        // Rebranch preserving exact Ruby `Authority#rebranch_children` first-seen order
        let mut pub_order: Vec<String> = Vec::new();
        let mut pub_seen: HashSet<String> = HashSet::new();
        let mut pub_meta: HashMap<String, AbPublication> = HashMap::new();
        let mut pub_docs: HashMap<String, Vec<String>> = HashMap::new();
        let mut doc_seen: HashSet<String> = HashSet::new();
        let mut doc_meta: HashMap<String, AbDocument> = HashMap::new();
        let mut doc_secs: HashMap<String, Vec<String>> = HashMap::new();
        let mut sec_seen: HashSet<String> = HashSet::new();
        let mut sec_meta: HashMap<String, AbSection> = HashMap::new();
        let mut sec_stds: HashMap<String, Vec<usize>> = HashMap::new();

        for &ridx in &self.roots {
            let std_item = &self.items[ridx];
            let Some(ref doc) = std_item.document else {
                continue;
            };
            let Some(ref pub_item) = doc.publication else {
                continue;
            };
            let Some(ref sec) = std_item.section else {
                continue;
            };
            if pub_seen.insert(pub_item.guid.clone()) {
                pub_order.push(pub_item.guid.clone());
                pub_meta.insert(pub_item.guid.clone(), pub_item.clone());
            }
            if doc_seen.insert(doc.guid.clone()) {
                pub_docs
                    .entry(pub_item.guid.clone())
                    .or_default()
                    .push(doc.guid.clone());
                doc_meta.insert(doc.guid.clone(), doc.clone());
            }
            if sec_seen.insert(sec.guid.clone()) {
                doc_secs
                    .entry(doc.guid.clone())
                    .or_default()
                    .push(sec.guid.clone());
                sec_meta.insert(sec.guid.clone(), sec.clone());
            }
            sec_stds.entry(sec.guid.clone()).or_default().push(ridx);
        }

        let mut pub_outcomes = Vec::new();
        for pguid in &pub_order {
            let p = &pub_meta[pguid];
            let mut doc_outcomes = Vec::new();
            for dguid in pub_docs.get(pguid).into_iter().flatten() {
                let d = &doc_meta[dguid];
                let d_title = d.description_with_year();
                let mut sec_outcomes = Vec::new();
                for sguid in doc_secs.get(dguid).into_iter().flatten() {
                    let s = &sec_meta[sguid];
                    let std_outcomes: Vec<V> = sec_stds
                        .get(sguid)
                        .into_iter()
                        .flatten()
                        .map(|&idx| self.build_standard_outcomes(idx, ratings_overrides))
                        .collect();
                    sec_outcomes.push(json!({
                        "migration_id": s.guid,
                        "vendor_guid": s.guid,
                        "is_global_standard": true,
                        "type": "learning_outcome_group",
                        "outcomes": std_outcomes,
                        "title": s.descr,
                        "description": s.descr,
                    }));
                }
                doc_outcomes.push(json!({
                    "migration_id": d.guid,
                    "vendor_guid": d.guid,
                    "is_global_standard": true,
                    "type": "learning_outcome_group",
                    "outcomes": sec_outcomes,
                    "title": d_title,
                    "description": d_title,
                }));
            }
            pub_outcomes.push(json!({
                "migration_id": p.guid,
                "vendor_guid": p.guid,
                "is_global_standard": true,
                "type": "learning_outcome_group",
                "outcomes": doc_outcomes,
                "title": p.descr,
                "description": p.descr,
            }));
        }

        let code = auth.acronym.as_deref().unwrap_or("");
        json!({
            "migration_id": auth.guid,
            "vendor_guid": auth.guid,
            "is_global_standard": true,
            "type": "learning_outcome_group",
            "outcomes": pub_outcomes,
            "title": auth.descr,
            "description": format!("{code} - {}", auth.descr),
        })
    }

    /// `Publication#rebranch_children` + `Publication#build_outcomes`:
    /// `Publication -> Document -> Section -> Standard`
    pub fn build_under_publication(
        &self,
        pub_root: &AbPublication,
        ratings_overrides: &Map<String, V>,
    ) -> V {
        let mut doc_order: Vec<String> = Vec::new();
        let mut doc_seen: HashSet<String> = HashSet::new();
        let mut doc_meta: HashMap<String, AbDocument> = HashMap::new();
        let mut doc_secs: HashMap<String, Vec<String>> = HashMap::new();
        let mut sec_seen: HashSet<String> = HashSet::new();
        let mut sec_meta: HashMap<String, AbSection> = HashMap::new();
        let mut sec_stds: HashMap<String, Vec<usize>> = HashMap::new();

        for &ridx in &self.roots {
            let std_item = &self.items[ridx];
            let Some(ref doc) = std_item.document else {
                continue;
            };
            let Some(ref sec) = std_item.section else {
                continue;
            };
            if doc_seen.insert(doc.guid.clone()) {
                doc_order.push(doc.guid.clone());
                doc_meta.insert(doc.guid.clone(), doc.clone());
            }
            if sec_seen.insert(sec.guid.clone()) {
                doc_secs
                    .entry(doc.guid.clone())
                    .or_default()
                    .push(sec.guid.clone());
                sec_meta.insert(sec.guid.clone(), sec.clone());
            }
            sec_stds.entry(sec.guid.clone()).or_default().push(ridx);
        }

        let mut doc_outcomes = Vec::new();
        for dguid in &doc_order {
            let d = &doc_meta[dguid];
            let d_title = d.description_with_year();
            let mut sec_outcomes = Vec::new();
            for sguid in doc_secs.get(dguid).into_iter().flatten() {
                let s = &sec_meta[sguid];
                let std_outcomes: Vec<V> = sec_stds
                    .get(sguid)
                    .into_iter()
                    .flatten()
                    .map(|&idx| self.build_standard_outcomes(idx, ratings_overrides))
                    .collect();
                sec_outcomes.push(json!({
                    "migration_id": s.guid,
                    "vendor_guid": s.guid,
                    "is_global_standard": true,
                    "type": "learning_outcome_group",
                    "outcomes": std_outcomes,
                    "title": s.descr,
                    "description": s.descr,
                }));
            }
            doc_outcomes.push(json!({
                "migration_id": d.guid,
                "vendor_guid": d.guid,
                "is_global_standard": true,
                "type": "learning_outcome_group",
                "outcomes": sec_outcomes,
                "title": d_title,
                "description": d_title,
            }));
        }

        json!({
            "migration_id": pub_root.guid,
            "vendor_guid": pub_root.guid,
            "is_global_standard": true,
            "type": "learning_outcome_group",
            "outcomes": doc_outcomes,
            "title": pub_root.descr,
            "description": pub_root.descr,
        })
    }
}

// =========================================================================
// API Authentication & HTTP Client (`AcademicBenchmarks::Api`)
// =========================================================================

pub fn auth_signature(partner_key: &str, expires: i64, user_id: &str) -> String {
    let message = if user_id.is_empty() {
        expires.to_string()
    } else {
        format!("{expires}\n{user_id}")
    };
    let mut mac =
        HmacSha256::new_from_slice(partner_key.as_bytes()).expect("HMAC accepts any key length");
    mac.update(message.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

pub fn auth_query_params(
    partner_id: &str,
    partner_key: &str,
    expires: i64,
    user_id: &str,
) -> Vec<(String, String)> {
    let mut params = vec![
        ("partner.id".to_string(), partner_id.to_string()),
        (
            "auth.signature".to_string(),
            auth_signature(partner_key, expires, user_id),
        ),
        ("auth.expires".to_string(), expires.to_string()),
    ];
    if !user_id.is_empty() {
        params.push(("user.id".to_string(), user_id.to_string()));
    }
    params
}

pub struct AbApiClient {
    pub base_url: String,
    pub partner_id: String,
    pub partner_key: String,
    pub user_id: String,
    pub now_unix: i64,
}

impl AbApiClient {
    pub fn new(
        base_url: String,
        partner_id: String,
        partner_key: String,
        now_unix: i64,
    ) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            partner_id,
            partner_key,
            user_id: String::new(),
            now_unix,
        }
    }

    fn auth_params(&self) -> Vec<(String, String)> {
        auth_query_params(
            &self.partner_id,
            &self.partner_key,
            self.now_unix + 7200,
            &self.user_id,
        )
    }

    async fn request_page(&self, params: &[(String, String)], limit: usize, offset: usize) -> Result<V, String> {
        let url = {
            let mut qs = form_urlencoded::Serializer::new(String::new());
            for (k, v) in params {
                qs.append_pair(k, v);
            }
            qs.append_pair("limit", &limit.to_string());
            qs.append_pair("offset", &offset.to_string());
            format!("{}/standards?{}", self.base_url, qs.finish())
        };

        let retry_secs = std::env::var("ACADEMIC_BENCHMARKS_TOO_MANY_REQUESTS_RETRY")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(5.0);

        for attempt in 0..5 {
            let resp = canvas_http::get_with_headers(&url, &[("Accept", "application/json")])
                .await
                .map_err(|e| format!("Academic Benchmarks HTTP error: {e:?}"))?;
            if resp.status == 429 && attempt < 4 {
                tokio::time::sleep(std::time::Duration::from_secs_f64(retry_secs.max(0.01))).await;
                continue;
            }
            if resp.status != 200 {
                return Err(format!(
                    "Received response '{}' requesting standards from Academic Benchmarks:",
                    resp.status
                ));
            }
            let body: V = serde_json::from_slice(&resp.body)
                .map_err(|e| format!("Invalid Academic Benchmarks JSON response: {e}"))?;
            return Ok(body);
        }
        Err("Academic Benchmarks rate limit retries exhausted".to_string())
    }

    async fn request_facet(&self, facet: &str) -> Result<Vec<V>, String> {
        let mut params = vec![("facet".to_string(), facet.to_string())];
        params.extend(self.auth_params());
        let page = self.request_page(&params, 0, 0).await?;
        Ok(page
            .pointer("/meta/facets/0/details")
            .and_then(V::as_array)
            .cloned()
            .unwrap_or_default())
    }

    pub async fn authorities(&self) -> Result<Vec<AbAuthority>, String> {
        let details = self.request_facet("document.publication.authorities").await?;
        Ok(details
            .iter()
            .filter_map(|d| d.get("data"))
            .map(AbAuthority::from_value)
            .collect())
    }

    pub async fn publications(&self) -> Result<Vec<AbPublication>, String> {
        let details = self.request_facet("document.publication").await?;
        Ok(details
            .iter()
            .filter_map(|d| d.get("data"))
            .map(AbPublication::from_value)
            .collect())
    }

    async fn find_authority(&self, needle: &str) -> Result<AbAuthority, String> {
        let all = self.authorities().await?;
        let matches: Vec<AbAuthority> = all
            .into_iter()
            .filter(|a| {
                a.acronym.as_deref() == Some(needle) || a.guid == needle || a.descr == needle
            })
            .collect();
        if matches.is_empty() {
            return Err(format!(
                "No authority code, guid, or description matched '{needle}'"
            ));
        }
        if matches.len() > 1 {
            return Err(format!(
                "AUTHORITY code, guid, or description matched more than one authority."
            ));
        }
        Ok(matches.into_iter().next().unwrap())
    }

    async fn find_publication(&self, needle: &str) -> Result<AbPublication, String> {
        let all = self.publications().await?;
        let matches: Vec<AbPublication> = all
            .into_iter()
            .filter(|p| {
                p.acronym.as_deref() == Some(needle) || p.guid == needle || p.descr == needle
            })
            .collect();
        if matches.is_empty() {
            return Err(format!(
                "No publication code, guid, or description matched '{needle}'"
            ));
        }
        if matches.len() > 1 {
            return Err(format!(
                "PUBLICATION code, guid, or description matched more than one publication."
            ));
        }
        Ok(matches.into_iter().next().unwrap())
    }

    async fn raw_search(
        &self,
        filter_field: &str,
        guid: &str,
        include_obsoletes: bool,
        exclude_examples: bool,
    ) -> Result<Vec<V>, String> {
        let mut filter = format!("{filter_field} eq '{guid}'");
        if !include_obsoletes {
            filter.push_str(" and status eq 'active'");
        }
        if exclude_examples {
            filter.push_str(" and utilizations.type not eq 'example'");
        }
        let mut params = vec![
            ("fields[standards]".to_string(), STANDARDS_FIELDS.to_string()),
            ("filter[standards]".to_string(), filter),
        ];
        params.extend(self.auth_params());

        let first_page = self.request_page(&params, DEFAULT_PER_PAGE, 0).await?;
        let mut resources = first_page
            .get("data")
            .and_then(V::as_array)
            .cloned()
            .unwrap_or_default();
        let count = first_page
            .pointer("/meta/count")
            .and_then(V::as_u64)
            .unwrap_or(resources.len() as u64) as usize;
        let mut offset = DEFAULT_PER_PAGE;
        while offset < count {
            let page = self.request_page(&params, DEFAULT_PER_PAGE, offset).await?;
            if let Some(arr) = page.get("data").and_then(V::as_array) {
                resources.extend(arr.iter().cloned());
            }
            offset += DEFAULT_PER_PAGE;
        }
        Ok(resources)
    }

    pub async fn authority_tree(
        &self,
        authority_id: &str,
        include_obsolete_standards: bool,
        exclude_examples: bool,
    ) -> Result<(AbAuthority, StandardsForest), String> {
        let auth = self.find_authority(authority_id).await?;
        let raw = self
            .raw_search(
                "document.publication.authorities.guid",
                &auth.guid,
                include_obsolete_standards,
                exclude_examples,
            )
            .await?;
        Ok((auth, StandardsForest::from_raw(&raw)))
    }

    pub async fn publication_tree(
        &self,
        publication_id: &str,
        include_obsolete_standards: bool,
        exclude_examples: bool,
    ) -> Result<(AbPublication, StandardsForest), String> {
        let pub_item = self.find_publication(publication_id).await?;
        let raw = self
            .raw_search(
                "document.publication.guid",
                &pub_item.guid,
                include_obsolete_standards,
                exclude_examples,
            )
            .await?;
        Ok((pub_item, StandardsForest::from_raw(&raw)))
    }
}

// =========================================================================
// Plugin config, authorization, and `AcademicBenchmark::Converter#export`
// =========================================================================

struct NoFlags;
impl canvas_policy::Features for NoFlags {
    fn enabled(&self, _: canvas_policy::ids::AccountId, _: &str) -> bool {
        false
    }
    fn allowed(&self, _: canvas_policy::ids::AccountId, _: &str) -> bool {
        false
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
}

pub async fn user_can_manage_global_outcomes(
    pool: &PgPool,
    user_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<bool, JobError> {
    let Some(uid) = user_id else {
        return Ok(false);
    };
    let facts = load_policy(
        pool,
        &Scope {
            users: vec![UserId(uid)],
            ..Default::default()
        },
    )
    .await?;
    let policy = Policy::new(&facts, &NoFlags, now);
    Ok(policy.grants(
        policy.account(policy.site_admin()),
        Some(UserId(uid)),
        "manage_global_outcomes",
    ))
}

async fn load_plugin_ab_config(pool: &PgPool) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT settings FROM public.plugin_settings WHERE name = 'academic_benchmark_importer' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    let Some((Some(raw),)) = row else {
        return Ok((None, None));
    };
    let Ok(val) = yaml::decode(&raw) else {
        return Ok((None, None));
    };
    let entries = match val {
        Y::Hash(e) | Y::HashWithIndifferentAccess(e) => e,
        _ => return Ok((None, None)),
    };
    let get_str = |key: &str| {
        entries.iter().find_map(|(k, v)| match (k, v) {
            (Y::Str(ks) | Y::Symbol(ks), Y::Str(vs)) if ks == key && !vs.trim().is_empty() => {
                Some(vs.clone())
            }
            _ => None,
        })
    };
    Ok((get_str("partner_id"), get_str("partner_key")))
}

/// Convert JSON `FromFile` bytes directly (sync helper for both `convert.rs` and `perform_cc_worker`).
pub fn convert_from_json_bytes(
    bytes: &[u8],
    ratings_overrides: &Map<String, V>,
    opts: &ConvertOptions,
) -> Result<ConvertResult, String> {
    let parsed: V = serde_json::from_slice(bytes)
        .map_err(|e| format!("The provided Academic Benchmark file has an error: {e}"))?;
    let raw_items = parsed
        .as_array()
        .ok_or_else(|| "The provided Academic Benchmark file has an error: expected JSON array".to_string())?;
    let forest = StandardsForest::from_raw(raw_items);
    let learning_outcomes = forest.build_forest_outcomes(ratings_overrides);
    Ok(wrap_result(learning_outcomes, opts, Vec::new()))
}

/// Execute `AcademicBenchmark::Converter#export` in full async mode (supports both
/// `FromFile` with an attachment and `FromApi` with `no_archive_file: true`).
pub async fn convert_academic_benchmark_async(
    env: &Env<'_>,
    user_id: Option<i64>,
    settings: &V,
    archive_bytes: Option<&[u8]>,
    opts: &ConvertOptions,
) -> Result<ConvertResult, JobError> {
    if !user_can_manage_global_outcomes(env.pool, user_id, env.now()).await? {
        return Err(JobError::new("User isn't allowed to edit global outcomes"));
    }

    let ratings_overrides = settings
        .get("migration_options")
        .and_then(V::as_object)
        .cloned()
        .unwrap_or_default();

    let (plugin_pid, plugin_pkey) = load_plugin_ab_config(env.pool).await?;
    let settings_pid = settings
        .get("partner_id")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let settings_pkey = settings
        .get("partner_key")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);

    if let Some(bytes) = archive_bytes {
        // FromFile mode (JSON array of AB v4.1 standards, or legacy XML fallback)
        let trimmed = bytes
            .iter()
            .copied()
            .skip_while(|b| b.is_ascii_whitespace())
            .next();
        if matches!(trimmed, Some(b'[') | Some(b'{')) {
            return convert_from_json_bytes(bytes, &ratings_overrides, opts)
                .map_err(JobError::new);
        }
        return convert_legacy_xml_bytes(bytes, opts).map_err(JobError::new);
    }

    // FromApi mode (`no_archive_file: true`)
    let partner_id = plugin_pid.or(settings_pid);
    let partner_key = plugin_pkey.or(settings_pkey);
    let Some(partner_id) = partner_id else {
        return Err(JobError::new(
            "A partner ID is required to use Academic Benchmarks",
        ));
    };
    let Some(partner_key) = partner_key else {
        return Err(JobError::new(
            "A partner key is required to use Academic Benchmarks",
        ));
    };

    let authority = settings
        .get("authority")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty());
    let publication = settings
        .get("publication")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty());

    if authority.is_none() && publication.is_none() {
        return Err(JobError::new("No outcome file or guid given"));
    }

    let base_url = settings
        .get("api_url")
        .and_then(V::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .or_else(|| {
            std::env::var("ACADEMIC_BENCHMARKS_API_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

    let client = AbApiClient::new(
        base_url,
        partner_id,
        partner_key,
        env.now().and_utc().timestamp(),
    );

    let root_outcome = if let Some(auth_guid) = authority {
        let (auth, forest) = client
            .authority_tree(auth_guid, false, true)
            .await
            .map_err(JobError::new)?;
        forest.build_under_authority(&auth, &ratings_overrides)
    } else if let Some(pub_guid) = publication {
        let (pub_item, forest) = client
            .publication_tree(pub_guid, false, true)
            .await
            .map_err(JobError::new)?;
        forest.build_under_publication(&pub_item, &ratings_overrides)
    } else {
        unreachable!()
    };

    Ok(wrap_result(vec![root_outcome], opts, Vec::new()))
}

fn convert_legacy_xml_bytes(bytes: &[u8], opts: &ConvertOptions) -> Result<ConvertResult, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut learning_outcomes = Vec::new();
    if let Ok(doc) = roxmltree::Document::parse(&text) {
        for item in doc.descendants().filter(|n| {
            n.is_element()
                && matches!(n.tag_name().name(), "ITM" | "STANDARD" | "learningOutcome")
        }) {
            let guid = item
                .attribute("GUID")
                .or_else(|| item.attribute("identifier"))
                .unwrap_or_default();
            if guid.is_empty() {
                continue;
            }
            let title = item
                .descendants()
                .find(|n| n.is_element() && matches!(n.tag_name().name(), "DESCR" | "title"))
                .and_then(|n| n.text())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| guid.to_string());
            learning_outcomes.push(json!({
                "migration_id": guid,
                "vendor_guid": guid,
                "title": title,
                "type": "learning_outcome",
                "description": title,
                "is_global_standard": true,
            }));
        }
    }
    Ok(wrap_result(learning_outcomes, opts, Vec::new()))
}

fn wrap_result(
    learning_outcomes: Vec<V>,
    opts: &ConvertOptions,
    warnings: Vec<String>,
) -> ConvertResult {
    let folder = &opts.export_folder_path;
    let full = json!({
        "learning_outcomes": learning_outcomes,
        "export_folder_path": folder,
        "full_export_file_path": format!("{folder}/course_export.json"),
        "overview_file_path": format!("{folder}/export_overview.json"),
    });
    let overview_json = build_overview(&full, opts.selectable_outcomes);
    ConvertResult {
        course_json: full,
        overview_json,
        all_files_zip: None,
        warnings,
        worker_class: "AcademicBenchmark::Converter",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn hmac_signature_matches_ruby_gem() {
        assert_eq!(
            auth_signature("my_secret", 1_700_000_000, ""),
            "vxY5V7O3u0H5hNetOP/YP7/CHm62cwkXiCa8vRzzYNo="
        );
        assert_eq!(
            auth_signature("my_secret", 1_700_000_000, "user42"),
            "xlDj6GaVpsReFIQKGu4ib0aymxQiACK9vz8AFQz+lts="
        );
    }

    fn sample_raw_standards() -> Vec<V> {
        vec![
            json!({
                "id": "e248c361-6dd7-40fe-9d3e-0a44e2710e93",
                "type": "standards",
                "relationships": { "parent": { "data": {} } },
                "attributes": {
                    "status": "active",
                    "education_levels": { "grades": [{ "code": "5" }] },
                    "guid": "e248c361-6dd7-40fe-9d3e-0a44e2710e93",
                    "statement": { "descr": "Identify major events of the American Revolution, including the battles of Lexington and Concord, Bunker Hill, Saratoga, and Yorktown." },
                    "number": { "prefix_enhanced": "SOC.5.8" },
                    "section": { "guid": "b6a72362-7ca2-4f00-85ef-6ff44917460b", "descr": "Fifth Grade - United States Studies: Beginnings to the Industrial Revolution" },
                    "document": {
                        "guid": "fe79c173-62e4-490b-ad02-a9ee8db932ad",
                        "adopt_year": "2010",
                        "descr": "Social Studies",
                        "publication": {
                            "guid": "9935E84E-C0DA-11DA-844D-F1B58A7EE3C7",
                            "descr": "Course of Study",
                            "authorities": [{
                                "guid": "912A8036-F1B9-11E5-862E-0938DC287387",
                                "descr": "Alabama State Department of Education",
                                "acronym": "ALSDE"
                            }]
                        }
                    }
                }
            }),
            json!({
                "id": "0003631b-ca53-4985-8963-b7907320f8d9",
                "type": "standards",
                "relationships": { "parent": { "data": { "id": "e248c361-6dd7-40fe-9d3e-0a44e2710e93", "type": "standards" } } },
                "attributes": {
                    "status": "active",
                    "education_levels": { "grades": [{ "code": "5" }] },
                    "guid": "0003631b-ca53-4985-8963-b7907320f8d9",
                    "statement": { "descr": "Locating on a map major battle sites of the American Revolution, including the battles of Lexington and Concord, Bunker Hill, Saratoga, and Yorktown" },
                    "number": { "prefix_enhanced": "SOC.5.8.5" },
                    "utilizations": [{ "type": "alignable" }],
                    "section": { "guid": "b6a72362-7ca2-4f00-85ef-6ff44917460b", "descr": "Fifth Grade - United States Studies: Beginnings to the Industrial Revolution" },
                    "document": {
                        "guid": "fe79c173-62e4-490b-ad02-a9ee8db932ad",
                        "adopt_year": "2010",
                        "descr": "Social Studies",
                        "publication": {
                            "guid": "9935E84E-C0DA-11DA-844D-F1B58A7EE3C7",
                            "descr": "Course of Study",
                            "authorities": [{
                                "guid": "912A8036-F1B9-11E5-862E-0938DC287387",
                                "descr": "Alabama State Department of Education",
                                "acronym": "ALSDE"
                            }]
                        }
                    }
                }
            }),
        ]
    }

    #[test]
    fn authority_tree_matches_rails_converter_spec() {
        let raw = sample_raw_standards();
        let forest = StandardsForest::from_raw(&raw);
        let auth = AbAuthority {
            guid: "912A8036-F1B9-11E5-862E-0938DC287387".into(),
            acronym: Some("ALSDE".into()),
            descr: "Alabama State Department of Education".into(),
        };
        let overrides: Map<String, V> = json!({
            "points_possible": 10,
            "mastery_points": 6,
            "ratings": [
                { "description": "Awesome", "points": 10 },
                { "description": "Not awesome", "points": 0 }
            ]
        })
        .as_object()
        .unwrap()
        .clone();

        let tree = forest.build_under_authority(&auth, &overrides);
        assert_eq!(tree["type"], "learning_outcome_group");
        assert_eq!(tree["title"], "Alabama State Department of Education");
        assert_eq!(tree["description"], "ALSDE - Alabama State Department of Education");
        let pub_node = &tree["outcomes"][0];
        assert_eq!(pub_node["title"], "Course of Study");
        let doc_node = &pub_node["outcomes"][0];
        assert_eq!(doc_node["title"], "Social Studies (2010)");
        let sec_node = &doc_node["outcomes"][0];
        assert_eq!(
            sec_node["title"],
            "Fifth Grade - United States Studies: Beginnings to the Industrial Revolution"
        );
        let std_group = &sec_node["outcomes"][0];
        assert_eq!(std_group["type"], "learning_outcome_group");
        assert_eq!(
            std_group["title"],
            "SOC.5.8 - Identify major events of the American Revolution, "
        );
        let leaf = &std_group["outcomes"][0];
        assert_eq!(leaf["type"], "learning_outcome");
        assert_eq!(leaf["title"], "SOC.5.8.5");
        assert_eq!(leaf["mastery_points"], 6);
        assert_eq!(leaf["points_possible"], 10);
        assert_eq!(leaf["ratings"].as_array().unwrap().len(), 2);

        // Clarification child merges description into parent and turns parent into learning_outcome
        let mut raw_clar = sample_raw_standards();
        raw_clar[1]["attributes"]["utilizations"] = json!([{ "type": "clarification" }]);
        let clar_forest = StandardsForest::from_raw(&raw_clar);
        let clar_tree = clar_forest.build_under_authority(&auth, &Map::new());
        let clar_node = &clar_tree["outcomes"][0]["outcomes"][0]["outcomes"][0]["outcomes"][0];
        assert_eq!(clar_node["type"], "learning_outcome");
        assert!(clar_node["description"]
            .as_str()
            .unwrap()
            .contains("and Yorktown. Locating"));
    }

    #[tokio::test]
    async fn from_api_authority_and_publication_trees_against_local_double() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let standards = sample_raw_standards();
        let standards_server = standards.clone();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let stds = standards_server.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let query = path.split_once('?').map(|x| x.1).unwrap_or("");
                    let params: HashMap<String, String> = form_urlencoded::parse(query.as_bytes())
                        .into_owned()
                        .collect();

                    // Verify HMAC signature
                    let expires: i64 = params
                        .get("auth.expires")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    let expected_sig = auth_signature("secret-key", expires, "");
                    assert_eq!(params.get("partner.id").map(String::as_str), Some("partner-1"));
                    assert_eq!(
                        params.get("auth.signature").map(String::as_str),
                        Some(expected_sig.as_str())
                    );

                    let body = if params.get("facet").map(String::as_str)
                        == Some("document.publication.authorities")
                    {
                        json!({
                            "meta": {
                                "facets": [{
                                    "details": [{
                                        "data": {
                                            "guid": "912A8036-F1B9-11E5-862E-0938DC287387",
                                            "acronym": "ALSDE",
                                            "descr": "Alabama State Department of Education"
                                        }
                                    }]
                                }]
                            }
                        })
                    } else if params.get("facet").map(String::as_str)
                        == Some("document.publication")
                    {
                        json!({
                            "meta": {
                                "facets": [{
                                    "details": [{
                                        "data": {
                                            "guid": "9935E84E-C0DA-11DA-844D-F1B58A7EE3C7",
                                            "acronym": null,
                                            "descr": "Course of Study",
                                            "authorities": []
                                        }
                                    }]
                                }]
                            }
                        })
                    } else {
                        let offset: usize = params
                            .get("offset")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0);
                        let slice = if offset < stds.len() {
                            stds[offset..].to_vec()
                        } else {
                            Vec::new()
                        };
                        json!({
                            "meta": { "count": stds.len() },
                            "data": slice
                        })
                    };
                    let body_bytes = serde_json::to_vec(&body).unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body_bytes.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(&body_bytes).await;
                });
            }
        });

        let client = AbApiClient::new(
            format!("http://{addr}/rest/v4.1"),
            "partner-1".into(),
            "secret-key".into(),
            1_700_000_000,
        );
        let (auth, forest) = client
            .authority_tree("912A8036-F1B9-11E5-862E-0938DC287387", false, true)
            .await
            .unwrap();
        let auth_out = forest.build_under_authority(&auth, &Map::new());
        assert_eq!(auth_out["title"], "Alabama State Department of Education");
        assert_eq!(
            auth_out["outcomes"][0]["outcomes"][0]["outcomes"][0]["outcomes"][0]["outcomes"][0]["title"],
            "SOC.5.8.5"
        );

        let (pub_item, pub_forest) = client
            .publication_tree("9935E84E-C0DA-11DA-844D-F1B58A7EE3C7", false, true)
            .await
            .unwrap();
        let pub_out = pub_forest.build_under_publication(&pub_item, &Map::new());
        assert_eq!(pub_out["title"], "Course of Study");
        assert_eq!(
            pub_out["outcomes"][0]["outcomes"][0]["outcomes"][0]["outcomes"][0]["title"],
            "SOC.5.8.5"
        );
        server.abort();
    }
}
