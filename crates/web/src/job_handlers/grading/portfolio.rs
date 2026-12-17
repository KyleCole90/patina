//! Static pages in an ePortfolio download use relative links.
use super::{Env, JobError, zipper::Export};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{eportfolios as db, files_store as files};
use canvas_web_core::{file_store, redirect::html_escape as h, user_content};
use std::{collections::BTreeMap, fmt::Write};

fn filename(cat: &db::EportfolioCategoryRow, page: &db::EportfolioEntryRow) -> String {
    file_store::truncate_filename(
        &format!(
            "{}_{}.html",
            cat.slug.as_deref().unwrap_or_default(),
            page.slug.as_deref().unwrap_or_default()
        ),
        180,
    )
}

struct Assets<'a> {
    env: &'a Env<'a>,
    user: i64,
    items: BTreeMap<i64, (files::AttachmentRow, String)>,
}

impl Assets<'_> {
    async fn add(&mut self, id: i64) -> Result<Option<String>, JobError> {
        if let Some((_, name)) = self.items.get(&id) {
            return Ok(Some(name.clone()));
        }
        let Some(att) = files::attachment_by_id(self.env.pool, id).await? else {
            return Ok(None);
        };
        if att.file_state.as_deref() == Some("deleted")
            || !(att.context_type.as_deref() == Some("User") && att.context_id == Some(self.user)
                || att.user_id == Some(self.user))
        {
            return Ok(None);
        }
        let name = format!(
            "{}_{}",
            self.items.len() + 1,
            att.filename.as_deref().unwrap_or_default()
        );
        self.items.insert(id, (att, name.clone()));
        Ok(Some(name))
    }

    async fn section(&mut self, idx: usize, section: &Y) -> Result<String, JobError> {
        let field = |key| section.get(key).and_then(Y::as_str);
        let id = |key| {
            section
                .get(key)
                .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        };
        let readonly = if id("attachment_id").is_some() || id("submission_id").is_some() {
            "read_only"
        } else {
            ""
        };
        let mut result = format!(
            "        \n<div class=\"section {readonly}\" id=\"page_section_{idx}\">\n  <div class=\"section_content\">\n"
        );
        match field("section_type").unwrap_or("rich_text") {
            "rich_text" | "html" => {
                let mut content =
                    user_content::sanitize(field("content").unwrap_or("Nothing Entered Yet"))
                        .map_err(|e| JobError::new(e.0))?;
                let re = regex::Regex::new(r#"/files/(\d+)/\w+[^\s"<' ]*"#).unwrap();
                let matched = re
                    .captures_iter(&content)
                    .filter_map(|c| Some((c[0].to_owned(), c[1].parse::<i64>().ok()?)))
                    .collect::<Vec<_>>();
                for (url, id) in matched {
                    if let Some(name) = self.add(id).await? {
                        content = content.replace(&url, &h(&name))
                    }
                }
                writeln!(result, "        {content}").unwrap()
            }
            "attachment" => {
                result
                    .push_str("        <div style=\"text-align: center;\" class=\"attachment\">\n");
                if let Some(id) = id("attachment_id")
                    && let Some(name) = self.add(id).await?
                {
                    let att = &self.items[&id].0;
                    let name = h(&name);
                    if att
                        .content_type
                        .as_deref()
                        .unwrap_or_default()
                        .starts_with("image")
                    {
                        writeln!(result,"            <a href=\"{name}\"><img src=\"{name}\" alt=\"{name}\"/></a>").unwrap()
                    } else {
                        writeln!(result,"            <a href=\"{name}\">\n              Click here to Download <span class=\"filename\">{}</span>\n            </a>",h(att.display_name.as_deref().unwrap_or_default())).unwrap()
                    }
                }
                result.push_str("        </div>\n");
            }
            "submission" => {
                let submission:Option<(String,Option<String>,Option<String>)>=sqlx::query_as(
                    "SELECT a.title,s.url,s.attachment_ids FROM submissions s JOIN assignments a ON a.id=s.assignment_id WHERE s.id=$1 AND s.user_id=$2"
                ).bind(id("submission_id")).bind(self.user).fetch_optional(self.env.pool).await?;
                if let Some((title, url, ids)) = submission {
                    writeln!(
                        result,
                        "          <div>Student Submission for {}</div>",
                        h(&title)
                    )
                    .unwrap();
                    if let Some(url) = url {
                        writeln!(result,"            <a href=\"{}\">View the URL submitted for this assignment</a>",h(&url)).unwrap()
                    } else {
                        result.push_str("            <ul>\n");
                        for id in ids
                            .unwrap_or_default()
                            .split(',')
                            .filter_map(|v| v.parse().ok())
                        {
                            if let Some(name) = self.add(id).await? {
                                writeln!(
                                    result,
                                    "                <li><a href=\"{}\">{}</a></li>",
                                    h(&name),
                                    h(self.items[&id]
                                        .0
                                        .display_name
                                        .as_deref()
                                        .unwrap_or_default())
                                )
                                .unwrap()
                            }
                        }
                        result.push_str("            </ul>\n");
                    }
                } else {
                    result.push_str("          There used to be a submission here, but we couldn't find it or didn't support the submission type for exporting.\n")
                }
            }
            _ => {}
        }
        result.push_str("  </div>\n</div>\n\n");
        Ok(result)
    }
}

