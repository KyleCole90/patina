//! ContextModule / ContextModuleItem progression lock evaluation
//! (`ContextModule#low_level_locked_for?`, `ContextModule#available_for?`,
//! `ContextModule#locked_for_tag?`, `ContentTag#locked_for?`,
//! `ContextModuleItem#locked_by_module_item?`, and `ContextModuleProgression`).
//!
//! Pure over [`ModuleLockFacts`] + base [`Facts`]: evaluation never queries.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};
use yaml_rust2::{Yaml, YamlLoader};

use crate::facts::{DateState, EnrollmentType};
use crate::ids::{CourseId, UserId};
use crate::Policy;

/// Facts loaded once per request to evaluate module locks (unlock_at,
/// unpublished modules, prerequisites, and require_sequential_progress).
#[derive(Clone, Debug, Default)]
pub struct ModuleLockFacts {
    /// Non-deleted context_module tags keyed by `(content_type, content_id)`,
    /// ordered by `content_tags.id ASC` (matching `context_module_tags.first`).
    pub item_tags: HashMap<(String, i64), Vec<ModuleItemTag>>,
    /// All non-deleted context_modules in the courses touched by `item_tags`.
    pub modules: HashMap<i64, ModuleLockMeta>,
    /// For modules with `require_sequential_progress`, all non-deleted
    /// `content_tags` ordered by `position, title` (matching `ContextModule#content_tags`).
    pub module_ordered_tags: HashMap<i64, Vec<ModuleOrderedTag>>,
    /// Modules whose item visibility depends on DA overrides (assignment_overrides
    /// on the module or `only_visible_to_overrides` items).
    pub modules_with_da_items: HashSet<i64>,
    /// `context_module_progressions` keyed by `(context_module_id, user_id)`.
    pub progressions: HashMap<(i64, UserId), ModuleProgression>,
}

#[derive(Clone, Debug)]
pub struct ModuleItemTag {
    pub tag_id: i64,
    pub module_id: i64,
    pub position: Option<i32>,
    pub workflow_state: String,
}

