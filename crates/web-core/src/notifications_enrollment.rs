//! `Enrollment`'s broadcast policy: Enrollment Invitation, Registration,
//! Notification and Accepted, with their immediate mail and daily or
//! weekly summaries (`app/messages/enrollment_*.erb`).
//!
//! Callers describe each save with [`EnrollmentSave`], plan it before their
//! first write, and send the plan once the enrollment is saved.

use canvas_db::notify_enrollment_rows as rows;
use canvas_db::notify_store::{self as ns, Notification, Plan, Rendered};

use crate::api::Fallback;
use crate::redirect::html_escape;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    Invitation,
    Registration,
    Notification,
    Accepted,
}

impl Note {
    fn name(self) -> &'static str {
        match self {
            Note::Invitation => "Enrollment Invitation",
            Note::Registration => "Enrollment Registration",
            Note::Notification => "Enrollment Notification",
            Note::Accepted => "Enrollment Accepted",
        }
    }
}

/// One save of an enrollment, as the policy's `whenever` blocks read it.
pub struct EnrollmentSave<'a> {
    pub user_id: i64,
    /// `user.registered?`
    pub user_registered: bool,
    pub kind: &'a str,
    pub self_enrolled: bool,
    pub course_id: i64,
    /// `course.created?` when the save commits (before `claim`)
    pub course_created: bool,
    pub root_account_id: i64,
    pub section_id: i64,
    /// `previously_new_record?`
    pub new_record: bool,
    /// `workflow_state_before_last_save` (None for a new record)
    pub was: Option<&'a str>,
    pub state: &'a str,
    /// `enrollment_state.state` after the save (`state_based_on_date`)
    pub effective: &'a str,
    /// `@re_send_confirmation`
    pub re_send: bool,
}

impl EnrollmentSave<'_> {
    fn notes(&self) -> Vec<Note> {
        let observer = self.kind == "ObserverEnrollment";
        let effective = effective_state(self.state, self.effective);
        let changed = self.new_record || self.was != Some(self.state);
        let invited = (effective == "invited" && changed) || self.re_send;
        let mut out = Vec::new();
        if !self.self_enrolled && self.user_registered && !observer && invited {
            out.push(Note::Invitation);
        }
        if !self.self_enrolled && !self.user_registered && invited {
            out.push(Note::Registration);
        }
        if !self.self_enrolled && !self.course_created && !observer && self.new_record && effective == "active" {
            out.push(Note::Notification);
        }
        let accepted = self.state == "active" && matches!(self.was, Some("invited" | "creation_pending"));
        if !observer && !self.new_record && accepted {
            out.push(Note::Accepted);
        }
        out
    }
}

/// `Enrollment#state_based_on_date` for a workflow state and its
/// `enrollment_states.state` (never view-restricted here).
fn effective_state<'a>(workflow: &'a str, state: &'a str) -> &'a str {
    if !matches!(workflow, "invited" | "active" | "completed") {
        return workflow;
    }
    match state {
        "pending_invited" => "invited",
        "pending_active" => "accepted",
        s => s,
    }
}

/// The messages one or more saves of an enrollment broadcast, planned
/// before any write.
#[derive(Default)]
pub struct EnrollmentBroadcast {
    items: Vec<(Note, Notification, Plan)>,
}

impl EnrollmentBroadcast {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Plans what `save` broadcasts and appends it.
    pub async fn plan(&mut self, ctx: &crate::ctx::Ctx, save: &EnrollmentSave<'_>) -> Result<(), Fallback> {
        let pool = ctx.app.db.default_pool();
        for note in save.notes() {
            let users = match note {
                Note::Invitation | Note::Notification => vec![save.user_id],
                Note::Accepted => {
                    let temp = crate::notifications::root_flag_on(ctx, save.root_account_id, "temporary_enrollments").await?;
                    rows::enrollment_accepted_recipients(pool, save.course_id, save.section_id, save.user_id, temp).await?
                }
                Note::Registration => {
                    // `to { user.communication_channel }`: straight to the channel
                    let Some(n) = ns::notification_by_name(pool, note.name()).await? else { continue };
                    if crate::notifications::suppressed(pool, save.root_account_id, n.category.as_deref().unwrap_or("")).await? {
                        continue;
                    }
                    let Some(cc) = rows::default_channel(pool, save.user_id).await? else { continue };
                    let plan = ns::plan_for(
                        pool, &n, &[save.user_id], &[], None, Some(cc.id), Some(ctx.clock.now_naive()),
                    ).await?;
                    self.items.push((note, n, plan));
                    continue;
                }
            };
            if users.is_empty() {
                continue;
            }
            if let Some((n, plan)) = crate::notifications::plan_context(pool, note.name(), &users, save.root_account_id, &[]).await? {
                self.items.push((note, n, plan));
            }
        }
        Ok(())
    }

