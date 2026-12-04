//! Ctx against Ruby-made fixtures (`fixtures/generate.rb`): session cookies
//! from encrypted_cookie_store, CSRF tokens from MaskingSecrets, and an access
//! token Ruby hashed. Each test seeds `canvas_rust_test` (from
//! `rust/scripts/rust-test-db.sh`) to match the fixture.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{Mutex, MutexGuard};

use axum::http::{Method, Request, StatusCode};
use axum::response::IntoResponse;
use canvas_core::cookie::CookieKey;
use canvas_db::Shards;
use canvas_web::{App, Ctx, CtxError, Source, proxy::Upstream};
use serde_json::Value as Json;
use sqlx::PgPool;

fn fixture() -> Json {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/ctx.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Tests share one database, so they run one at a time.
static DB: Mutex<()> = Mutex::const_new(());

struct World {
    fx: Json,
    app: Arc<App>,
    pool: PgPool,
    _lock: MutexGuard<'static, ()>,
}

const USER: i64 = 101;
const PSEUDONYM: i64 = 201;
const TARGET: i64 = 102;
const ROOT: i64 = 1001;
const OTHER_ROOT: i64 = 1003;

async fn world(test_mode: bool) -> World {
    let lock = DB.lock().await;
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL")
        .expect("CANVAS_RUST_TEST_DATABASE_URL; run rust/scripts/rust-test-db.sh");
    let pool = PgPool::connect(&url).await.unwrap();
    let fx = fixture();
    let token = &fx["token"];
    let seed = format!(
        "SET session_replication_role = replica;
         DELETE FROM public.settings; DELETE FROM public.accounts; DELETE FROM public.users;
         DELETE FROM public.pseudonyms; DELETE FROM public.developer_keys;
         DELETE FROM public.developer_key_account_bindings; DELETE FROM public.access_tokens;
         DELETE FROM public.switchman_shards; DELETE FROM public.enrollments;
         INSERT INTO public.switchman_shards (id, \"default\", created_at, updated_at) VALUES ({shard}, true, now(), now());
         INSERT INTO public.accounts (id, root_account_id, workflow_state, name, created_at, updated_at) VALUES
           (0, 0, 'active', 'Dummy', now(), now()), ({ROOT}, 0, 'active', 'Default', now(), now()),
           (1002, 0, 'active', 'Site Admin', now(), now()), ({OTHER_ROOT}, 0, 'active', 'Other', now(), now());
         INSERT INTO public.settings (name, value, created_at, updated_at) VALUES
           ('default_account_id', '{ROOT}', now(), now()), ('site_admin_account_id', '1002', now(), now());
         INSERT INTO public.users (id, name, workflow_state, created_at, updated_at) VALUES
           ({USER}, 'Teacher', 'registered', now(), now()), ({TARGET}, 'Student', 'registered', now(), now());
         INSERT INTO public.pseudonyms (id, user_id, account_id, workflow_state, unique_id, unique_id_normalized,
           crypted_password, password_salt, persistence_token, single_access_token, perishable_token,
           created_at, updated_at) VALUES
           ({PSEUDONYM}, {USER}, {ROOT}, 'active', 'teacher', 'teacher', 'x', 'x', '{persistence}', 'x', 'x', now(), now()),
           (202, {TARGET}, {ROOT}, 'active', 'student', 'student', 'x', 'x', 'other', 'x', 'x', now(), now());
         INSERT INTO public.developer_keys (id, account_id, workflow_state, root_account_id, created_at, updated_at)
           VALUES (301, NULL, 'active', 1002, now(), now());
         INSERT INTO public.developer_key_account_bindings (developer_key_id, account_id, workflow_state,
           root_account_id, created_at, updated_at) VALUES (301, 1002, 'on', 1002, now(), now());
         INSERT INTO public.access_tokens (id, developer_key_id, user_id, crypted_token, token_hint,
           workflow_state, root_account_id, created_at, updated_at)
           VALUES (401, 301, {USER}, '{crypted}', 'hint', 'active', {ROOT}, now(), now());
         RESET session_replication_role;",
        shard = fx["shard"],
        persistence = fx["persistence_token"].as_str().unwrap(),
        crypted = token["crypted"].as_str().unwrap(),
    );
    sqlx::raw_sql(&seed).execute(&pool).await.unwrap();
    let app = Arc::new(App {
        db: Shards::from_default_pool(pool.clone()),
        cookie_key: Some(CookieKey::new(fx["secret"].as_str().unwrap()).unwrap()),
        encryption_keys: canvas_web::EncryptionKeys::new(fx["encryption_key"].as_str().unwrap().to_string(), vec![]),
        test_mode,
        upstream: Upstream::new("http://127.0.0.1:9").unwrap(),
        flags: Default::default(),
    });
    World {
        fx,
        app,
        pool,
        _lock: lock,
    }
}

impl World {
    fn cookie(&self, name: &str) -> String {
        format!(
            "_normandy_session={}",
            self.fx["cookies"][name].as_str().unwrap()
        )
    }

    fn token(&self) -> String {
        format!("Bearer {}", self.fx["token"]["value"].as_str().unwrap())
    }

    /// Test-mode clock headers pinned to `secs` after the cookies were written.
    fn at(&self, secs: i64) -> (&'static str, String) {
        let t = self.fx["cookie_time"].as_i64().unwrap() + secs;
        let now = chrono::DateTime::from_timestamp(t, 0).unwrap();
        ("x-canvas-test-now", now.to_rfc3339())
    }

    async fn ctx(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, String)],
    ) -> Result<Ctx, CtxError> {
        let mut req = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        req = req.header("x-canvas-test-time-frozen", "1");
        let (parts, ()) = req.body(()).unwrap().into_parts();
        Ctx::build(&self.app, &parts).await
    }

    async fn sql(&self, q: &str) {
        sqlx::raw_sql(q).execute(&self.pool).await.unwrap();
    }
}