#[derive(Clone, Debug)]
pub struct ModuleOrderedTag {
    pub id: i64,
    pub position: Option<i32>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleCompletionReq {
    pub id: i64,
    pub req_type: String,
}

#[derive(Clone, Debug)]
pub struct ModuleLockMeta {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub updated_at: NaiveDateTime,
    pub require_sequential_progress: bool,
    /// Prerequisite context_module IDs parsed from `context_modules.prerequisites`.
    pub prerequisites: Vec<i64>,
    /// Completion requirements parsed from `context_modules.completion_requirements`.
    pub completion_requirements: Vec<ModuleCompletionReq>,
    pub requirement_count: Option<i32>,
}

impl ModuleLockMeta {
    pub fn info(&self) -> LockedModuleInfo {
        LockedModuleInfo {
            id: self.id,
            name: self.name.clone(),
            context_type: self.context_type.clone(),
            context_id: self.context_id,
            workflow_state: self.workflow_state.clone(),
            unlock_at: self.unlock_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModuleProgression {
    pub workflow_state: String,
    pub current_position: Option<i32>,
    pub current: bool,
    pub evaluated_at: Option<NaiveDateTime>,
    pub requirements_met: Vec<(i64, String)>,
}

impl ModuleProgression {
    pub fn is_locked(&self) -> bool {
        self.workflow_state == "locked"
    }

    pub fn is_completed(&self) -> bool {
        self.workflow_state == "completed"
    }

    /// `ContextModuleProgression#outdated?`
    pub fn is_outdated(&self, cm: &ModuleLockMeta, now: NaiveDateTime) -> bool {
        if self.current {
            if let Some(eval_at) = self.evaluated_at {
                if eval_at < cm.updated_at {
                    return true;
                }
                let to_be_unlocked = cm.unlock_at.is_some_and(|u| u > now);
                if cm.unlock_at.is_none() || to_be_unlocked {
                    return false;
                }
                return cm.unlock_at.is_some_and(|u| eval_at < u);
            }
        }
        true
    }
}

/// Attributes emitted by `LockedFor::MODULE_ATTRIBUTES` (`context_module` in `lock_info`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedModuleInfo {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
}

/// Result of `ContextModuleItem#locked_by_module_item?` / `ContextModule#low_level_locked_for?`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleLockOutcome {
    Unlocked,
    Locked(LockedModuleInfo),
    /// `deep_check_if_needed` was true and an outdated/missing progression
    /// requires submission or selective-release evaluation that is not modeled
    /// purely in `Policy`.
    NeedsEvaluation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrereqEval {
    Completed,
    NotCompleted,
    NeedsEvaluation,
}

impl<'a> Policy<'a> {
    /// `ContextModuleItem#locked_by_module_item?(user, deep_check_if_needed:)`
    pub fn item_locked_by_module(
        &self,
        lock_facts: &ModuleLockFacts,
        content_type: &str,
        content_id: i64,
        user: Option<UserId>,
        deep_check_if_needed: bool,
    ) -> ModuleLockOutcome {
        let Some(tags) = lock_facts.item_tags.get(&(content_type.to_string(), content_id)) else {
            return ModuleLockOutcome::Unlocked;
        };
        if tags.is_empty() {
            return ModuleLockOutcome::Unlocked;
        }
        let mut first_locked: Option<LockedModuleInfo> = None;
        let mut needs_eval = false;
        for tag in tags {
            match self.tag_locked_by_module(lock_facts, tag, user, deep_check_if_needed) {
                ModuleLockOutcome::Unlocked => return ModuleLockOutcome::Unlocked,
                ModuleLockOutcome::Locked(info) => {
                    if first_locked.is_none() {
                        first_locked = Some(info);
                    }
                }
                ModuleLockOutcome::NeedsEvaluation => {
                    needs_eval = true;
                }
            }
        }
        if needs_eval {
            ModuleLockOutcome::NeedsEvaluation
        } else {
            match first_locked {
                Some(info) => ModuleLockOutcome::Locked(info),
                None => ModuleLockOutcome::Unlocked,
            }
        }
    }

    /// The modules whose progression [`Self::item_locked_by_module`] reads for
    /// `user` and finds missing, in tag order: Rails' `available_for?` creates
    /// each with `find_or_create_progression` on the way.
    pub fn item_lock_missing_progressions(
        &self,
        lock_facts: &ModuleLockFacts,
        content_type: &str,
        content_id: i64,
        user: Option<UserId>,
    ) -> Vec<i64> {
        let mut out = Vec::new();
        let tags = lock_facts.item_tags.get(&(content_type.to_string(), content_id));
        for tag in tags.map(Vec::as_slice).unwrap_or(&[]) {
            let Some(cm) = lock_facts.modules.get(&tag.module_id).filter(|cm| cm.workflow_state != "deleted") else {
                break;
            };
            if let Ok(uid) = self.module_lock_before_progression(lock_facts, cm, user) {
                if !lock_facts.progressions.contains_key(&(cm.id, uid)) {
                    out.push(cm.id);
                }
            }
            // `all?` stops at the first open tag
            if self.module_locked_for(lock_facts, cm, Some(tag), user, false) == ModuleLockOutcome::Unlocked {
                break;
            }
        }
        out
    }

    /// `ContentTag#locked_for?(user, opts)` -> `ContextModule#low_level_locked_for?`.
    pub fn tag_locked_by_module(
        &self,
        lock_facts: &ModuleLockFacts,
        tag: &ModuleItemTag,
        user: Option<UserId>,
        deep_check_if_needed: bool,
    ) -> ModuleLockOutcome {
        let Some(cm) = lock_facts.modules.get(&tag.module_id) else {
            return ModuleLockOutcome::Unlocked;
        };
        if cm.workflow_state == "deleted" {
            return ModuleLockOutcome::Unlocked;
        }
        self.module_locked_for(lock_facts, cm, Some(tag), user, deep_check_if_needed)
    }

    /// `available_for?` up to its `find_or_create_progression`: `Err` holds
    /// the answer when it returns first, `Ok` the user whose progression it reads.
    fn module_lock_before_progression(
        &self,
        lock_facts: &ModuleLockFacts,
        cm: &ModuleLockMeta,
        user: Option<UserId>,
    ) -> Result<UserId, ModuleLockOutcome> {
        if self.module_read_as_admin(cm, user) {
            return Err(ModuleLockOutcome::Unlocked);
        }

        let now = self.now();
        let active = cm.workflow_state == "active";
        let to_be_unlocked = cm.unlock_at.is_some_and(|u| u > now);
        // `ContextModule#prerequisites` filters to non-deleted modules in the course.
        let has_non_deleted_prereqs = cm
            .prerequisites
            .iter()
            .any(|pid| lock_facts.modules.contains_key(pid));

        // Fast path: `ContextModule#available_for?` line 451
        if active
            && !to_be_unlocked
            && !has_non_deleted_prereqs
            && (cm.completion_requirements.is_empty() || !cm.require_sequential_progress)
        {
            return Err(ModuleLockOutcome::Unlocked);
        }

        if !active {
            return Err(ModuleLockOutcome::Locked(cm.info()));
        }

        if cm.context_type == "Course"
            && self.module_user_has_been_observer(CourseId(cm.context_id), user)
        {
            return Err(if to_be_unlocked {
                ModuleLockOutcome::Locked(cm.info())
            } else {
                ModuleLockOutcome::Unlocked
            });
        }

        let Some(uid) = user else {
            return Err(ModuleLockOutcome::Locked(cm.info()));
        };
        Ok(uid)
    }

    /// `ContextModule#low_level_locked_for?(user, tag:, deep_check_if_needed:)`.
    pub fn module_locked_for(
        &self,
        lock_facts: &ModuleLockFacts,
        cm: &ModuleLockMeta,
        tag: Option<&ModuleItemTag>,
        user: Option<UserId>,
        deep_check_if_needed: bool,
    ) -> ModuleLockOutcome {
        let uid = match self.module_lock_before_progression(lock_facts, cm, user) {
            Ok(uid) => uid,
            Err(outcome) => return outcome,
        };
        let now = self.now();
        let to_be_unlocked = cm.unlock_at.is_some_and(|u| u > now);

        let prog = lock_facts.progressions.get(&(cm.id, uid));
        let avail = match prog {
            Some(p) => !p.is_locked() && !locked_for_tag(cm, tag, p.current_position),
            None => false,
        };
        if avail {
            return if to_be_unlocked {
                ModuleLockOutcome::Locked(cm.info())
            } else {
                ModuleLockOutcome::Unlocked
            };
        }

        if !deep_check_if_needed {
            return ModuleLockOutcome::Locked(cm.info());
        }

        // `evaluate_for(progression)`
        let cid = CourseId(cm.context_id);
        if cm.context_type != "Course" || !self.user_has_course_enrollment(cid, uid) {
            return ModuleLockOutcome::Locked(cm.info());
        }
        // Concluded enrollments: Rails returns existing progression without re-evaluating
        if self.user_enrollments_all_completed(cid, uid) {
            return ModuleLockOutcome::Locked(cm.info());
        }
        // If progression exists and is not outdated, evaluate! is a no-op
        if let Some(p) = prog {
            if !p.is_outdated(cm, now) {
                return ModuleLockOutcome::Locked(cm.info());
            }
        }

        // Outdated or newly created progression: simulate `evaluate!`
        if to_be_unlocked {
            return ModuleLockOutcome::Locked(cm.info());
        }

        // Check `active_prerequisites` (only active modules in the course)
        let mut visiting = HashSet::new();
        visiting.insert(cm.id);
        let initially_locked = prog.map_or(true, ModuleProgression::is_locked);
        if initially_locked {
            for &pid in &cm.prerequisites {
                let Some(pre_cm) = lock_facts.modules.get(&pid) else {
                    continue;
                };
                if pre_cm.workflow_state != "active" {
                    continue;
                }
                match self.eval_prereq_completed(lock_facts, pre_cm, uid, &mut visiting) {
                    PrereqEval::Completed => {}
                    PrereqEval::NotCompleted => return ModuleLockOutcome::Locked(cm.info()),
                    PrereqEval::NeedsEvaluation => return ModuleLockOutcome::NeedsEvaluation,
                }
            }
        }

        // Prerequisites satisfied (and not to_be_unlocked): module is unlocked/started/completed.
        if !cm.require_sequential_progress {
            return ModuleLockOutcome::Unlocked;
        }
        let Some(t) = tag.filter(|t| t.module_id == cm.id) else {
            return ModuleLockOutcome::Unlocked;
        };
        let Some(target_pos) = t.position else {
            return ModuleLockOutcome::Unlocked;
        };

        // Sequential progress: compute `current_position` over active tags.
        if lock_facts.modules_with_da_items.contains(&cm.id)
            || self
                .facts
                .courses
                .get(&cid)
                .is_some_and(|c| c.settings.truthy("conditional_release"))
        {
            return ModuleLockOutcome::NeedsEvaluation;
        }

        let reqs_met = prog.map(|p| p.requirements_met.as_slice()).unwrap_or(&[]);
        let Some(ordered_tags) = lock_facts.module_ordered_tags.get(&cm.id) else {
            return ModuleLockOutcome::NeedsEvaluation;
        };

        let mut current_pos: Option<i32> = None;
        for otag in ordered_tags {
            if otag.workflow_state != "active" {
                continue;
            }
            if let Some(pos) = otag.position {
                current_pos = Some(pos);
            }
            if current_pos.is_some_and(|cp| cp >= target_pos) {
                return ModuleLockOutcome::Unlocked;
            }
            let mut all_met = true;
            for req in cm.completion_requirements.iter().filter(|r| r.id == otag.id) {
                if req_is_met(reqs_met, req) {
                    continue;
                }
                if matches!(
                    req.req_type.as_str(),
                    "must_submit" | "min_score" | "min_percentage"
                ) {
                    return ModuleLockOutcome::NeedsEvaluation;
                }
                all_met = false;
                break;
            }
            if !all_met {
                break;
            }
        }

        if current_pos.is_some_and(|cp| cp < target_pos) {
            ModuleLockOutcome::Locked(cm.info())
        } else {
            ModuleLockOutcome::Unlocked
        }
    }

    fn eval_prereq_completed(
        &self,
        lock_facts: &ModuleLockFacts,
        cm: &ModuleLockMeta,
        uid: UserId,
        visiting: &mut HashSet<i64>,
    ) -> PrereqEval {
        let now = self.now();
        let prog = lock_facts.progressions.get(&(cm.id, uid));
        if let Some(p) = prog {
            if !p.is_outdated(cm, now) {
                return if p.is_completed() {
                    PrereqEval::Completed
                } else {
                    PrereqEval::NotCompleted
                };
            }
        }
        if !visiting.insert(cm.id) {
            // Cycle guard: match Rails skipping dependent_module_to_skip
            return match prog {
                Some(p) if p.is_completed() => PrereqEval::Completed,
                _ => PrereqEval::NotCompleted,
            };
        }
        let res = self.eval_prereq_completed_inner(lock_facts, cm, uid, prog, visiting);
        visiting.remove(&cm.id);
        res
    }

    fn eval_prereq_completed_inner(
        &self,
        lock_facts: &ModuleLockFacts,
        cm: &ModuleLockMeta,
        uid: UserId,
        prog: Option<&ModuleProgression>,
        visiting: &mut HashSet<i64>,
    ) -> PrereqEval {
        let now = self.now();
        if cm.workflow_state != "active" {
            return PrereqEval::NotCompleted;
        }
        if cm.unlock_at.is_some_and(|u| u > now) {
            return PrereqEval::NotCompleted;
        }
        let initially_locked = prog.map_or(true, ModuleProgression::is_locked);
        if initially_locked {
            for &pid in &cm.prerequisites {
                let Some(pre_cm) = lock_facts.modules.get(&pid) else {
                    continue;
                };
                if pre_cm.workflow_state != "active" {
                    continue;
                }
                match self.eval_prereq_completed(lock_facts, pre_cm, uid, visiting) {
                    PrereqEval::Completed => {}
                    PrereqEval::NotCompleted => return PrereqEval::NotCompleted,
                    PrereqEval::NeedsEvaluation => return PrereqEval::NeedsEvaluation,
                }
            }
        }
        // `evaluate_requirements_met`
        if cm.completion_requirements.is_empty() {
            return PrereqEval::Completed;
        }
        let reqs_met = prog.map(|p| p.requirements_met.as_slice()).unwrap_or(&[]);
        let mut met_count: i32 = 0;
        let mut any_unmet = false;
        let mut any_needs_eval = false;
        for req in &cm.completion_requirements {
            if req_is_met(reqs_met, req) {
                met_count += 1;
            } else if matches!(
                req.req_type.as_str(),
                "must_submit" | "min_score" | "min_percentage"
            ) {
                any_needs_eval = true;
                any_unmet = true;
            } else {
                any_unmet = true;
            }
        }
        let count_needed = cm.requirement_count.unwrap_or(0);
        if (count_needed > 0 && met_count >= count_needed) || !any_unmet {
            return PrereqEval::Completed;
        }
        if any_needs_eval || lock_facts.modules_with_da_items.contains(&cm.id) {
            return PrereqEval::NeedsEvaluation;
        }
        PrereqEval::NotCompleted
    }

    /// `ContextModule#grants_right?(user, :read_as_admin)`
    fn module_read_as_admin(&self, cm: &ModuleLockMeta, user: Option<UserId>) -> bool {
        if cm.context_type != "Course" {
            return false;
        }
        let Some(course) = self.facts.courses.get(&CourseId(cm.context_id)) else {
            return false;
        };
        if self.grants(course, user, "read_as_admin") {
            return true;
        }
        user.is_some()
            && (self.grants(course, user, "manage_course_content_add")
                || self.grants(course, user, "manage_course_content_edit")
                || self.grants(course, user, "manage_course_content_delete"))
    }

    /// `Course#user_has_been_observer?(user)`: non-deleted `ObserverEnrollment`
    fn module_user_has_been_observer(&self, cid: CourseId, user: Option<UserId>) -> bool {
        let Some(uid) = user else {
            return false;
        };
        self.facts.enrollments.iter().any(|e| {
            e.course == cid
                && e.user == uid
                && e.kind == EnrollmentType::Observer
                && !e.deleted()
        })
    }

    fn user_has_course_enrollment(&self, cid: CourseId, uid: UserId) -> bool {
        self.facts
            .enrollments
            .iter()
            .any(|e| e.course == cid && e.user == uid && !e.deleted())
    }

    fn user_enrollments_all_completed(&self, cid: CourseId, uid: UserId) -> bool {
        let mut any = false;
        for e in &self.facts.enrollments {
            if e.course == cid && e.user == uid && !e.deleted() {
                any = true;
                if e.date_state != DateState::Completed {
                    return false;
                }
            }
        }
        any
    }
}

fn locked_for_tag(
    cm: &ModuleLockMeta,
    tag: Option<&ModuleItemTag>,
    current_position: Option<i32>,
) -> bool {
    let Some(t) = tag else {
        return false;
    };
    if t.module_id != cm.id || !cm.require_sequential_progress {
        return false;
    }
    match (current_position, t.position) {
        (Some(cp), Some(tp)) => cp < tp,
        _ => false,
    }
}

fn req_is_met(reqs_met: &[(i64, String)], req: &ModuleCompletionReq) -> bool {
    if req.req_type == "must_view" {
        // `CompletedRequirementCalculator#check_view_requirements`: any completed
        // requirement for the same tag satisfies `must_view`.
        reqs_met.iter().any(|(id, _)| *id == req.id)
    } else {
        reqs_met
            .iter()
            .any(|(id, ty)| *id == req.id && ty == &req.req_type)
    }
}

// ============================================================================
// Psych YAML parsers for context_modules & context_module_progressions
// ============================================================================

fn yaml_hash_get<'a>(h: &'a yaml_rust2::yaml::Hash, key: &str) -> Option<&'a Yaml> {
    h.get(&Yaml::String(format!(":{key}")))
        .or_else(|| h.get(&Yaml::String(key.to_string())))
        .filter(|v| !v.is_null())
}

fn yaml_to_i64(v: &Yaml) -> Option<i64> {
    match v {
        Yaml::Integer(i) => Some(*i),
        Yaml::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn yaml_to_str(v: &Yaml) -> Option<&str> {
    v.as_str().map(|s| s.trim_start_matches(':'))
}

pub fn parse_prerequisites(raw: Option<&str>) -> Vec<i64> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(mut docs) = YamlLoader::load_from_str(text) else {
        return vec![];
    };
    let Some(Yaml::Array(arr)) = docs.pop() else {
        return vec![];
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(h) = item.as_hash() else {
            continue;
        };
        let ty = yaml_hash_get(h, "type").and_then(yaml_to_str);
        if ty != Some("context_module") {
            continue;
        }
        if let Some(id) = yaml_hash_get(h, "id").and_then(yaml_to_i64) {
            out.push(id);
        }
    }
    out
}

pub fn parse_completion_requirements(raw: Option<&str>) -> Vec<ModuleCompletionReq> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(mut docs) = YamlLoader::load_from_str(text) else {
        return vec![];
    };
    let Some(Yaml::Array(arr)) = docs.pop() else {
        return vec![];
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(h) = item.as_hash() else {
            continue;
        };
        let Some(id) = yaml_hash_get(h, "id").and_then(yaml_to_i64) else {
            continue;
        };
        let Some(ty) = yaml_hash_get(h, "type").and_then(yaml_to_str) else {
            continue;
        };
        out.push(ModuleCompletionReq {
            id,
            req_type: ty.to_string(),
        });
    }
    out
}

pub fn parse_requirements_met(raw: Option<&str>) -> Vec<(i64, String)> {
    parse_completion_requirements(raw)
        .into_iter()
        .map(|r| (r.id, r.req_type))
        .collect()
}

// ============================================================================
// Loader
// ============================================================================

#[derive(FromRow)]
struct ItemTagRow {
    tag_id: i64,
    content_type: String,
    content_id: i64,
    context_module_id: i64,
    position: Option<i32>,
    workflow_state: String,
    cm_context_type: String,
    cm_context_id: i64,
}

#[derive(FromRow)]
struct ContextModuleLockRow {
    id: i64,
    context_type: String,
    context_id: i64,
    name: Option<String>,
    workflow_state: String,
    unlock_at: Option<NaiveDateTime>,
    updated_at: NaiveDateTime,
    prerequisites: Option<String>,
    require_sequential_progress: Option<bool>,
    completion_requirements: Option<String>,
    requirement_count: Option<i32>,
}

#[derive(FromRow)]
struct ProgressionRow {
    context_module_id: i64,
    user_id: i64,
    workflow_state: String,
    current_position: Option<i32>,
    current: Option<bool>,
    evaluated_at: Option<NaiveDateTime>,
    requirements_met: Option<String>,
}

#[derive(FromRow)]
struct OrderedTagRow {
    id: i64,
    context_module_id: i64,
    position: Option<i32>,
    workflow_state: String,
}

/// Loads `ModuleLockFacts` for the given `(content_type, content_id)` pairs
/// and `users`.
pub async fn load_module_locks(
    pool: &PgPool,
    items: &[(&str, i64)],
    users: &[UserId],
) -> Result<ModuleLockFacts, sqlx::Error> {
    if items.is_empty() {
        return Ok(ModuleLockFacts::default());
    }

    // Group item IDs by content_type (typically a single type per call)
    let mut by_type: HashMap<&str, Vec<i64>> = HashMap::new();
    for &(ty, id) in items {
        by_type.entry(ty).or_default().push(id);
    }

    let mut facts = ModuleLockFacts::default();
    let mut course_ids: BTreeSet<i64> = BTreeSet::new();
    let mut non_course_mod_ids: BTreeSet<i64> = BTreeSet::new();

    for (ty, mut ids) in by_type {
        ids.sort_unstable();
        ids.dedup();
        let rows: Vec<ItemTagRow> = sqlx::query_as(
            "SELECT ct.id AS tag_id, ct.content_type, ct.content_id,
                    ct.context_module_id, ct.position, ct.workflow_state,
                    cm.context_type AS cm_context_type, cm.context_id AS cm_context_id
             FROM public.content_tags ct
             JOIN public.context_modules cm ON cm.id = ct.context_module_id
             WHERE ct.content_type = $1
               AND ct.content_id = ANY($2)
               AND ct.tag_type = 'context_module'
               AND ct.workflow_state <> 'deleted'
               AND cm.workflow_state <> 'deleted'
             ORDER BY ct.id ASC",
        )
        .bind(ty)
        .bind(&ids)
        .fetch_all(pool)
        .await?;

        for r in rows {
            if r.cm_context_type == "Course" {
                course_ids.insert(r.cm_context_id);
            } else {
                non_course_mod_ids.insert(r.context_module_id);
            }
            facts
                .item_tags
                .entry((r.content_type, r.content_id))
                .or_default()
                .push(ModuleItemTag {
                    tag_id: r.tag_id,
                    module_id: r.context_module_id,
                    position: r.position,
                    workflow_state: r.workflow_state,
                });
        }
    }

    if facts.item_tags.is_empty() {
        return Ok(facts);
    }

    // Load all non-deleted context_modules for the touched courses (so prerequisites resolve)
    let cid_vec: Vec<i64> = course_ids.into_iter().collect();
    let other_mod_vec: Vec<i64> = non_course_mod_ids.into_iter().collect();
    let mod_rows: Vec<ContextModuleLockRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, name, workflow_state, unlock_at,
                updated_at, prerequisites, require_sequential_progress,
                completion_requirements, requirement_count
         FROM public.context_modules
         WHERE workflow_state <> 'deleted'
           AND ((context_type = 'Course' AND context_id = ANY($1)) OR id = ANY($2))",
    )
    .bind(&cid_vec)
    .bind(&other_mod_vec)
    .fetch_all(pool)
    .await?;