    /// Renders and writes every planned message for the saved enrollment.
    /// Called after the enrollment's writes, so every error is `AFTER_WRITE`.
    pub async fn send(self, ctx: &crate::ctx::Ctx, enrollment_id: i64) -> Result<(), Fallback> {
        if self.items.is_empty() {
            return Ok(());
        }
        self.send_inner(ctx, enrollment_id).await.map_err(Fallback::after_write)
    }

    async fn send_inner(self, ctx: &crate::ctx::Ctx, enrollment_id: i64) -> Result<(), Fallback> {
        let pool = ctx.app.db.default_pool();
        let now = ctx.clock.now_naive();
        let base = crate::notifications::base_url(ctx);
        let Some(f) = rows::enrollment_note_facts(pool, enrollment_id).await? else {
            return Ok(());
        };
        let email = ns::user_primary_email(pool, f.user_id).await?.unwrap_or_default();
        let (course_locale, acct_locale) = ns::course_default_locale(pool, f.course_id).await?;
        let default_name = crate::notifications::outgoing_email_default_name(pool, f.root_account_id).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        let channel = rows::default_channel(pool, f.user_id).await?;
        for (note, n, plan) in self.items {
            let registration = n.category.as_deref() == Some("Registration");
            let non_configurable = matches!(n.category.as_deref(), Some("Migration" | "Registration" | "Summaries" | "Alert"));
            let from_name = if non_configurable { default_name.clone() } else { f.course_name.clone() };
            // `infer_locale(user:, context: course)`; a registration plan
            // goes straight to the enrollee's channel
            let locale_of = |uid: i64| {
                let user_locale = match plan.user_locales.get(&uid) {
                    Some(l) => Some(l.as_str()),
                    None if uid == f.user_id => f.user_locale.as_deref(),
                    None => None,
                };
                crate::notifications::infer_course_locale(course_locale.as_deref(), user_locale, acct_locale.as_deref())
                    .to_string()
            };
            let course_for = |uid: i64| -> i64 {
                let target = canvas_core::id::GlobalId(uid).shard();
                let target = if target != 0 { target } else { shard };
                if shard == 0 || target == 0 {
                    f.course_id
                } else {
                    canvas_db::shards::relative_to(f.course_id, shard, target).unwrap_or(f.course_id)
                }
            };
            let rendered: Vec<Rendered> = plan
                .deliveries
                .iter()
                .map(|d| {
                    let msg = Msg { base: &base, f: &f, course_id: course_for(d.user_id), email: &email, channel: channel.as_ref(), registration };
                    let mut r = msg.email(note, &locale_of(d.user_id));
                    r.from_name = Some(from_name.clone());
                    r
                })
                .collect();
            let mut summaries = Vec::with_capacity(plan.summaries.len());
            for s in &plan.summaries {
                let msg = Msg { base: &base, f: &f, course_id: course_for(s.user_id), email: &email, channel: channel.as_ref(), registration };
                let (subject, url, body) = msg.summary(note, &locale_of(s.user_id));
                summaries.push(ns::SummaryText {
                    subject,
                    url: Some(url),
                    body,
                    send_at: crate::notifications::summary_send_at(s, shard, now)?,
                });
            }
            let stream = ns::StreamCtx { context_type: "Course", context_id: f.course_id, short_name: "" };
            ns::write_full(
                ctx.app.db.login_pool(),
                &n,
                &plan,
                "Enrollment",
                f.id,
                Some(f.root_account_id),
                &rendered,
                &summaries,
                &[],
                &stream,
                now,
            )
            .await?;
        }
        Ok(())
    }
}

/// The facts every `enrollment_*` template reads.
struct Msg<'a> {
    base: &'a str,
    f: &'a rows::EnrollmentNoteFacts,
    course_id: i64,
    email: &'a str,
    channel: Option<&'a rows::DefaultChannel>,
    registration: bool,
}