fn user_ids(ctx: &Ctx) -> Option<(i64, Option<i64>, Option<i64>)> {
    ctx.login.as_ref().map(|l| {
        (
            l.user.id,
            l.pseudonym.as_ref().map(|p| p.id),
            l.real.as_ref().map(|r| r.user.id),
        )
    })
}

async fn rejection(r: Result<Ctx, CtxError>) -> (StatusCode, String) {
    let res = r.err().expect("a rejection").into_response();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn ruby_session_logs_in() {
    let w = world(true).await;
    let ctx = w
        .ctx(
            Method::GET,
            "/courses",
            &[("cookie", w.cookie("login")), w.at(60)],
        )
        .await
        .unwrap();
    assert_eq!(user_ids(&ctx), Some((USER, Some(PSEUDONYM), None)));
    assert_eq!(ctx.login.unwrap().source, Source::Session);
    assert_eq!(ctx.domain_root_account.id, ROOT);
    assert_eq!(
        ctx.session.unwrap().credentials.unwrap().1,
        w.fx["persistence_token"]
    );
}

#[tokio::test]
async fn session_is_void_when_it_should_be() {
    let w = world(true).await;
    let anon = |c: Result<Ctx, CtxError>| user_ids(&c.unwrap());
    let wrong = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("wrong_persistence_token")), w.at(60)],
        )
        .await;
    assert_eq!(anon(wrong), None, "persistence token mismatch");
    let expired = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("login")), w.at(86_401)],
        )
        .await;
    assert_eq!(anon(expired), None, "past expire_after");

    let logout =
        chrono::DateTime::from_timestamp(w.fx["cookie_time"].as_i64().unwrap() + 10, 0).unwrap();
    w.sql(&format!(
        "UPDATE public.users SET last_logged_out = '{}' WHERE id = {USER}",
        logout.naive_utc()
    ))
    .await;
    let logged_out = w
        .ctx(Method::GET, "/", &[("cookie", w.cookie("login")), w.at(60)])
        .await;
    assert_eq!(anon(logged_out), None, "cookie older than last_logged_out");
    // a logout in the future (clock skew) is ignored
    let early = w
        .ctx(Method::GET, "/", &[("cookie", w.cookie("login")), w.at(5)])
        .await;
    assert_eq!(anon(early).map(|u| u.0), Some(USER));

    w.sql(&format!("UPDATE public.users SET last_logged_out = NULL WHERE id = {USER};
                    UPDATE public.pseudonyms SET workflow_state = 'suspended' WHERE id = {PSEUDONYM}")).await;
    let suspended = w
        .ctx(Method::GET, "/", &[("cookie", w.cookie("login")), w.at(60)])
        .await;
    assert_eq!(anon(suspended), None, "suspended pseudonym");

    let cas = w
        .ctx(Method::GET, "/", &[("cookie", w.cookie("cas")), w.at(60)])
        .await;
    assert_eq!(rejection(cas).await.0, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn bearer_token_on_api_routes_only() {
    let w = world(true).await;
    let auth = ("authorization", w.token());
    let ctx = w
        .ctx(Method::GET, "/api/v1/courses", &[auth.clone(), w.at(0)])
        .await
        .unwrap();
    assert_eq!(user_ids(&ctx), Some((USER, Some(PSEUDONYM), None)));
    assert!(matches!(ctx.login.unwrap().source, Source::Token(t) if t.id == 401));
    let used: Option<chrono::NaiveDateTime> =
        sqlx::query_scalar("SELECT last_used_at FROM public.access_tokens WHERE id = 401")
            .fetch_one(&w.pool)
            .await
            .unwrap();
    assert!(used.is_some(), "used! touches last_used_at");

    let query = format!(
        "/api/v1/courses?access_token={}",
        w.fx["token"]["value"].as_str().unwrap()
    );
    assert!(
        w.ctx(Method::GET, &query, &[w.at(0)])
            .await
            .unwrap()
            .login
            .is_some()
    );

    let page = w
        .ctx(Method::GET, "/courses", &[auth.clone(), w.at(0)])
        .await
        .unwrap();
    assert!(page.login.is_none(), "tokens are only read for /api/");
}

#[tokio::test]
async fn bad_tokens_get_rails_401s() {
    let w = &world(true).await;
    let call = |auth: String| async move {
        rejection(
            w.ctx(
                Method::GET,
                "/api/v1/courses",
                &[("authorization", auth), w.at(0)],
            )
            .await,
        )
        .await
    };
    let invalid = (
        StatusCode::UNAUTHORIZED,
        r#"{"errors":[{"message":"Invalid access token."}]}"#.to_string(),
    );
    assert_eq!(call("Bearer nope".into()).await, invalid);

    w.sql("UPDATE public.developer_key_account_bindings SET workflow_state = 'off'")
        .await;
    assert_eq!(call(w.token()).await, invalid, "key not on for the account");
    w.sql("UPDATE public.developer_key_account_bindings SET workflow_state = 'on'")
        .await;

    w.sql("UPDATE public.access_tokens SET workflow_state = 'deleted'")
        .await;
    assert!(call(w.token()).await.1.contains("Revoked access token."));
    w.sql("UPDATE public.access_tokens SET workflow_state = 'active', permanent_expires_at = '2000-01-01'").await;
    assert_eq!(
        call(w.token()).await.1,
        r#"{"errors":[{"expired_at":"2000-01-01T00:00:00Z","message":"Expired access token."}]}"#
    );
}

#[tokio::test]
async fn masquerade() {
    let w = world(true).await;
    let as_self = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("masquerade_self")), w.at(60)],
        )
        .await;
    assert_eq!(
        user_ids(&as_self.unwrap()),
        Some((USER, Some(PSEUDONYM), None))
    );

    // the global id routes through the default shard to local id 102
    let other = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("masquerade_other")), w.at(60)],
        )
        .await;
    assert_eq!(
        rejection(other).await.0,
        StatusCode::NOT_IMPLEMENTED,
        "needs the permission check"
    );

    // shard rows aren't cached: with the row gone, that shard is unknown
    w.sql("DELETE FROM public.switchman_shards").await;
    let unknown = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("masquerade_other")), w.at(60)],
        )
        .await;
    assert_eq!(
        user_ids(&unknown.unwrap()),
        Some((USER, Some(PSEUDONYM), None))
    );

    let auth = ("authorization", w.token());
    let missing = w
        .ctx(
            Method::GET,
            "/api/v1/courses?as_user_id=999",
            &[auth.clone(), w.at(0)],
        )
        .await;
    assert_eq!(
        rejection(missing).await,
        (
            StatusCode::UNAUTHORIZED,
            r#"{"errors":"Invalid as_user_id"}"#.into()
        )
    );

    w.sql(&format!(
        "UPDATE public.access_tokens SET user_id = {TARGET}, real_user_id = {USER}"
    ))
    .await;
    let token = w
        .ctx(Method::GET, "/api/v1/courses", &[auth.clone(), w.at(0)])
        .await;
    assert_eq!(
        user_ids(&token.unwrap()),
        Some((TARGET, Some(202), Some(USER))),
        "masquerading token"
    );
    let change = w
        .ctx(
            Method::GET,
            &format!("/api/v1/courses?as_user_id={USER}"),
            &[auth, w.at(0)],
        )
        .await;
    assert!(
        rejection(change)
            .await
            .1
            .contains("Cannot change masquerade")
    );
}

