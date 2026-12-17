use super::{PgPool, Result};
use canvas_core::yaml::{self, RubyValue as R};
use canvas_web_core::i18n;

pub(super) struct Parameters {
    fields: Vec<(R, R)>,
    pub locale: String,
    pub term: Option<i64>,
    pub term_name: Option<String>,
    pub course: Option<i64>,
    pub start: Option<chrono::NaiveDateTime>,
    pub end: Option<chrono::NaiveDateTime>,
    pub zone: canvas_web_core::routes::calendar::tz::CalTz,
}

pub(super) fn json_to_ruby(v: &serde_json::Value) -> R {
    match v {
        serde_json::Value::Null => R::Nil,
        serde_json::Value::Bool(b) => R::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                R::Int(i)
            } else {
                R::Float(n.as_f64().unwrap_or_default())
            }
        }
        serde_json::Value::String(s) => R::Str(s.clone()),
        serde_json::Value::Array(items) => R::Array(items.iter().map(json_to_ruby).collect()),
        serde_json::Value::Object(map) => R::Hash(
            map.iter()
                .map(|(k, v)| (R::Str(k.clone()), json_to_ruby(v)))
                .collect(),
        ),
    }
}

pub(super) fn to_sentence(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => format!(
            "{}, and {}",
            items[..items.len() - 1].join(", "),
            items[items.len() - 1]
        ),
    }
}

impl Parameters {
    pub fn term_label(&self) -> String {
        let name = self
            .term_name
            .clone()
            .unwrap_or_else(|| i18n::t(&self.locale, "account_reports.default.all_terms", "All Terms", &[]));
        i18n::t(
            &self.locale,
            "account_reports.default.extra_text_term",
            "Term: %{term_name};",
            &[("term_name", &name)],
        )
    }

    pub fn course_label(&self) -> String {
        self.course
            .map(|c| {
                let id = c.to_string();
                format!(
                    " {}",
                    i18n::t(
                        &self.locale,
                        "account_reports.default.course_text",
                        "For Course: %{course};",
                        &[("course", &id)],
                    )
                )
            })
            .unwrap_or_default()
    }

    pub fn include_deleted_label(&self) -> Option<String> {
        self.enabled("include_deleted")
            .then(|| i18n::t_inferred(&self.locale, "Include Deleted/Concluded Objects;", &[]))
    }

    pub fn limiting_period_label(&self) -> Option<String> {
        self.days().map(|_| {
            i18n::t(
                &self.locale,
                "account_reports.grades.limited",
                "deleted objects limited by days specified;",
                &[],
            )
        })
    }

    pub fn format_time(&self, d: chrono::NaiveDateTime) -> String {
        d.and_utc()
            .with_timezone(&chrono::FixedOffset::east_opt(self.zone.offset_at_utc(d)).unwrap())
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    pub fn str_param(&self, name: &str) -> Option<&str> {
        match self.value(name)? {
            R::Str(s) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn array_param(&self, name: &str) -> Option<Vec<String>> {
        let v = match self.value(name)? {
            R::Str(s) if !s.is_empty() => s.split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect(),
            R::Array(items) => items
                .iter()
                .filter_map(|v| if let R::Str(s) = v { Some(s.clone()) } else { None })
                .collect(),
            _ => return None,
        };
        Some(v)
    }

    pub fn states(&self) -> Option<Vec<String>> {
        let v = self.array_param("enrollment_state")?;
        (!v.iter().any(|s| s == "all")).then_some(v)
    }

    pub fn enrollment_filter(&self) -> Option<Vec<String>> {
        const VALID: &[&str] = &[
            "StudentEnrollment",
            "TeacherEnrollment",
            "TaEnrollment",
            "ObserverEnrollment",
            "DesignerEnrollment",
        ];
        let raw = self.array_param("enrollment_filter")?;
        let filtered: Vec<String> = VALID
            .iter()
            .filter(|&&v| raw.iter().any(|r| r == v))
            .map(|&v| v.to_owned())
            .collect();
        Some(filtered)
    }

    pub fn enrollment_states(&self) -> Option<Vec<String>> {
        const VALID: &[&str] = &[
            "invited",
            "creation_pending",
            "active",
            "completed",
            "inactive",
            "deleted",
            "rejected",
        ];
        let raw = self.array_param("enrollment_states")?;
        let filtered: Vec<String> = VALID
            .iter()
            .filter(|&&v| raw.iter().any(|r| r == v))
            .map(|&v| v.to_owned())
            .collect();
        Some(filtered)
    }

    pub fn order(&self) -> Option<&'static str> {
        let p = self.str_param("order")?.to_ascii_lowercase();
        match p.as_str() {
            "users" => Some("users"),
            "courses" => Some("courses"),
            "outcomes" => Some("outcomes"),
            _ => None,
        }
    }

    fn value(&self, name: &str) -> Option<&R> {
        self.fields
            .iter()
            .find(|(k, _)| matches!(k, R::Str(s) | R::Symbol(s) if s == name))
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
            matches!(key, R::Str(s) | R::Symbol(s) if s == name)
                && (matches!(value, R::Bool(true) | R::Int(1))
                    || matches!(value, R::Str(s) if matches!(s.as_str(), "1" | "true" | "yes" | "on")))
        })
    }