impl Msg<'_> {
    fn role(&self, locale: &str) -> String {
        self.f.role.clone().unwrap_or_else(|| crate::routes::users::readable_enrollment_type(locale, &self.f.kind))
    }

    fn course_param(&self) -> String {
        crate::shard::to_param(self.course_id)
    }

    fn course_link(&self) -> String {
        format!("{}/courses/{}", self.base, self.course_param())
    }

    fn invitation_link(&self) -> String {
        format!("{}/courses/{}?invitation={}", self.base, self.course_param(), self.f.uuid.as_deref().unwrap_or_default())
    }

    fn email(&self, note: Note, locale: &str) -> Rendered {
        let f = self.f;
        match note {
            Note::Invitation | Note::Registration => invitation_message(
                self.base,
                locale,
                &InvitationFacts {
                    course_id: self.course_id,
                    course: &f.course_name,
                    account: f.account_name.as_deref().unwrap_or_default(),
                    role: f.role.as_deref(),
                    kind: &f.kind,
                    uuid: f.uuid.as_deref(),
                    login: f.login.as_deref(),
                    user_name: f.user_name.as_deref().unwrap_or_default(),
                    user_registered: f.user_workflow_state == "registered",
                },
                self.email,
                "",
                self.registration,
            ),
            Note::Notification => self.notification_email(locale),
            Note::Accepted => self.accepted_email(locale),
        }
    }

    fn notification_email(&self, locale: &str) -> Rendered {
        let f = self.f;
        let role = self.role(locale);
        let vars = [("course", f.course_name.as_str()), ("role_type", role.as_str())];
        let t = |key: &str, default: &str| crate::i18n::t(locale, &format!("messages.enrollment_notification.email.{key}"), default, &[]);
        let link = self.course_link();
        let sentence = crate::i18n::t_inferred(
            locale,
            "You've been enrolled in the course, %{course}. Course role: %{role_type}",
            &vars,
        );
        let name = f.user_name.as_deref().unwrap_or_default();
        let login = f.login.clone().unwrap_or_else(|| t("none", "none"));
        let label = |key: &str, default: &str| crate::i18n::before_label(locale, &t(key, default));
        // `registration_confirmation_url(code, host: HostUrl.context_host(course))`
        let register = (f.user_workflow_state != "registered")
            .then_some(self.channel)
            .flatten()
            .map(|cc| format!("{}/register/{}", self.base, cc.confirmation_code.as_deref().unwrap_or_default()));
        let mut body = format!("\n{sentence}\n{} {name}\n{} {}\n", label("name", "Name"), label("email", "Email"), self.email);
        if self.email != login {
            body.push_str(&format!("{} {login}", label("username", "Username")));
        }
        body.push_str("\n\n");
        if let Some(url) = &register {
            body.push_str(&crate::i18n::t(
                locale,
                "messages.enrollment_notification.email.register",
                "Visit %{link} to complete registration",
                &[("link", url)],
            ));
            body.push('\n');
        }
        body.push_str(&format!("\n{}\n{link}\n", t("details", "Visit the course page here:")));
        if !self.registration {
            body = crate::notifications::with_footer_loc(self.base, locale, &body);
        }
        let th = |key: &str, default: &str| t(&format!("html.{key}"), default);
        let mut inner = format!(
            "\n<p>\n  {}\n</p>\n\n{}",
            html_escape(&sentence),
            login_table(&th("name", "Name"), name, &th("email", "Email"), self.email),
        );
        if self.email != login {
            inner.push_str(&username_row(&th("username", "Username"), &login));
        }
        inner.push_str("</table>\n\n");
        inner.push_str(&get_started(&link, &crate::i18n::t_inferred(locale, "Get Started", &[])));
        let footer = match &register {
            Some(url) => format!(
                "<a href=\"{}\">\n      {}\n    </a>",
                html_escape(url),
                html_escape(&th("complete_registration_link", "Click here to complete registration"))
            ),
            None => format!(
                "<a href=\"{}\">\n      {}\n    </a>",
                html_escape(&link),
                html_escape(&th("link", "Click here to view the course page"))
            ),
        };
        Rendered {
            subject: t("subject", "Course Enrollment"),
            body,
            html_body: crate::notifications::layout_loc(self.base, locale, &inner, Some(&footer)),
            url: Some(link),
            from_name: None,
            reply_to_name: None,
        }
    }

    fn accepted_vars(&self, locale: &str) -> (String, String) {
        let f = self.f;
        let role = self.role(locale);
        let user = f.user_name.as_deref().unwrap_or_default();
        let sentence = crate::i18n::t_inferred(
            locale,
            "%{user} just accepted their invitation to participate in the course, %{course}. Course role: %{role_type}",
            &[("user", user), ("course", f.course_name.as_str()), ("role_type", role.as_str())],
        );
        (user.to_string(), sentence)
    }

    fn accepted_email(&self, locale: &str) -> Rendered {
        let (user, sentence) = self.accepted_vars(locale);
        let t = |key: &str, default: &str, vars: &[(&str, &str)]| {
            crate::i18n::t(locale, &format!("messages.enrollment_accepted.email.{key}"), default, vars)
        };
        let link = format!("{}/courses/{}/users", self.base, self.course_param());
        let mut body = format!("\n{sentence}\n\n{}\n{link}\n", t("details", "See the list of current enrollments here:", &[]));
        if !self.registration {
            body = crate::notifications::with_footer_loc(self.base, locale, &body);
        }
        let inner = format!("\n<p>\n  {}\n</p>\n", html_escape(&sentence));
        let footer = format!(
            "<a href=\"{}\">\n    {}\n  </a>",
            html_escape(&link),
            html_escape(&t("html.details", "See the list of current enrollments", &[]))
        );
        Rendered {
            subject: t("subject", "%{user} accepted the Course Invitation", &[("user", &user)]),
            body,
            html_body: crate::notifications::layout_loc(self.base, locale, &inner, Some(&footer)),
            url: Some(link),
            from_name: None,
            reply_to_name: None,
        }
    }

    /// `parse!("summary")`: the subject, link and body.
    fn summary(&self, note: Note, locale: &str) -> (String, String, String) {
        let f = self.f;
        let role = self.role(locale);
        let vars = [("course", f.course_name.as_str()), ("role_type", role.as_str())];
        let subject = |template: &str, default: &str, vars: &[(&str, &str)]| {
            crate::i18n::t(locale, &format!("messages.{template}.summary.subject"), default, vars)
        };
        match note {
            Note::Invitation | Note::Registration => (
                subject("enrollment_invitation", "Course Invitation", &[]),
                self.invitation_link(),
                format!(
                    "\n{}\n",
                    crate::i18n::t_inferred(
                        locale,
                        "You've been invited to the course, %{course}. Course role: %{role_type}",
                        &vars
                    )
                ),
            ),
            Note::Notification => (
                subject("enrollment_notification", "Course Enrollment", &[]),
                self.course_link(),
                // enrollment_notification.summary.erb has no trailing newline
                format!(
                    "\n{}",
                    crate::i18n::t_inferred(
                        locale,
                        "You've been enrolled in the course, %{course}. Course role: %{role_type}",
                        &vars
                    )
                ),
            ),
            Note::Accepted => {
                let (user, sentence) = self.accepted_vars(locale);
                (
                    subject("enrollment_accepted", "%{user} accepted the Course Invitation", &[("user", &user)]),
                    format!("{}/courses/{}/users", self.base, self.course_param()),
                    format!("\n{sentence}\n"),
                )
            }
        }
    }
}