#[tokio::test]
async fn test_headers_only_in_test_mode() {
    let w = world(true).await;
    let headers = [
        ("x-canvas-test-pseudonym", PSEUDONYM.to_string()),
        ("x-canvas-test-domain-root-account", OTHER_ROOT.to_string()),
        w.at(0),
    ];
    let ctx = w.ctx(Method::GET, "/", &headers).await.unwrap();
    assert_eq!(user_ids(&ctx), Some((USER, Some(PSEUDONYM), None)));
    assert_eq!(ctx.domain_root_account.id, OTHER_ROOT);
    let pinned = w.fx["cookie_time"].as_i64().unwrap();
    assert_eq!(ctx.clock.now().timestamp(), pinned, "frozen clock");
    drop(w);

    let w = world(false).await;
    let ctx = w.ctx(Method::GET, "/", &headers).await.unwrap();
    assert!(ctx.login.is_none());
    assert_eq!(ctx.domain_root_account.id, ROOT);
    assert!((ctx.clock.now().timestamp() - chrono::Utc::now().timestamp()).abs() < 5);
}

#[tokio::test]
async fn csrf_state() {
    let w = world(true).await;
    let csrf = &w.fx["csrf"];
    let cookies = format!(
        "{}; _csrf_token={}",
        w.cookie("login"),
        csrf["cookie"].as_str().unwrap()
    );
    let on = ("x-canvas-test-forgery", "1".to_string());
    let submitted = csrf["submitted"].as_str();
    let other = csrf["other"].as_str();

    let post = w
        .ctx(
            Method::POST,
            "/courses",
            &[("cookie", cookies.clone()), on.clone(), w.at(60)],
        )
        .await
        .unwrap();
    assert!(post.csrf.checked);
    assert!(
        post.csrf.accepts(submitted),
        "Ruby's re-masked token matches the Ruby cookie"
    );
    assert!(!post.csrf.accepts(other));
    assert!(!post.csrf.accepts(None));

    let get = w
        .ctx(
            Method::GET,
            "/courses",
            &[("cookie", cookies.clone()), on.clone(), w.at(60)],
        )
        .await
        .unwrap();
    assert!(!get.csrf.checked, "GET is never checked");
    let off = w
        .ctx(
            Method::POST,
            "/courses",
            &[("cookie", cookies.clone()), w.at(60)],
        )
        .await
        .unwrap();
    assert!(!off.csrf.checked, "test env default is off");

    let token_api = w
        .ctx(
            Method::POST,
            "/api/v1/courses",
            &[("authorization", w.token()), on.clone(), w.at(0)],
        )
        .await;
    assert!(!token_api.unwrap().csrf.checked, "api && !in_app skips");
    let session_api = w
        .ctx(
            Method::POST,
            "/api/v1/courses",
            &[("cookie", cookies), on, w.at(60)],
        )
        .await;
    assert!(
        session_api.unwrap().csrf.checked,
        "browser session on /api/ is checked"
    );
}