    pub fn any_sis_selected(&self) -> bool {
        const SIS_KEYS: &[&str] = &[
            "users",
            "accounts",
            "terms",
            "courses",
            "sections",
            "enrollments",
            "groups",
            "group_membership",
            "group_categories",
            "xlist",
            "user_observers",
            "admins",
            "institutional_tag_categories",
            "institutional_tags",
            "institutional_tag_associations",
        ];
        SIS_KEYS.iter().any(|k| self.enabled(k))
    }

    pub async fn infer_locale(pool: &PgPool, account: i64, user: i64) -> Result<String> {
        let user_locale: Option<String> = sqlx::query_scalar("SELECT locale FROM users WHERE id=$1")
            .bind(user)
            .fetch_optional(pool)
            .await?
            .flatten();
        if let Some(l) = user_locale.filter(|s| !s.trim().is_empty()) {
            return Ok(l);
        }
        let acct_locale: Option<String> = sqlx::query_scalar("SELECT default_locale FROM accounts WHERE id=$1")
            .bind(account)
            .fetch_optional(pool)
            .await?
            .flatten();
        if let Some(l) = acct_locale.filter(|s| !s.trim().is_empty()) {
            return Ok(l);
        }
        Ok("en".to_owned())
    }

    pub async fn load(
        pool: &PgPool,
        account: i64,
        root: i64,
        user: i64,
        report: Option<i64>,
        inline_params: Option<&serde_json::Value>,
    ) -> Result<Self> {
        let fields = if let Some(val) = inline_params {
            match json_to_ruby(val) {
                R::Hash(fields) => fields,
                _ => return Err("invalid report parameters".into()),
            }
        } else if let Some(id) = report {
            let raw: Option<String> = sqlx::query_scalar("SELECT parameters FROM account_reports WHERE id=$1")
                .bind(id)
                .fetch_one(pool)
                .await?;
            match raw
                .as_deref()
                .map(yaml::decode_ruby)
                .transpose()
                .map_err(|e| format!("report options: {e:?}"))?
            {
                Some(R::Hash(fields) | R::HashWithIndifferentAccess(fields)) => fields,
                None | Some(R::Nil) => vec![],
                _ => return Err("invalid report parameters".into()),
            }
        } else {
            vec![]
        };

        let locale = Self::infer_locale(pool, account, user).await?;
        let mut term = None;
        let mut term_name = None;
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
            term_name = Some(name);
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
            locale,
            term,
            term_name,
        };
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

    pub fn finish(&self, extra_text: Option<&str>, extra_pairs: &[(String, R)]) -> String {
        let mut fields = self.fields.clone();
        let set_key = |fields: &mut Vec<(R, R)>, key: &str, val: R| {
            if let Some((_, existing)) = fields
                .iter_mut()
                .find(|(k, _)| matches!(k, R::Str(s) | R::Symbol(s) if s == key))
            {
                *existing = val;
            } else {
                fields.push((R::Str(key.to_owned()), val));
            }
        };
        for (k, v) in extra_pairs {
            set_key(&mut fields, k, v.clone());
        }
        set_key(&mut fields, "locale", R::Str(self.locale.clone()));
        if let Some(text) = extra_text.filter(|s| !s.is_empty()) {
            set_key(&mut fields, "extra_text", R::Str(text.to_owned()));
        }
        yaml::encode_ruby(&R::Hash(fields))
    }
}
