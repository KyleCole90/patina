use super::{PgPool, Result};
use canvas_core::yaml::{self, RubyValue as R};

pub(super) struct Parameters {
    fields: Vec<(R, R)>,
    pub term: Option<i64>,
    pub label: String,
    pub course: Option<i64>,
    pub start: Option<chrono::NaiveDateTime>,
    pub end: Option<chrono::NaiveDateTime>,
    pub zone: canvas_web_core::routes::calendar::tz::CalTz,
}

impl Parameters {
    pub fn course_label(&self) -> String {
        self.course
            .map(|c| format!(" For Course: {};", canvas_web_core::i18n::delimited("en", c)))
            .unwrap_or_default()
    }
    pub fn format_time(&self, d: chrono::NaiveDateTime) -> String {
        d.and_utc()
            .with_timezone(&chrono::FixedOffset::east_opt(self.zone.offset_at_utc(d)).unwrap())
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }
    pub fn states(&self) -> Option<Vec<String>> {
        let v = match self.value("enrollment_state")? {
            R::Str(s) => vec![s.clone()],
            R::Array(items) => items
                .iter()
                .filter_map(|v| if let R::Str(s) = v { Some(s.clone()) } else { None })
                .collect(),
            _ => return None,
        };
        (!v.iter().any(|s| s == "all")).then_some(v)
    }
    fn value(&self, name: &str) -> Option<&R> {
        self.fields
            .iter()
            .find(|(k, _)| matches!(k,R::Str(s)|R::Symbol(s) if s==name))
            .map(|(_, v)| v)
    }
    pub fn days(&self) -> Option<i64> {
        match self.value("limiting_period")? {
            R::Int(i) => Some(*i),
            R::Str(s) => Some(s.parse().unwrap_or_default()),
            _ => None,
        }
    }
    pub fn enabled(&self, name: &str) -> bool {
        self.fields.iter().any(|(key, value)| {
            matches!(key,R::Str(s)|R::Symbol(s) if s==name)
                && (matches!(value, R::Bool(true) | R::Int(1))
                    || matches!(value,R::Str(s) if matches!(s.as_str(),"1"|"true"|"yes"|"on")))
        })
    }

    pub async fn load(pool: &PgPool, root: i64, report: Option<i64>) -> Result<Self> {
        let raw: Option<String> = if let Some(id) = report {
            sqlx::query_scalar("SELECT parameters FROM account_reports WHERE id=$1")
                .bind(id)
                .fetch_one(pool)
                .await?
        } else {
            None
        };
        let fields = match raw
            .as_deref()
            .map(yaml::decode_ruby)
            .transpose()
            .map_err(|e| format!("report options: {e:?}"))?
        {
            Some(R::Hash(fields) | R::HashWithIndifferentAccess(fields)) => fields,
            None | Some(R::Nil) => vec![],
            _ => return Err("invalid report parameters".into()),
        };
        let mut term = None;
        let mut label = "Term: All Terms;".to_string();
        if let Some(raw) = fields.iter().find_map(|(k, v)| match k {
            R::Str(name) | R::Symbol(name) if matches!(name.as_str(), "enrollment_term_id" | "enrollment_term") => {
                match v {
                    R::Str(s) if !s.trim().is_empty() => Some(s.clone()),
                    R::Int(id) => Some(id.to_string()),
                    _ => None,
                }
            }
            _ => None,
        }) {
            let id = if raw == "default" {
                canvas_db::enrollments_store::ensure_default_term_id(pool, root, chrono::Utc::now().naive_utc()).await?
            } else {
                canvas_web_core::api::find::enrollment_term_lookup(pool, root, &raw, true)
                    .await
                    .map_err(|e| format!("term: {e:?}"))?
                    .ok_or("invalid term")?
            };
            let name: String =
                sqlx::query_scalar("SELECT name FROM enrollment_terms WHERE root_account_id=$1 AND id=$2")
                    .bind(root)
                    .bind(id)
                    .fetch_one(pool)
                    .await?;
            label = format!("Term: {name};");
            term = Some(id);
        }
        let zone_name: Option<String> = sqlx::query_scalar("SELECT default_time_zone FROM accounts WHERE id=$1")
            .bind(root)
            .fetch_one(pool)
            .await?;
        let zone = canvas_web_core::time_parse::account_zone(zone_name.as_deref());
        let mut params = Self {
            course: None,
            start: None,
            end: None,
            zone,
            fields,
            term,
            label,
        };
        if params.enabled("include_deleted") {
            params.label.push_str(" Include Deleted/Concluded Objects;");
        }
        if params.days().is_some() {
            params.label.push_str(" deleted objects limited by days specified;");
        }
        if let Some(raw) = params
            .value("course_id")
            .or_else(|| params.value("course"))
            .and_then(|v| match v {
                R::Str(s) if !s.is_empty() => Some(s.clone()),
                R::Int(i) => Some(i.to_string()),
                _ => None,
            })
        {
            let id = canvas_web_core::api::find::course_lookup(pool, root, &raw)
                .await
                .map_err(|e| format!("course: {e:?}"))?
                .ok_or("invalid report course")?;
            params.course = Some(
                sqlx::query_scalar("SELECT id FROM courses WHERE root_account_id=$1 AND id=$2")
                    .bind(root)
                    .bind(id)
                    .fetch_one(pool)
                    .await?,
            );
        }
        for key in ["start_at", "end_at"] {
            if let Some(R::Str(s)) = params.value(key) {
                let value =
                    canvas_web_core::time_parse::chrono_zone_parse(&params.zone, s, chrono::Utc::now().naive_utc())
                        .map_err(|_| "invalid report time")?;
                if key == "start_at" {
                    params.start = value;
                } else {
                    params.end = value;
                }
            }
        }
        Ok(params)
    }
    pub fn finish(&self, generated: &str) -> Result<String> {
        if self.fields.is_empty() {
            return Ok(generated.to_string());
        }
        let mut fields = self.fields.clone();
        let R::Hash(defaults) = yaml::decode_ruby(generated).map_err(|e| format!("generated options: {e:?}"))? else {
            return Err("invalid report settings".into());
        };
        for (key, mut value) in defaults {
            if let R::Str(s) = &mut value {
                *s = s.replacen("Term: All Terms;", &self.label, 1);
            }
            if let Some((_, existing)) = fields.iter_mut().find(|(k, _)| k == &key) {
                if matches!(&key,R::Str(s) if s=="extra_text"||s=="locale") {
                    *existing = value;
                }
            } else {
                fields.push((key, value));
            }
        }
        Ok(yaml::encode_ruby(&R::Hash(fields)))
    }
}
