//! The `FeatureFlags::Hooks` methods the YAML names (`lib/feature_flags/hooks.rs`).
//! `after_state_change_proc` hooks are not here: they only run on writes.

use serde_json::{Map, Value, json};

use crate::defs::State;
use crate::eval::{Env, EvalError, Kind, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibleOn {
    ProjectLhotse,
    Tier,
    QuizzesNext,
    DocviewerIwork,
    UsageMetrics,
    Oak,
    OakForUsers,
    OakForTeachers,
    StudyAssist,
    A11yChecker,
    BlockContentEditor,
}

impl VisibleOn {
    pub fn parse(name: &str) -> Option<VisibleOn> {
        Some(match name {
            "project_lhotse_visible_on_hook" => VisibleOn::ProjectLhotse,
            "tier_1_visible_on_hook" | "tier_2_visible_on_hook" | "tier_3_visible_on_hook" => {
                VisibleOn::Tier
            }
            "quizzes_next_visible_on_hook" => VisibleOn::QuizzesNext,
            "docviewer_enable_iwork_visible_on_hook" => VisibleOn::DocviewerIwork,
            "usage_metrics_allowed_hook" => VisibleOn::UsageMetrics,
            "oak_visible_on_hook" => VisibleOn::Oak,
            "oak_for_users_visible_on_hook" => VisibleOn::OakForUsers,
            "oak_for_teachers_visible_on_hook" => VisibleOn::OakForTeachers,
            "study_assist_visible_on_hook" => VisibleOn::StudyAssist,
            "a11y_checker_flag_enabled" => VisibleOn::A11yChecker,
            "block_content_editor_flag_enabled" => VisibleOn::BlockContentEditor,
            _ => return None,
        })
    }

    pub async fn call(self, env: &Env<'_>, target: &Target) -> Result<bool, EvalError> {
        Ok(match self {
            VisibleOn::ProjectLhotse => false,
            VisibleOn::Tier => true,
            VisibleOn::QuizzesNext => {
                setting_present(root_settings(target), &["provision", "lti"])
            }
            // the region predicates are false without a database region, which
            // test and OSS installs don't set, so only the override counts
            VisibleOn::DocviewerIwork => {
                setting_present(root_settings(target), &["docviewer_enable_iwork_files"])
            }
            VisibleOn::UsageMetrics => {
                setting_present(root_settings(target), &["enable_usage_metrics"])
            }
            VisibleOn::Oak => oak_visible(env),
            VisibleOn::OakForUsers => {
                let (Kind::User(user), Some(root)) = (&target.kind, env.domain_root_account_id) else {
                    return Ok(false);
                };
                oak_visible(env) && oak_permitted(env, target, *user, root).await?
            }
            VisibleOn::OakForTeachers => Box::pin(env.feature_enabled(target, "oak_for_admins")).await?,
            VisibleOn::StudyAssist => Box::pin(env.feature_enabled(target, "study_assist")).await?,
            VisibleOn::A11yChecker => shadow_flag_enabled(env, target, "a11y_checker").await?,
            VisibleOn::BlockContentEditor => {
                shadow_flag_enabled(env, target, "block_content_editor").await?
            }
        })
    }
}

/// `Hooks.shadow_flag_enabled?`: the flag on the account, or a course's account.
async fn shadow_flag_enabled(env: &Env<'_>, target: &Target, flag: &str) -> Result<bool, EvalError> {
    match &target.kind {
        Kind::Account { .. } => Box::pin(env.feature_enabled(target, flag)).await,
        Kind::Course { course, .. } => {
            let account = Target::account(env, course.account_id).await?;
            Box::pin(env.feature_enabled(&account, flag)).await
        }
        Kind::User(_) => Ok(false),
    }
}

// These hooks only apply to account and course definitions. Lookup
// checks applies_to before dispatching the hook.
fn root_settings(target: &Target) -> Option<&str> {
    target.root_account.as_ref()?.settings.as_deref()
}

fn oak_visible(env: &Env<'_>) -> bool {
    env.local || matches!(
        std::env::var("CANVAS_DATABASE_REGION").as_deref(),
        Ok("us-east-1" | "us-west-2" | "eu-central-1" | "eu-west-1" | "ap-southeast-2")
    )
}

/// Oak::PermissionChecker.user_permitted? uses both account permissions
/// and course permissions, including role overrides and inherited flags.
async fn oak_permitted(env: &Env<'_>, target: &Target, id: i64, root_id: i64) -> Result<bool, EvalError> {
    use canvas_policy::Policy;
    use canvas_policy::facts::CourseState;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_policy::load::{Scope, load};

    let root = Target::account(env, root_id).await?;
    let legacy = Box::pin(env.feature_enabled(&root, "ignite_agent_enabled")).await?;
    if legacy && Box::pin(env.feature_enabled(target, "ignite_agent_enabled_for_user")).await? {
        return Ok(true);
    }
    let admins = Box::pin(env.feature_enabled(&root, "oak_for_admins")).await?;
    let teachers = Box::pin(env.feature_enabled(&root, "oak_for_teachers")).await?;
    if !(legacy || admins || teachers) {
        return Ok(false);
    }
    let user = UserId(id);
    let account = AccountId(root_id);
    let facts = load(env.pool, &Scope {
        users: vec![user],
        accounts: vec![account],
        courses: vec![],
    }).await?;
    let Some(root) = facts.accounts.get(&account) else { return Ok(false) };
    let now = chrono::Utc::now().naive_utc();
    let mut flags = crate::policy::PolicyFlags::new(env.registry);
    Box::pin(flags.settle(env, |features| {
        let policy = Policy::new(&facts, features, now);
        (legacy && policy.grants(root, Some(user), "manage_account_settings"))
            || (admins && policy.grants(root, Some(user), "access_oak"))
            || (teachers && facts.enrollments.iter().any(|e| {
                e.user == user && facts.courses.get(&e.course).is_some_and(|course| {
                    course.root_account == account && course.state != CourseState::Deleted
                        && policy.grants(course, Some(user), "access_oak_teacher")
                })
            }))
    })).await
}

/// `settings.dig(*path).present?` over the YAML Rails stores. Keys may be
/// symbols (`:provision`) or strings.
fn setting_present(settings: Option<&str>, path: &[&str]) -> bool {
    use yaml_rust2::{Yaml, YamlLoader};
    let Some(doc) = settings.and_then(|s| YamlLoader::load_from_str(s).ok()?.into_iter().next())
    else {
        return false;
    };
    let mut cur = &doc;
    for key in path {
        let Yaml::Hash(h) = cur else { return false };
        let found = h.iter().find(|(k, _)| {
            k.as_str()
                .is_some_and(|k| k == *key || k.strip_prefix(':') == Some(key))
        });
        match found {
            Some((_, v)) => cur = v,
            None => return false,
        }
    }
    match cur {
        Yaml::Null | Yaml::BadValue | Yaml::Boolean(false) => false,
        Yaml::String(s) => !s.trim().is_empty(),
        Yaml::Hash(h) => !h.is_empty(),
        Yaml::Array(a) => !a.is_empty(),
        _ => true,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    FinalGradesOverride,
    UseSemiColonSeparators,
    AutodetectSeparators,
    K6Theme,
    StickersNeedAssignmentEnhancements,
    OnlyAdminsDuringEapBlockContentEditor,
    OnlyAdminsDuringEapA11yChecker,
}

impl Transition {
    pub fn parse(name: &str) -> Option<Transition> {
        Some(match name {
            "final_grades_override_custom_transition_hook" => Transition::FinalGradesOverride,
            "use_semi_colon_field_separators_in_gradebook_exports_custom_transition_hook" => {
                Transition::UseSemiColonSeparators
            }
            "autodetect_field_separators_for_gradebook_exports_custom_transition_hook" => {
                Transition::AutodetectSeparators
            }
            "k6_theme_hook" => Transition::K6Theme,
            "assignment_enhancements_prereq_for_stickers_hook" => {
                Transition::StickersNeedAssignmentEnhancements
            }
            "only_admins_can_enable_block_content_editor_during_eap" => {
                Transition::OnlyAdminsDuringEapBlockContentEditor
            }
            "only_admins_can_enable_a11y_checker_during_eap" => {
                Transition::OnlyAdminsDuringEapA11yChecker
            }
            _ => return None,
        })
    }

    /// Edits `t` in place, as the Ruby hook edits its `transitions` hash.
    pub async fn call(
        self,
        env: &Env<'_>,
        user: Option<i64>,
        target: &Target,
        from: &str,
        t: &mut Map<String, Value>,
    ) -> Result<(), EvalError> {
        match self {
            Transition::FinalGradesOverride => match &target.kind {
                Kind::Course { .. } => {
                    entry(t, "off");
                    entry(t, "on");
                    if from == "on" {
                        set(t, "off", "locked", json!(true));
                    }
                }
                Kind::Account { .. } => {
                    entry(t, "off");
                    entry(t, "on");
                    entry(t, "allowed");
                    match from {
                        "allowed" => set(t, "off", "locked", json!(true)),
                        "on" => {
                            set(t, "off", "locked", json!(true));
                            set(t, "allowed", "locked", json!(true));
                        }
                        _ => {}
                    }
                }
                Kind::User(_) => {
                    entry(t, "off");
                    entry(t, "on");
                }
            },
            Transition::UseSemiColonSeparators => {
                if Box::pin(env.feature_enabled(target, "autodetect_field_separators_for_gradebook_exports")).await? {
                    set(t, "on", "locked", json!(true));
                    set(t, "on", "warning", json!("This feature can't be enabled while autodetection of field separators is enabled"));
                }
            }
            Transition::AutodetectSeparators => {
                if Box::pin(env.feature_enabled(target, "use_semi_colon_field_separators_in_gradebook_exports")).await? {
                    set(t, "on", "locked", json!(true));
                    set(t, "on", "warning", json!("This feature can't be enabled while semicolons are forced to be field separators"));
                }
            }
            Transition::K6Theme => {
                set(t, "on", "message", json!("Enabling the Elementary Theme will change the font in the Canvas interface and simplify the Course Navigation Menu for all users in your course."));
                set(t, "on", "reload_page", json!(true));
                set(t, "off", "message", json!("Disabling the Elementary Theme will change the font in the Canvas interface for all users in your course."));
                set(t, "off", "reload_page", json!(true));
            }
            Transition::StickersNeedAssignmentEnhancements => {
                if !Box::pin(env.feature_allowed(target, "assignments_2_student")).await? {
                    set(t, "on", "locked", json!(true));
                    set(t, "on", "warning", json!("'Assignment Enhancements - Student' must first be enabled in order to enable 'Submission Stickers'"));
                }
            }
            Transition::OnlyAdminsDuringEapBlockContentEditor => {
                only_admins_during_eap(env, user, target, "block_content_editor", false, t).await?
            }
            Transition::OnlyAdminsDuringEapA11yChecker => {
                only_admins_during_eap(env, user, target, "a11y_checker", true, t).await?
            }
        }
        Ok(())
    }
}

async fn only_admins_during_eap(
    env: &Env<'_>,
    user: Option<i64>,
    target: &Target,
    flag: &str,
    allow_subaccount_admins: bool,
    t: &mut Map<String, Value>,
) -> Result<(), EvalError> {
    let enabled = shadow_flag_enabled(env, target, flag).await?;
    let admin = match user {
        None => false,
        Some(user) => {
            env.site_admin_reader(Some(user)).await?
                || match (&target.kind, &target.root_account) {
                    (Kind::User(_), _) | (_, None) => false,
                    (_, Some(root)) => {
                        let mut accounts = vec![root.id];
                        if allow_subaccount_admins {
                            accounts.push(match &target.kind {
                                Kind::Course { course, .. } => course.account_id,
                                _ => target.context.id(),
                            });
                        }
                        canvas_db::grants::has_account_user(env.pool, user, &accounts)
                            .await?
                    }
                }
        }
    };
    if enabled && admin {
        return Ok(());
    }
    for s in [State::On, State::Off, State::Allowed, State::AllowedOn] {
        set(t, s.as_str(), "locked", json!(true));
    }
    Ok(())
}

fn entry<'m>(t: &'m mut Map<String, Value>, state: &str) -> &'m mut Map<String, Value> {
    t.entry(state)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .expect("a transition is a hash")
}

fn set(t: &mut Map<String, Value>, state: &str, key: &str, v: Value) {
    entry(t, state).insert(key.to_string(), v);
}

#[cfg(test)]
mod tests {
    use super::setting_present;

    #[test]
    fn reads_ruby_settings_yaml() {
        let s = "---\n:provision:\n  lti: https://x\n:enable_usage_metrics: false\n";
        assert!(setting_present(Some(s), &["provision", "lti"]));
        assert!(!setting_present(Some(s), &["enable_usage_metrics"]));
        assert!(!setting_present(Some("--- {}\n"), &["provision", "lti"]));
        assert!(!setting_present(None, &["x"]));
    }
}
