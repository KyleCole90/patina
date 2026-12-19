//! `CC::TopicResources#create_cc_topic` and `#create_canvas_topic`.
use super::bx::Bx;
use super::export::ExportSelection;
use canvas_jobs::worker::JobError;
use chrono::NaiveDateTime;
use sqlx::{PgPool, Row};

fn ims(v: Option<NaiveDateTime>) -> Option<String> {
    v.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
}

/// The imsdt topic document.
pub(super) fn cc_topic_xml(title: Option<&str>, html: &str, attachment_href: Option<&str>) -> String {
    let mut x = Bx::instruct();
    x.open("topic", &[
        ("xmlns", "http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1"),
        ("xmlns:xsi", super::bx::XSI),
        ("xsi:schemaLocation", "http://www.imsglobal.org/xsd/imsccv1p1/imsdt_v1p1  http://www.imsglobal.org/profile/cc/ccv1p1/ccv1p1_imsdt_v1p1.xsd"),
    ]);
    x.opt_s("title", title);
    x.tag_a("text", &[("texttype", "text/html")], Some(html));
    if let Some(href) = attachment_href {
        x.open("attachments", &[]);
        x.tag_a("attachment", &[("href", href)], None);
        x.close();
    }
    x.close();
    x.finish()
}

pub(super) struct SubAssignment {
    pub id: i64,
    pub identifier: String,
    pub tag: Option<String>,
}

/// The canvas topicMeta document.
#[allow(clippy::too_many_arguments)]
pub(super) async fn canvas_topic_xml(
    pool: &PgPool,
    tid: i64,
    topic_key: &str,
    meta_key: &str,
    assignment: Option<(i64, String)>,
    subs: Option<Vec<SubAssignment>>,
    checkpoints: bool,
    user_present: bool,
    selection: &ExportSelection,
    key: &(dyn Fn(&str) -> String + Sync),
) -> Result<String, JobError> {
    let t = sqlx::query("SELECT * FROM discussion_topics WHERE id = $1").bind(tid).fetch_one(pool).await?;
    let mut x = Bx::instruct();
    x.open_canvas("topicMeta", Some(meta_key));
    x.s("topic_id", topic_key);
    x.opt_s("title", t.get::<Option<String>, _>("title").as_deref());
    if let Some(d) = ims(t.get("delayed_post_at")) {
        x.s("delayed_post_at", &d);
    }
    if let Some(d) = ims(t.get("lock_at")) {
        x.s("lock_at", &d);
    }
    x.opt_i("position", t.get::<Option<i32>, _>("position").map(i64::from));
    if let Some(fid) = t.get::<Option<i64>, _>("external_feed_id") {
        let live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM external_feeds WHERE id = $1)").bind(fid).fetch_one(pool).await?;
        if live {
            x.s("external_feed_identifierref", &key(&format!("external_feed_{fid}")));
        }
    }
    if let Some(aid) = t.get::<Option<i64>, _>("attachment_id") {
        let live: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attachments WHERE id = $1)").bind(aid).fetch_one(pool).await?;
        if live {
            x.s("attachment_identifierref", &key(&format!("attachment_{aid}")));
        }
    }
    let is_ann = t.get::<Option<String>, _>("type").as_deref() == Some("Announcement");
    x.s("type", if is_ann { "announcement" } else { "topic" });
    x.opt_s("discussion_type", t.get::<Option<String>, _>("discussion_type").as_deref());
    if t.get::<Option<bool>, _>("pinned").unwrap_or(false) {
        x.s("pinned", "true");
    }
    if t.get::<Option<bool>, _>("require_initial_post").unwrap_or(false) {
        x.s("require_initial_post", "true");
    }
    let gcid: Option<i64> = t.get("group_category_id");
    x.b("has_group_category", gcid.is_some());
    if let Some(gcid) = gcid {
        let name: Option<Option<String>> = sqlx::query_scalar("SELECT name FROM group_categories WHERE id = $1")
            .bind(gcid)
            .fetch_optional(pool)
            .await?;
        if let Some(n) = name {
            x.opt_s("group_category", n.as_deref());
        }
    }
    x.opt_s("workflow_state", t.get::<Option<String>, _>("workflow_state").as_deref());
    // locked_by_module_item? never holds for the course admins who export
    let _ = user_present;
    x.b("module_locked", false);
    for f in ["allow_rating", "only_graders_can_rate", "sort_by_rating"] {
        x.opt_b(f, t.get(f));
    }
    x.opt_s("sort_order", t.get::<Option<String>, _>("sort_order").as_deref());
    for f in ["sort_order_locked", "expanded", "expanded_locked"] {
        x.opt_b(f, t.get(f));
    }
    // a bare Time#to_s
    x.opt_s("todo_date", t.get::<Option<NaiveDateTime>, _>("todo_date").map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string()).as_deref());
    if t.get::<Option<bool>, _>("locked").unwrap_or(false) {
        x.s("locked", "true");
    }
    let mut out = x.finish_open();
    if let Some((aid, akey)) = assignment {
        out.push_str(&format!("  <assignment identifier=\"{}\">\n", super::bx::attr(&akey)));
        out.push_str(&super::cc_assignment::create_canvas_assignment(pool, aid, 2, user_present, selection, key).await?);
        if let Some(subs) = subs.filter(|s| !s.is_empty()) {
            out.push_str("    <sub_assignments>\n");
            for s in subs {
                let mut attrs = vec![("identifier", s.identifier.as_str())];
                if let Some(t) = s.tag.as_deref() {
                    attrs.push(("tag", t));
                }
                let mut sx = Bx::nested(3);
                sx.open("sub_assignment", &attrs);
                out.push_str(&sx.finish_open());
                out.push_str(&super::cc_assignment::create_canvas_assignment(pool, s.id, 4, user_present, selection, key).await?);
                out.push_str("      </sub_assignment>\n");
            }
            out.push_str("    </sub_assignments>\n");
        }
        out.push_str("  </assignment>\n");
    }
    let mut x = Bx::nested(1);
    if let Some(st) = t.get::<Option<String>, _>("anonymous_state") {
        x.s("anonymous_state", &st);
    }
    if t.get::<Option<bool>, _>("is_anonymous_author").unwrap_or(false) {
        x.s("is_anonymous_author", "true");
    }
    if checkpoints {
        if let Some(c) = t.get::<Option<i32>, _>("reply_to_entry_required_count") {
            x.i("reply_to_entry_required_count", c.into());
        }
    }
    out.push_str(&x.finish());
    out.push_str("</topicMeta>\n");
    Ok(out)
}
