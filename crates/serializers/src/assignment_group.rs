//! `Api::V1::AssignmentGroup#assignment_group_json` (`lib/api/v1/assignment_group.rb`).

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::assignment::{AssignmentArgs, AssignmentSubmission, AssignmentView, MasterCourseStatus, yaml_hash_to_json_value};
use crate::{Json, Unported, opt};

#[derive(Clone, Debug)]
pub struct AssignmentGroupArgs<'a> {
    pub group: i64,
    pub includes: &'a [String],
    pub override_assignment_dates: bool,
    pub exclude_response_fields: &'a [String],
    pub stringify_json_ids: bool,
    /// Pre-filtered assignment ids for this group (in order), when `include[]=assignments`.
    pub assignments: &'a [i64],
    pub include_overrides: bool,
    pub include_score_statistics: bool,
    pub include_assessment_requests: bool,
    pub master_course_status: Option<MasterCourseStatus>,
    /// `assignment_id` -> submission id(s), when `include[]=submission`.
    pub submissions: Option<&'a HashMap<i64, Vec<i64>>>,
    pub observed_users: bool,
    pub empty_visibility_when_everyone: bool,
}

impl Default for AssignmentGroupArgs<'_> {
    fn default() -> Self {
        Self {
            group: 0,
            includes: &[],
            override_assignment_dates: true,
            exclude_response_fields: &[],
            stringify_json_ids: false,
            assignments: &[],
            include_overrides: false,
            include_score_statistics: false,
            include_assessment_requests: false,
            master_course_status: None,
            submissions: None,
            observed_users: false,
            empty_visibility_when_everyone: false,
        }
    }
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// `AssignmentGroup#rules_hash(stringify_json_ids:)`.
pub fn rules_hash(rules: Option<&str>, stringify_json_ids: bool) -> Map<String, Value> {
    let mut map = Map::new();
    let Some(raw) = rules else {
        return map;
    };
    for line in raw.split('\n') {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        if key == "never_drop" {
            let item = if stringify_json_ids {
                Value::String(val.to_string())
            } else {
                Value::Number(ruby_to_i(val).into())
            };
            match map.get_mut("never_drop") {
                Some(Value::Array(arr)) => arr.push(item),
                _ => {
                    map.insert("never_drop".into(), Value::Array(vec![item]));
                }
            }
        } else {
            map.insert(key.to_string(), Value::Number(ruby_to_i(val).into()));
        }
    }
    map
}

fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    let n: i64 = digits.parse().unwrap_or(0);
    if neg { -n } else { n }
}

impl AssignmentView<'_> {
    /// `Api::V1::AssignmentGroup#assignment_group_json`.
    pub fn assignment_group_json(&self, args: &AssignmentGroupArgs) -> Json {
        let g = self
            .rows
            .assignment_groups
            .get(&args.group)
            .unwrap_or_else(|| panic!("assignment_group {} not loaded", args.group));
        let has_i = |name: &str| has(args.includes, name);

        let mut hash = Map::new();
        hash.insert("id".into(), g.id.into());
        hash.insert("name".into(), opt(g.name.clone()));
        hash.insert("position".into(), opt(g.position));
        hash.insert("group_weight".into(), opt(g.group_weight));
        hash.insert("sis_source_id".into(), opt(g.sis_source_id.clone()));
        hash.insert("integration_data".into(), yaml_hash_to_json_value(g.integration_data.as_deref())?);
        hash.insert(
            "rules".into(),
            Value::Object(rules_hash(g.rules.as_deref(), args.stringify_json_ids)),
        );

        if has_i("assignments") {
            let exclude_closed = has(args.exclude_response_fields, "in_closed_grading_period");
            let has_closed_gps = self
                .rows
                .course_extras
                .get(&g.context_id)
                .is_some_and(|c| c.has_closed_grading_periods);
            if !exclude_closed && has_closed_gps && !args.assignments.is_empty() {
                return Err(Unported("assignment_group_json in_closed_grading_period with closed grading periods"));
            }

            let mut asg_excludes = args.exclude_response_fields.to_vec();
            if !asg_excludes.iter().any(|x| x == "in_closed_grading_period") {
                asg_excludes.push("in_closed_grading_period".into());
            }

            let mut any_in_closed = false;
            let mut list = Vec::with_capacity(args.assignments.len());
            for &aid in args.assignments {
                let sub = if has_i("submission") {
                    args.submissions.and_then(|map| {
                        if args.observed_users {
                            let slice = map.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
                            Some(AssignmentSubmission::Many(slice))
                        } else {
                            map.get(&aid).and_then(|v| v.first().copied()).map(AssignmentSubmission::One)
                        }
                    })
                } else {
                    None
                };

                let mut aj = self.assignment_json(&AssignmentArgs {
                    assignment: aid,
                    include_discussion_topic: has_i("discussion_topic"),
                    include_all_dates: has_i("all_dates"),
                    include_can_edit: has_i("can_edit"),
                    include_module_ids: has_i("module_ids"),
                    include_grades_published: has_i("grades_published"),
                    override_dates: args.override_assignment_dates,
                    include_visibility: has_i("assignment_visibility"),
                    include_score_statistics: args.include_score_statistics,
                    exclude_response_fields: &asg_excludes,
                    include_overrides: args.include_overrides,
                    submission: sub,
                    submission_includes: args.includes,
                    master_course_status: args.master_course_status,
                    include_assessment_requests: args.include_assessment_requests,
                    include_checkpoints: has_i("checkpoints"),
                    include_has_rubric: has_i("has_rubric"),
                    include_peer_review: has_i("peer_review"),
                    empty_visibility_when_everyone: args.empty_visibility_when_everyone,
                    ..AssignmentArgs::default()
                })?;

                if !exclude_closed {
                    let in_closed = false;
                    aj.insert("in_closed_grading_period".into(), in_closed.into());
                    any_in_closed = any_in_closed || in_closed;
                }
                list.push(Value::Object(aj));
            }
            hash.insert("assignments".into(), Value::Array(list));
            if !exclude_closed {
                hash.insert("any_assignment_in_closed_grading_period".into(), any_in_closed.into());
            }
        }

        Ok(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_rules_hash() {
        let m = rules_hash(Some("drop_lowest:2\ndrop_highest:1\nnever_drop:12\nnever_drop:14\n"), false);
        assert_eq!(Value::Object(m), json!({"drop_lowest": 2, "drop_highest": 1, "never_drop": [12, 14]}));
        let m_str = rules_hash(Some("drop_lowest:1\nnever_drop:12\n"), true);
        assert_eq!(Value::Object(m_str), json!({"drop_lowest": 1, "never_drop": ["12"]}));
    }
}