pub(super) async fn export(
    env: &Env<'_>,
    out: &mut Export,
    id: i64,
    user: i64,
) -> Result<String, JobError> {
    let pool = env.pool;
    let ep = db::find_eportfolio(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Eportfolio"))?;
    let title = ep.name.unwrap_or_default();
    let categories = db::list_categories(pool, id).await?;
    let entries = db::list_entries_for_eportfolio(pool, id).await?;
    let first = |cat: &db::EportfolioCategoryRow| {
        entries
            .iter()
            .find(|page| page.eportfolio_category_id == cat.id)
            .map(|page| filename(cat, page))
            .unwrap_or_default()
    };
    let home = categories.first().map(first).unwrap_or_default();
    let mut assets = Assets {
        env,
        user,
        items: BTreeMap::new(),
    };
    for page in &entries {
        let cat = categories
            .iter()
            .find(|c| c.id == page.eportfolio_category_id)
            .ok_or_else(|| JobError::not_found("EportfolioCategory"))?;
        let mut nav = String::new();
        for c in &categories {
            let class = if cat.id == c.id { "current" } else { "" };
            writeln!(
                nav,
                "      <li class=\"{class}\"><a href=\"{}\">{}</a></li>",
                h(&first(c)),
                h(c.name.as_deref().unwrap_or_default())
            )
            .unwrap();
        }
        let mut sidebar = String::new();
        for e in entries
            .iter()
            .filter(|e| e.eportfolio_category_id == cat.id)
        {
            let class = if page.id == e.id { "current" } else { "" };
            writeln!(sidebar,"        <li id=\"page_{}\" class=\"page {class}\">\n          <a class=\"page_url\" href=\"{}\">\n            <span class=\"name\">{}</span>\n          </a>\n        </li>",e.id,h(&filename(cat,e)),h(e.name.as_deref().unwrap_or_default())).unwrap();
        }
        let mut body = String::new();
        if let Some(raw) = page.content.as_deref() {
            let sections = yaml::decode(raw).map_err(|e| JobError::new(e.ruby_message()))?;
            for (i, section) in sections.as_array().unwrap_or_default().iter().enumerate() {
                body.push_str(&assets.section(i, section).await?)
            }
        }
        let html = format!(
            r##"
<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN"
        "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <meta http-equiv="Content-Type" content="text/html;charset=utf-8" />
  <title>{name} -- {portfolio}</title>
  <link href="eportfolio.css" media="screen" rel="stylesheet" type="text/css" />
</head>
<body>
<div id="container">
  <div id="header">
    <a href="#skip_navigation" id="skip_navigation_link">Skip Navigation</a>
    <a href="http://www.instructure.com" title="Created with Canvas"><img class="logo" src="logo.svg" alt="logo"/></a>
    <h1>{name}</h1>
    <h2><a href="{home}">{portfolio}</a> &#187; <a href="{first}">{category}</a></h2>
    <div class="clear"></div>
  </div>
  <div class="clear"></div>
  <div id="nav-level2">
    <ul>
{nav}    </ul>
    <div class="clear"></div>
  </div>
  <div id="content">
    <a name="skip_navigation"></a>
    <h2>{name}</h2>
    <div id="page_content">
{body}    </div>
  </div>
  <div id="sidebar">
    <div class="section_header">
      {category}
    </div>
    <ul id="page_list">
{sidebar}    </ul>
  </div>
</div>


</body>
</html>
"##,
            name = h(page.name.as_deref().unwrap_or_default()),
            portfolio = h(&title),
            home = h(&home),
            first = h(&first(cat)),
            category = h(cat.name.as_deref().unwrap_or_default())
        );
        out.archive
            .add(&filename(cat, page), html.as_bytes(), out.now, true)?;
    }
    for (att, name) in assets.items.into_values() {
        out.include(env, &att, &name).await?;
    }
    for (name, file, bytes) in [
        (
            "eportfolio.css",
            "app/stylesheets/eportfolio_static.css",
            include_bytes!("../../../../../../app/stylesheets/eportfolio_static.css").as_slice(),
        ),
        (
            "logo.svg",
            "public/images/canvas-logo.svg",
            include_bytes!("../../../../../../public/images/canvas-logo.svg").as_slice(),
        ),
    ] {
        let time = std::fs::metadata(file)
            .and_then(|m| m.modified())
            .map(|m| chrono::DateTime::<chrono::Utc>::from(m).naive_utc())
            .unwrap_or(out.now);
        out.archive.add(name, bytes, time, false)?;
    }
    Ok(title)
}
