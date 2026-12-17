//! QuizStatistics student and item analysis CSVs share attempt selection and
//! question statistics with the HTTP reports.
use super::*;
use canvas_web_core::stringex::strip_html_tags;

#[derive(Default)]
pub struct CsvStudent {
    pub name: Option<String>,
    pub sis: Option<String>,
    pub sections: Vec<(i64, String, Option<String>)>,
}

fn append(out: &mut String, row: &[Option<String>]) {
    for (i, cell) in row.iter().enumerate() {
        if i > 0 {
            out.push(',')
        }
        let Some(text) = cell else { continue };
        if text.is_empty() || text.contains([',', '"', '\r', '\n']) {
            out.push('"');
            out.push_str(&text.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(text)
        }
    }
    out.push('\n')
}

fn item_csv(summary: &Summary) -> String {
    let mut out = String::from(
        "Question Id,Question Title,Answered Student Count,Top Student Count,Middle Student Count,Bottom Student Count,Quiz Question Count,Correct Student Count,Wrong Student Count,Correct Student Ratio,Wrong Student Ratio,Correct Top Student Count,Correct Middle Student Count,Correct Bottom Student Count,Variance,Standard Deviation,Difficulty Index,Alpha,Point Biserial of Correct",
    );
    let width = summary
        .items
        .iter()
        .map(|i| i.answers.len())
        .max()
        .unwrap_or_default();
    for i in 2..=width {
        out.push_str(&format!(",Point Biserial of Distractor {i}"))
    }
    out.push('\n');
    for (item, (id, metrics)) in summary.items.iter().zip(item_analysis(summary)) {
        let mut row = vec![
            Some(id),
            Some(strip_html_tags(&rto_s(item.question.get("question_text")))),
        ];
        for key in [
            "answered_student_count",
            "top_student_count",
            "middle_student_count",
            "bottom_student_count",
            "quiz_question_count",
            "correct_student_count",
            "incorrect_student_count",
            "correct_student_ratio",
            "incorrect_student_ratio",
            "correct_top_student_count",
            "correct_middle_student_count",
            "correct_bottom_student_count",
            "variance",
            "stdev",
            "difficulty_index",
            "alpha",
        ] {
            let value = if key == "quiz_question_count" {
                summary.items.len().to_string()
            } else if key == "alpha" && metrics.get(key).is_none_or(Value::is_null) {
                "N/A".into()
            } else {
                rto_s(metrics.get(key))
            };
            row.push(Some(value));
        }
        for i in 0..width {
            let value = metrics
                .get("point_biserials")
                .and_then(|v| v.get(i))
                .and_then(|v| v.get("point_biserial"))
                .filter(|v| !v.is_null());
            row.push(value.map(|v| rto_s(Some(v))));
        }
        append(&mut out, &row);
    }
    out
}

fn response(q: &Obj, a: &Obj) -> String {
    let answers = ans_list(q);
    let mut values = Vec::new();
    let get = |name: &str| rto_s(a.get(name));
    let escape = |s: String| s.replace(',', "\\,");
    match q
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "multiple_answers_question" => {
            for ans in answers {
                if get(&format!("answer_{}", rto_s(ans.get("id")))) == "1" {
                    values.push(escape(rto_s(ans.get("text"))))
                }
            }
        }
        kind @ ("multiple_dropdowns_question" | "fill_in_multiple_blanks_question") => {
            let mut seen = std::collections::HashSet::new();
            for ans in &answers {
                let blank = rto_s(ans.get("blank_id"));
                if !seen.insert(blank.clone()) {
                    continue;
                }
                let Some(v) = a
                    .get(&format!("answer_for_{blank}"))
                    .filter(|v| !v.is_null())
                else {
                    continue;
                };
                if kind == "multiple_dropdowns_question" {
                    if let Some(text) = answers
                        .iter()
                        .find(|r| r.get("id") == Some(v))
                        .and_then(|r| r.get("text"))
                    {
                        values.push(escape(rto_s(Some(text))))
                    }
                } else {
                    values.push(escape(rto_s(Some(v))))
                }
            }
        }
        "matching_question" => {
            for ans in &answers {
                let id = get(&format!("answer_{}", rto_s(ans.get("id"))));
                let matched = q
                    .get("matches")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_object)
                    .chain(answers.iter().copied())
                    .find(|m| rto_s(m.get("match_id")) == id);
                let right = matched.and_then(|m| m.get("right").or_else(|| m.get("text")));
                values.push(escape(format!(
                    "{}=>{}",
                    rto_s(ans.get("text")).replace("=>", "\\=>"),
                    rto_s(right).replace("=>", "\\=>")
                )));
            }
        }
        _ => {
            let selected = a
                .get("answer_id")
                .and_then(|id| answers.iter().find(|v| v.get("id") == Some(id)));
            values.push(selected.map_or_else(|| get("text"), |ans| rto_s(ans.get("text"))));
        }
    }
    strip_html_tags(&values.join(","))
}