    let mut all_mod_ids: Vec<i64> = Vec::with_capacity(mod_rows.len());
    let mut seq_mod_ids: Vec<i64> = Vec::new();
    for r in mod_rows {
        all_mod_ids.push(r.id);
        let req_seq = r.require_sequential_progress.unwrap_or(false);
        if req_seq {
            seq_mod_ids.push(r.id);
        }
        let prerequisites = parse_prerequisites(r.prerequisites.as_deref());
        let completion_requirements =
            parse_completion_requirements(r.completion_requirements.as_deref());
        facts.modules.insert(
            r.id,
            ModuleLockMeta {
                id: r.id,
                context_type: r.context_type,
                context_id: r.context_id,
                name: r.name,
                workflow_state: r.workflow_state,
                unlock_at: r.unlock_at,
                updated_at: r.updated_at,
                require_sequential_progress: req_seq,
                prerequisites,
                completion_requirements,
                requirement_count: r.requirement_count,
            },
        );
    }

    if !all_mod_ids.is_empty() && !users.is_empty() {
        let user_ids: Vec<i64> = users
            .iter()
            .map(|u| u.0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let prows: Vec<ProgressionRow> = sqlx::query_as(
            "SELECT context_module_id, user_id, workflow_state, current_position,
                    current, evaluated_at, requirements_met
             FROM public.context_module_progressions
             WHERE context_module_id = ANY($1) AND user_id = ANY($2)",
        )
        .bind(&all_mod_ids)
        .bind(&user_ids)
        .fetch_all(pool)
        .await?;
        for r in prows {
            facts.progressions.insert(
                (r.context_module_id, UserId(r.user_id)),
                ModuleProgression {
                    workflow_state: r.workflow_state,
                    current_position: r.current_position,
                    current: r.current.unwrap_or(false),
                    evaluated_at: r.evaluated_at,
                    requirements_met: parse_requirements_met(r.requirements_met.as_deref()),
                },
            );
        }
    }

    // For sequential modules, load ordered content_tags and check DA overrides
    if !seq_mod_ids.is_empty() {
        let trows: Vec<OrderedTagRow> = sqlx::query_as(
            "SELECT id, context_module_id, position, workflow_state
             FROM public.content_tags
             WHERE context_module_id = ANY($1)
               AND tag_type = 'context_module'
               AND workflow_state <> 'deleted'
             ORDER BY position ASC NULLS LAST, title ASC NULLS LAST, id ASC",
        )
        .bind(&seq_mod_ids)
        .fetch_all(pool)
        .await?;
        for r in trows {
            facts
                .module_ordered_tags
                .entry(r.context_module_id)
                .or_default()
                .push(ModuleOrderedTag {
                    id: r.id,
                    position: r.position,
                    workflow_state: r.workflow_state,
                });
        }
    }

    // Detect modules with DA overrides (module-level or item-level)
    if !all_mod_ids.is_empty() {
        let da_mods: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT ao.context_module_id
             FROM public.assignment_overrides ao
             WHERE ao.workflow_state = 'active'
               AND ao.context_module_id = ANY($1)
             UNION
             SELECT DISTINCT ct.context_module_id
             FROM public.content_tags ct
             JOIN public.wiki_pages wp ON ct.content_type = 'WikiPage' AND wp.id = ct.content_id
             WHERE ct.context_module_id = ANY($1)
               AND ct.workflow_state <> 'deleted'
               AND wp.only_visible_to_overrides = true
             UNION
             SELECT DISTINCT ct.context_module_id
             FROM public.content_tags ct
             JOIN public.assignments a ON ct.content_type = 'Assignment' AND a.id = ct.content_id
             WHERE ct.context_module_id = ANY($1)
               AND ct.workflow_state <> 'deleted'
               AND a.only_visible_to_overrides = true
             UNION
             SELECT DISTINCT ct.context_module_id
             FROM public.content_tags ct
             JOIN public.discussion_topics dt ON ct.content_type = 'DiscussionTopic' AND dt.id = ct.content_id
             WHERE ct.context_module_id = ANY($1)
               AND ct.workflow_state <> 'deleted'
               AND dt.only_visible_to_overrides = true",
        )
        .bind(&all_mod_ids)
        .fetch_all(pool)
        .await?;
        facts.modules_with_da_items = da_mods.into_iter().collect();
    }

    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn parses_psych_prereqs_and_requirements() {
        let prereqs = parse_prerequisites(Some(
            "---\n- :id: 10\n  :type: context_module\n  :name: Module 1\n- :id: 20\n  :type: other\n",
        ));
        assert_eq!(prereqs, vec![10]);

        let reqs = parse_completion_requirements(Some(
            "---\n- :id: 42\n  :type: must_mark_done\n- :id: 43\n  :type: must_view\n",
        ));
        assert_eq!(
            reqs,
            vec![
                ModuleCompletionReq {
                    id: 42,
                    req_type: "must_mark_done".into()
                },
                ModuleCompletionReq {
                    id: 43,
                    req_type: "must_view".into()
                },
            ]
        );
        assert_eq!(parse_prerequisites(Some("--- []\n")), Vec::<i64>::new());
    }

    #[test]
    fn progression_outdated_checks_timestamps() {
        let t1 = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let t2 = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let t3 = NaiveDate::from_ymd_opt(2026, 11, 22).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let cm = ModuleLockMeta {
            id: 1,
            context_type: "Course".into(),
            context_id: 1,
            name: Some("M1".into()),
            workflow_state: "active".into(),
            unlock_at: Some(t2),
            updated_at: t1,
            require_sequential_progress: false,
            prerequisites: vec![],
            completion_requirements: vec![],
            requirement_count: None,
        };
        let p = ModuleProgression {
            workflow_state: "locked".into(),
            current_position: None,
            current: true,
            evaluated_at: Some(t1),
            requirements_met: vec![],
        };
        // Before unlock_at: still to_be_unlocked -> not outdated
        assert!(!p.is_outdated(&cm, t1));
        // After unlock_at, evaluated before unlock_at -> outdated
        assert!(p.is_outdated(&cm, t3));
    }
}