fn login_table(name_label: &str, name: &str, email_label: &str, email: &str) -> String {
    format!(
        r###"<table border="0" style="font-size: 14px; color: #444444;
    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';
    border-collapse: collapse;">
    <tr>
        <td style="padding-right: 10px;">{}:</td>
        <td style="font-weight: bold;">{}</td>
    </tr>
    <tr>
        <td style="padding-right: 10px">{}:</td>
        <td style="font-weight: bold;">{}</td>
    </tr>
"###,
        html_escape(name_label),
        html_escape(name),
        html_escape(email_label),
        html_escape(email),
    )
}

fn username_row(label: &str, login: &str) -> String {
    format!(
        r#"      <tr>
          <td style="padding-right: 10px;">{}:</td>
          <td style="font-weight: bold;">{}</td>
      </tr>
"#,
        html_escape(label),
        html_escape(login),
    )
}

fn get_started(link: &str, label: &str) -> String {
    format!(
        r###"<br><br>

<table width="100%" border="0" style="text-align:center;">
  <tr>
    <td>
      <a href="{}" style="color: #FFFFFF; background-color: #2B7ABC; padding: 8px 40px; border-radius: 3px; text-decoration: none; font-weight: bold;">
        {}
      </a>
    </td>
  </tr>
</table>
"###,
        html_escape(link),
        html_escape(label),
    )
}