#[tokio::test]
async fn no_masquerade_without_a_permitted_actor() {
    let w = world(true).await;
    // the target is a fake student, the case Rails waves through on its own
    w.sql(&format!(
        "SET session_replication_role = replica;
         INSERT INTO public.enrollments (user_id, course_id, course_section_id, root_account_id, role_id,
           type, workflow_state, created_at, updated_at)
           VALUES ({TARGET}, 1, 1, {ROOT}, 1, 'StudentViewEnrollment', 'active', now(), now());
         RESET session_replication_role;"
    ))
    .await;

    let anon = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("anonymous_become")), w.at(60)],
        )
        .await
        .unwrap();
    assert_eq!(
        user_ids(&anon),
        None,
        "anonymous plus become_user_id logs nobody in"
    );

    let api = w
        .ctx(
            Method::GET,
            &format!("/api/v1/courses?as_user_id={TARGET}"),
            &[w.at(0)],
        )
        .await;
    assert_eq!(rejection(api).await.0, StatusCode::UNAUTHORIZED);

    let teacher = w
        .ctx(
            Method::GET,
            "/",
            &[("cookie", w.cookie("masquerade_other")), w.at(60)],
        )
        .await;
    assert_eq!(
        rejection(teacher).await.0,
        StatusCode::NOT_IMPLEMENTED,
        "never granted before the permission check exists"
    );
}

#[tokio::test]
async fn session_pseudonym_must_work_for_the_root_account() {
    let w = world(true).await;
    let headers = [("cookie", w.cookie("login")), w.at(60)];
    let login = || w.ctx(Method::GET, "/", &headers);

    w.sql(&format!(
        "UPDATE public.pseudonyms SET account_id = {OTHER_ROOT} WHERE id = {PSEUDONYM}"
    ))
    .await;
    assert_eq!(
        user_ids(&login().await.unwrap()),
        None,
        "another tenant's pseudonym"
    );

    w.sql(&format!(
        "UPDATE public.pseudonyms SET account_id = 1002 WHERE id = {PSEUDONYM}"
    ))
    .await;
    assert_eq!(
        user_ids(&login().await.unwrap()).map(|u| u.0),
        Some(USER),
        "site admin is trusted"
    );
}
