//! `CommunicationChannel#send_otp!` and what it delivers through:
//! `Mailer.create_message` (the Mail gem's message), `Mailer.deliver`
//! (`Net::SMTP` with ActionMailer's settings from `outgoing_mail.yml`), and
//! `Services::NotificationService.process` (an SQS message, or nothing
//! without a configured queue). Outside production every send is inline.

pub use canvas_web_core::routes::auth::otp_mail::*;
use crate::api::Fallback;
use crate::ctx::Ctx;

/// `CommunicationChannel::TYPE_*` and `path` of the channel the code goes to.
pub(crate) struct Channel {
    pub id: i64,
    pub path: String,
    pub path_type: String,
}

/// `CommunicationChannel#e164_path`.
pub(crate) fn e164_path(path: &str) -> Option<String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if path.strip_prefix('+').is_some_and(digits) {
        return Some(path.to_string());
    }
    let number = if digits(path) {
        Some(path)
    } else {
        path.split_once('@').filter(|(n, d)| digits(n) && !d.is_empty()).map(|(n, _)| n)
    };
    number.map(|n| format!("+1{n}"))
}

/// `CommunicationChannel#otp_impaired?`: an SMS number outside the US.
pub(crate) fn otp_impaired(cc: &Channel) -> bool {
    cc.path_type == "sms" && e164_path(&cc.path).is_some_and(|p| !p.trim_start_matches('+').starts_with('1'))
}

/// `cc.send_otp!(code, @domain_root_account)`.
pub(crate) async fn send_otp(ctx: &Ctx, cc: &Channel, code: &str, user_id: i64) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
    let message = crate::i18n::t(
        &locale,
        "communication_channel.body",
        "Your Canvas verification code is %{verification_code}",
        &[("verification_code", code)],
    );
    match cc.path_type.as_str() {
        "sms" => {
            let via_service = canvas_db::settings::get(pool, "mfa_via_sms").await.map_err(crate::api::raised::db_err)?.is_none_or(|v| v == "true");
            if via_service
                && let Some(e164) = e164_path(&cc.path)
                && feature_enabled(ctx, Some(ctx.domain_root_account.id), "notification_service").await?
            {
                let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + cc.id;
                return notification_service(ctx, &format!("otp:{gid}"), &message, "sms", &e164, true).await;
            }
            // `send_otp_via_sms_gateway!`: a temp message without a context
            let mail = Mail { to: cc.path.clone(), subject: "Create message".into(), text: message, html: None, auto_generated: false };
            deliver(ctx, mail).await
        }
        "email" => {
            let base = crate::notifications::base_url(ctx);
            let text = format!(
                "Your Canvas verification code is {code}\n\n\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following this guide\nunder the \"Verify via Authenticator App\" section:\nhttps://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app"
            );
            let inner = format!(
                "<p>\nYour Canvas verification code is <b>{code}</b>\n</p>\n\n<p>\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following <a href=\"https://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app\">\nthis guide</a> under the \"Verify via Authenticator App\" section.\n</p>\n",
                code = crate::redirect::html_escape(code)
            );
            // `parse!` renders in the user's locale
            let user_locale = canvas_db::auth_rows::find_user(pool, user_id)
                .await
                .map_err(crate::api::raised::db_err)?
                .and_then(|u| u.locale)
                .filter(|l| !l.is_empty())
                .unwrap_or(locale);
            let html = crate::notifications::layout_loc(&base, &user_locale, &inner, None);
            let mail = Mail { to: cc.path.clone(), subject: "Canvas Verification Code".into(), text, html: Some(html), auto_generated: true };
            deliver(ctx, mail).await
        }
        other => Err(Fallback::raised("RuntimeError", format!("OTP not supported for {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_m_like_ruby() {
        assert_eq!(pack_m("Votre code de vérification Canvas est 123456".as_bytes()), "Votre code de v=C3=A9rification Canvas est 123456=\n");
        let long = "x".repeat(80);
        assert_eq!(pack_m(long.as_bytes()), format!("{}=\n{}=\n", "x".repeat(73), "x".repeat(7)));
    }

    #[test]
    fn e164() {
        assert_eq!(e164_path("5551234567@txt.example.com").as_deref(), Some("+15551234567"));
        assert_eq!(e164_path("+445551234").as_deref(), Some("+445551234"));
        assert_eq!(e164_path("abc@x").as_deref(), None);
    }
}