pub async fn statistics_csv(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    report: &qdb::QuizStatisticsRow,
    roster: &HashMap<i64, CsvStudent>,
) -> Result<String, Fallback> {
    let stats = Stats {
        quiz,
        course_id: quiz.context_id,
        all_versions: report.includes_all_versions.unwrap_or(false),
        anonymous: report.anonymous.unwrap_or(false),
        section_ids: None,
    };
    if report.report_type.as_deref() == Some("item_analysis") {
        return Ok(item_csv(&item_summary(pool, &stats).await?));
    }
    let mut attempts = Vec::new();
    for logged_out in [false, true] {
        let scope = qdb::statistics_quiz_submissions(
            pool,
            quiz.id,
            quiz.context_id,
            None,
            false,
            logged_out,
        )
        .await?;
        attempts.extend(prep_submissions(pool, scope, stats.all_versions).await?);
    }
    let sis = report.includes_sis_ids.unwrap_or(false);
    let mut header = Vec::new();
    if !stats.anonymous {
        header.extend(["name", "id"]);
        if sis {
            header.push("sis_id")
        }
    }
    header.extend(["section", "section_id"]);
    if sis {
        header.push("section_sis_id")
    }
    header.push("submitted");
    if stats.all_versions {
        header.push("attempt")
    }
    let mut row: Vec<_> = header.into_iter().map(|h| Some(h.to_owned())).collect();
    let mut ids = Vec::new();
    let questions = objs(decode_array(quiz.quiz_data.as_deref())?.unwrap_or_default());
    for q in questions
        .iter()
        .chain(attempts.iter().flat_map(|a| a.quiz_data.iter()))
    {
        if q.get("entry_type").and_then(Value::as_str) == Some("quiz_group") {
            continue;
        }
        let id = rto_s(q.get("id"));
        if ids.contains(&id) {
            continue;
        }
        row.push(Some(format!(
            "{id}: {}",
            strip_html_tags(&rto_s(q.get("question_text")))
        )));
        row.push(
            q.get("points_possible")
                .filter(|v| !v.is_null())
                .map(|v| rto_s(Some(v))),
        );
        ids.push(id);
    }
    row.extend(["n correct", "n incorrect", "score"].map(|s| Some(s.into())));
    let mut out = String::new();
    append(&mut out, &row);
    let unknown = CsvStudent::default();
    for attempt in attempts {
        let sub = attempt.row;
        let student = sub
            .user_id
            .and_then(|uid| roster.get(&uid))
            .unwrap_or(&unknown);
        row.clear();
        if !stats.anonymous {
            row.push(Some(student.name.clone().unwrap_or_default()));
            row.push(Some(
                sub.user_id.map(|id| id.to_string()).unwrap_or_default(),
            ));
            if sis {
                row.push(if sub.user_id.is_some() {
                    student.sis.clone()
                } else {
                    Some(String::new())
                })
            }
        }
        row.push(Some(
            student
                .sections
                .iter()
                .map(|s| s.1.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ));
        row.push(Some(
            student
                .sections
                .iter()
                .map(|s| s.0.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ));
        if sis {
            row.push(Some(
                student
                    .sections
                    .iter()
                    .map(|s| s.2.as_deref().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", "),
            ))
        }
        row.push(sub.finished_at.map(|t| format!("{}-{} UTC", t.iso_year(), t.representative.format("%m-%d %H:%M:%S"))));
        if stats.all_versions {
            row.push(sub.attempt.map(|i| i.to_string()))
        }
        for id in &ids {
            let q = attempt.quiz_data.iter().find(|q| rto_s(q.get("id")) == *id);
            let answer = attempt
                .submission_data
                .iter()
                .find(|a| rto_s(a.get("question_id")) == *id);
            if let (Some(q), Some(a)) = (q, answer) {
                row.push(Some(response(q, a)));
                row.push(
                    a.get("points")
                        .filter(|p| !p.is_null())
                        .map(|p| rto_s(Some(p))),
                );
            } else {
                row.extend([Some(String::new()), Some(String::new())]);
            }
        }
        let correct = attempt
            .submission_data
            .iter()
            .filter(|a| a.get("correct").is_some_and(truthy))
            .count();
        row.push(Some(correct.to_string()));
        row.push(Some((attempt.submission_data.len() - correct).to_string()));
        row.push(sub.score.map(ruby_float_to_s));
        append(&mut out, &row);
    }
    Ok(out)
}
