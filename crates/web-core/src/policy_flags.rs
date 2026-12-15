//! Feature flag answers for crate `policy`. Its rules ask for flags
//! synchronously, while flags load from the database, so [`PolicyFlags::settle`]
//! runs a question, loads the flags it asked for, and asks again until no
//! new flag comes up. Every answer is then the one Rails gives.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use canvas_flags::{Env, EvalError, Registry, Target};
use canvas_policy::Features;
use canvas_policy::ids::AccountId;

/// A rule reads at most a few flags, each of which can expose one more.
const MAX_ROUNDS: usize = 8;

type Key = (AccountId, String);

pub struct PolicyFlags<'r> {
    registry: &'r Registry,
    /// `(feature_enabled?, feature_allowed?)` per account and flag.
    known: HashMap<Key, (bool, bool)>,
    /// Asked for but not loaded yet; answered false meanwhile.
    missed: Mutex<HashSet<Key>>,
}

impl<'r> PolicyFlags<'r> {
    pub fn new(registry: &'r Registry) -> PolicyFlags<'r> {
        PolicyFlags { registry, known: HashMap::new(), missed: Mutex::default() }
    }

    /// `ask`'s answer once it reads only loaded flags.
    pub async fn settle<T>(&mut self, env: &Env<'_>, mut ask: impl FnMut(&dyn Features) -> T) -> Result<T, EvalError> {
        for _ in 0..MAX_ROUNDS {
            let answer = ask(&*self);
            let missed: Vec<Key> = self.missed.get_mut().expect("policy flags").drain().collect();
            if missed.is_empty() {
                return Ok(answer);
            }
            for (account, flag) in missed {
                let target = Target::account(env, account.0).await?;
                let answer = (env.feature_enabled(&target, &flag).await?, env.feature_allowed(&target, &flag).await?);
                self.known.insert((account, flag), answer);
            }
        }
        Err(EvalError::Unported("policy flags did not settle"))
    }

    fn get(&self, account: AccountId, flag: &str) -> (bool, bool) {
        let key = (account, flag.to_string());
        match self.known.get(&key) {
            Some(&v) => v,
            None => {
                self.missed.lock().expect("policy flags").insert(key);
                (false, false)
            }
        }
    }
}

impl Features for PolicyFlags<'_> {
    fn enabled(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).0
    }
    fn allowed(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).1
    }
    fn exists(&self, flag: &str) -> bool {
        self.registry.exists(flag)
    }
}

/// `context.feature_enabled?(name)` for a context this request already read.
pub async fn enabled(
    ctx: &crate::ctx::Ctx,
    context: canvas_db::feature_flags::ContextRef,
    name: &str,
) -> Result<bool, crate::api::Fallback> {
    use crate::api::raised::db_err;
    let app = &ctx.app;
    let env = Env {
        pool: app.db.default_pool(),
        registry: &app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let target = Target::existing(&env, context).await.map_err(db_err)?;
    env.feature_enabled(&target, name).await.map_err(db_err)
}
