use crate::Result;
use canvas_a11y::user_content::associable_links;
use html5ever::{QualName, local_name, ns, parse_fragment, serialize, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom, SerializableHandle};
use sqlx::{PgConnection, query, query_as};

fn element(node: &Handle) -> &str {
    match &node.data {
        NodeData::Element { name, .. } => &name.local,
        _ => "",
    }
}
fn has(node: &Handle, class: &str) -> bool {
    matches!(&node.data,NodeData::Element{attrs,..} if attrs.borrow().iter().any(|a|a.name.local.as_ref()=="class" && a.value.split_whitespace().any(|v|v==class)))
}

// Apply the syllabus data fix, preserving the children of presentation wrappers.
fn clean(parent: &Handle, media: bool, depth: usize) -> Result<()> {
    if depth > 512 {
        return Err("Syllabus nesting exceeds 512 levels".into());
    }
    let mut children = parent.children.borrow_mut();
    for node in std::mem::take(&mut *children) {
        let tag = element(&node);
        if (tag == "img" && has(&node, "ally-accessibility-score-indicator-image"))
            || (tag == "div" && (has(&node, "ally-enhancement") || has(&node, "preview_container")))
            || (tag == "span"
                && (has(&node, "external_link_icon")
                    || (media && has(&node, "media_comment_thumbnail"))))
            || (tag == "a"
                && (has(&node, "file_download_btn") || has(&node, "ally-accessible-versions")))
            || (tag == "li"
                && node
                    .children
                    .borrow()
                    .iter()
                    .any(|c| has(c, "ally-accessible-versions") || has(c, "ally-file-link-holder")))
            || (tag == "a"
                && has(&node, "youtubed")
                && node
                    .children
                    .borrow()
                    .iter()
                    .any(|c| element(c) == "img" && has(c, "media_comment_thumbnail")))
        {
            continue;
        }
        let inline = tag == "a" && has(&node, "instructure_inline_media_comment");
        clean(&node, inline || media, depth + 1)?;
        if tag == "span"
            && (has(&node, "instructure_file_holder") || has(&node, "ally-file-link-holder"))
        {
            children.extend(node.children.borrow_mut().drain(..));
            continue;
        }
        if tag == "a" {
            if has(&node, "external") {
                let mut nested = node.children.borrow_mut();
                let spans: Vec<_> = nested
                    .iter()
                    .filter(|c| !element(c).is_empty())
                    .cloned()
                    .collect();
                if spans.len() == 1 && element(&spans[0]) == "span" {
                    let index = nested.iter().position(|c| element(c) == "span").unwrap();
                    nested.splice(index..=index, spans[0].children.borrow_mut().drain(..));
                }
            }
            let preview = has(&node, "previewable");
            if let NodeData::Element { attrs, .. } = &node.data {
                let mut attrs = attrs.borrow_mut();
                let download = attrs
                    .iter()
                    .find(|a| a.name.local.as_ref() == "data-download" && !a.value.is_empty())
                    .map(|a| a.value.clone());
                let replace = inline
                    && download.is_some()
                    && attrs
                        .iter()
                        .any(|a| a.name.local.as_ref() == "href" && &*a.value == "#");
                attrs.retain_mut(|a| match a.name.local.as_ref() {
                    "aria-expanded" | "aria-controls" if preview => false,
                    "class" => {
                        a.value = a
                            .value
                            .split_whitespace()
                            .filter(|v| {
                                !matches!(
                                    *v,
                                    "external"
                                        | "previewable"
                                        | "youtubed"
                                        | "instructure_inline_media_comment"
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                            .into();
                        !a.value.is_empty()
                    }
                    "href" if replace => {
                        a.value = download.clone().unwrap();
                        true
                    }
                    "data-download" if replace => false,
                    _ => true,
                });
            }
        }
        children.push(node);
    }
    Ok(())
}

fn syllabus(html: &str) -> Result<String> {
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("body")),
        vec![],
        false,
    )
    .one(html);
    let root = dom.document.children.borrow()[0].clone();
    clean(&root, false, 0)?;
    let mut bytes = Vec::new();
    serialize(
        &mut bytes,
        &SerializableHandle::from(root),
        Default::default(),
    )?;
    Ok(String::from_utf8(bytes)?)
}

pub async fn clean_syllabi(db: &mut PgConnection, bounds: (i64, i64)) -> Result<()> {
    let rows:Vec<(i64,String)>=query_as("SELECT id,syllabus_body FROM courses WHERE id BETWEEN $1 AND $2 AND syllabus_body ~ 'external_link_icon|file_download_btn|ally-accessibility-score-indicator-image|preview_container|youtubed|instructure_inline_media_comment'").bind(bounds.0).bind(bounds.1).fetch_all(&mut *db).await?;
    for (id, html) in rows {
        let corrected = syllabus(&html)?;
        if corrected != html {
            query("UPDATE courses SET syllabus_body=$1 WHERE id=$2")
                .bind(corrected)
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

pub const ASSETS: &[(&str, &str, &str, bool)] = &[
    ("assignments", "description", "Assignment", true),
    ("discussion_topics", "message", "DiscussionTopic", true),
    ("discussion_entries", "message", "DiscussionEntry", false),
    ("submissions", "body", "Submission", false),
    ("wiki_pages", "body", "WikiPage", true),
    (
        "terms_of_service_contents",
        "content",
        "TermsOfServiceContent",
        false,
    ),
    ("learning_outcomes", "description", "LearningOutcome", true),
    ("calendar_events", "description", "CalendarEvent", true),
    (
        "account_notifications",
        "message",
        "AccountNotification",
        false,
    ),
    (
        "learning_outcome_groups",
        "description",
        "LearningOutcomeGroup",
        true,
    ),
    ("quizzes", "description", "Quizzes::Quiz", true),
    (
        "quiz_questions",
        "question_data",
        "Quizzes::QuizQuestion",
        false,
    ),
    (
        "quiz_submissions",
        "submission_data",
        "Quizzes::QuizSubmission",
        false,
    ),
    ("courses", "syllabus_body", "Course", false),
];

pub async fn associate(
    db: &mut PgConnection,
    courses: bool,
    default_enabled: bool,
    ids: Option<&[i64]>,
    model: Option<(&str, &str)>,
) -> Result<()> {
    // Trusted SQL identifiers only. The asset's root account controls the feature flag.
    let host = std::env::var("CANVAS_HOST").unwrap_or_else(|_| "canvas-lms".into());
    for &(table, column, kind, context) in ASSETS {
        if model.is_some_and(|m| m != (kind, column)) {
            continue;
        }
        if (table == "courses") != courses {
            continue;
        }
        let root = match table {
            "learning_outcomes" => "a.root_account_ids[1]",
            "account_notifications" | "terms_of_service_contents" => "a.account_id",
            _ => "a.root_account_id",
        };
        let owner = if courses {
            "'Course'::text,a.id"
        } else if context {
            "a.context_type,a.context_id"
        } else {
            "NULL::text,NULL::bigint"
        };
        let sql=format!("SELECT a.id,a.{column},{root},{owner} FROM {table} a
            LEFT JOIN feature_flags f ON f.context_type='Account' AND f.context_id={root}
                AND f.feature='allow_attachment_association_creation'
            WHERE (a.{column} LIKE '%/files/%' OR a.{column} LIKE '%/media_attachments_iframe/%')
                AND coalesce(f.state IN ('on','allowed_on'),$1) AND ($3::bigint[] IS NULL OR a.id=ANY($3)) AND a.id>$2 ORDER BY a.id LIMIT 500");
        let mut last = i64::MIN;
        loop {
            type Asset = (i64, String, Option<i64>, Option<String>, Option<i64>);
            let rows: Vec<Asset> = query_as(&sql)
                .bind(default_enabled)
                .bind(last)
                .bind(ids)
                .fetch_all(&mut *db)
                .await?;
            if rows.is_empty() {
                break;
            }
            for (id, html, root, owner_type, owner_id) in rows {
                last = id;
                let links = associable_links(&html).map_err(|e| e.0)?;
                for (domain, file) in links {
                    if domain.is_some_and(|d| d != host) {
                        continue;
                    }
                    query("INSERT INTO attachment_associations(attachment_id,context_id,context_type,root_account_id,context_concern)
                        SELECT id,$1,$2,$3,$4 FROM attachments WHERE id=$5
                        AND (context_type NOT IN ('Group','Course') OR $6::text IS NULL OR $6 NOT IN ('Group','Course')
                            OR (context_type=$6 AND context_id=$7))
                        AND NOT EXISTS (SELECT FROM attachment_associations WHERE context_id=$1 AND context_type=$2
                            AND context_concern IS NOT DISTINCT FROM $4 AND attachment_id=$5) ON CONFLICT DO NOTHING")
                        .bind(id).bind(kind).bind(root).bind(courses.then_some("syllabus_body")).bind(file)
                        .bind(&owner_type).bind(owner_id).execute(&mut *db).await?;
                }
            }
        }
    }
    Ok(())
}