/// What the invitation and registration templates read.
pub struct InvitationFacts<'a> {
    pub course_id: i64,
    pub course: &'a str,
    /// `course.root_account.name`
    pub account: &'a str,
    /// a custom role's name
    pub role: Option<&'a str>,
    pub kind: &'a str,
    pub uuid: Option<&'a str>,
    pub login: Option<&'a str>,
    pub user_name: &'a str,
    pub user_registered: bool,
}

/// The enrollment invitation (registered user) and registration templates:
/// the course link and the login table. Registration omits the settings
/// link and, for a Registration-category notification, the footer.
pub fn invitation_message(
    base: &str,
    locale: &str,
    e: &InvitationFacts<'_>,
    email: &str,
    from_name: &str,
    registration: bool,
) -> Rendered {
    let registered = e.user_registered;
    let template = if registered { "enrollment_invitation" } else { "enrollment_registration" };
    let role = e.role.map(str::to_string).unwrap_or_else(|| crate::routes::users::readable_enrollment_type(locale, e.kind));
    let vars = [("course", e.course), ("role_type", &role), ("account", e.account)];
    let t = |key: &str, default: &str| crate::i18n::t(locale, &format!("messages.{template}.email.{key}"), default, &vars);
    let link = format!("{base}/courses/{}?invitation={}", crate::shard::to_param(e.course_id), e.uuid.unwrap_or_default());
    let invitation = if registered {
        "You've been invited to participate in the course, %{course}. Course role: %{role_type}"
    } else {
        "You've been invited to participate in a class at %{account}.  The class is called %{course}. Course role: %{role_type}"
    };
    let sentence = crate::i18n::t_inferred(locale, invitation, &vars);
    let para = if registered { sentence.clone() } else { t("html.body", invitation) };
    let details = t(
        "details",
        if registered {
            "Visit the course page here:"
        } else {
            "You'll need to register with Canvas before you can participate in the class.  To get started, visit the course page here:"
        },
    );
    let login = e.login.map(str::to_string).unwrap_or_else(|| t("none", "none"));
    let label = |key: &str, default: &str| crate::i18n::before_label(locale, &t(&format!("html.{key}"), default));
    let mut body = format!("\n{sentence}\n\n{} {}\n{} {email}\n", label("name", "Name"), e.user_name, label("email", "Email"));
    if email != login {
        body.push_str(&format!("{} {login}", label("username", "Username")));
    }
    body.push_str(&format!("\n\n{details}\n{link}\n"));
    if !registration {
        body = crate::notifications::with_footer_loc(base, locale, &body);
    }
    let mut inner = format!(
        "\n\n<p>\n  {}\n</p>\n\n{}",
        html_escape(&para),
        login_table(&t("html.name", "Name"), e.user_name, &t("html.email", "Email"), email),
    );
    if login != email {
        inner.push_str(&username_row(&t("html.username", "Username"), &login));
    }
    if !registered {
        inner.insert(0, '\n');
    }
    inner.push_str("</table>\n\n");
    if !registered {
        let details = t("html.details", "You'll need to register with Canvas before you can participate in the class.");
        inner.push_str(&format!("<p>{}</p>\n\n", html_escape(&details)));
    }
    inner.push_str(&get_started(&link, &crate::i18n::t_inferred(locale, "Get Started", &[])));
    let footer = registered.then(|| {
        format!(
            "<a href=\"{}\">\n    {}\n  </a>",
            html_escape(&link),
            html_escape(&t("html.link", "Click here to view the course page")),
        )
    });
    Rendered {
        subject: t("subject", "Course Invitation"),
        body,
        html_body: crate::notifications::layout_with_profile(base, locale, &inner, footer.as_deref(), registered),
        url: Some(link),
        from_name: Some(from_name.to_string()),
        reply_to_name: None,
    }
}
