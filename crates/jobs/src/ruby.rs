//! Byte-compatible Ruby job enqueueing on `delayed_jobs` (inst-jobs 3.3.2).
//!
//! While the Rust server sits in front of Rails, Ruby workers (`script/delayed_job`,
//! `Delayed::Worker`, `Delayed::Testing.drain`) continue claiming `canvas_queue`.
//! This module serializes `Delayed::PerformableMethod`, `Progress::Work`,
//! `SisBatch::Work`, `MessageDispatcher`, `Delayed::Batch::PerformableBatch`,
//! migration workers, and generic Ruby struct/object job classes into Psych 5.3
//! YAML via [`canvas_core::yaml`] and inserts the exact `delayed_jobs` row
//! Rails writes.

use std::collections::BTreeMap;

pub use canvas_core::yaml::{self, RubyValue};
use chrono::{Datelike, NaiveDateTime, TimeDelta, Timelike};
use sqlx::{Acquire, PgConnection, Postgres, QueryBuilder};

use crate::progress::Progress;
use crate::queue::{EnqueueError, Enqueued, OnConflict, Strand, priority};

/// Rails's default queue (`Delayed::Settings.queue`).
pub const CANVAS_QUEUE: &str = "canvas_queue";

/// Canvas's `Delayed::Settings.stranded_run_at_grace_period = 1.year`
/// (`config/initializers/delayed_job.rb:90`).
pub const STRANDED_RUN_AT_GRACE: TimeDelta = TimeDelta::seconds(31_556_952);

/// Convert `canvas_db::default_shard_id(pool)` (`0` when no `switchman_shards`
/// default row exists -> `Switchman::DefaultShard`) into `delayed_jobs.shard_id`
/// (`None` -> SQL `NULL`, matching `SwitchmanInstJobs`'s `current_shard=`).
pub fn shard_id_from_default(default_shard_id: i64) -> Option<i64> {
    if default_shard_id == 0 { None } else { Some(default_shard_id) }
}

/// Convert a UTC `NaiveDateTime` into a Psych `Time` value.
pub fn naive_utc_to_yaml_time(dt: NaiveDateTime) -> yaml::Time {
    yaml::Time {
        year: dt.year(),
        month: dt.month() as u8,
        day: dt.day() as u8,
        hour: dt.hour() as u8,
        min: dt.minute() as u8,
        sec: dt.second() as u8,
        nsec: dt.nanosecond(),
        utc: true,
        utc_offset: 0,
    }
}

/// Convert a UTC `NaiveDateTime` into an `ActiveSupport::TimeWithZone` value
/// (`Etc/UTC`), matching Psych's serialization of `Time.zone.now`.
pub fn naive_utc_to_time_with_zone(dt: NaiveDateTime) -> RubyValue {
    let t = naive_utc_to_yaml_time(dt);
    RubyValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (RubyValue::Str("utc".into()), RubyValue::Time(t)),
            (
                RubyValue::Str("zone".into()),
                RubyValue::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str("Etc/UTC".into()))],
                },
            ),
            (RubyValue::Str("time".into()), RubyValue::Time(t)),
        ],
    }
}

/// Build a Ruby `Set` (`!ruby/object:Set` with `hash: { elem => true }`).
pub fn ruby_set(elements: Vec<RubyValue>) -> RubyValue {
    RubyValue::Object {
        class: "Set".into(),
        ivars: vec![(
            RubyValue::Str("hash".into()),
            RubyValue::Hash(elements.into_iter().map(|e| (e, RubyValue::Bool(true))).collect()),
        )],
    }
}

/// Receiver of a `Delayed::PerformableMethod` call.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// ActiveRecord model instance: `!ruby/ActiveRecord:<class> <id>`, tag `"<class>#<method>"`.
    ActiveRecord { class: String, id: i64 },
    /// ActiveRecord model with a string primary key: `!ruby/ActiveRecord:<class> <key>`.
    ActiveRecordKey { class: String, key: String },
    /// Ruby Class: `!ruby/class '<name>'`, tag `"<name>.<method>"`.
    Class(String),
    /// Ruby Module: `!ruby/module '<name>'`, tag `"<name>.<method>"`.
    Module(String),
    /// Plain Ruby object: `!ruby/object:<class>` with ivars, tag `"<class>#<method>"`.
    Object {
        class: String,
        ivars: Vec<(RubyValue, RubyValue)>,
    },
}

impl Target {
    pub fn to_ruby_value(&self) -> RubyValue {
        match self {
            Target::ActiveRecord { class, id } => RubyValue::ActiveRecord {
                class: class.clone(),
                id: *id,
            },
            Target::ActiveRecordKey { class, key } => RubyValue::ActiveRecordKey {
                class: class.clone(),
                key: key.clone(),
            },
            Target::Class(name) => RubyValue::Class(name.clone()),
            Target::Module(name) => RubyValue::Module(name.clone()),
            Target::Object { class, ivars } => RubyValue::Object {
                class: class.clone(),
                ivars: ivars.clone(),
            },
        }
    }

    pub fn tag_for(&self, method: &str) -> String {
        match self {
            Target::Class(name) | Target::Module(name) => format!("{name}.{method}"),
            Target::ActiveRecord { class, .. }
            | Target::ActiveRecordKey { class, .. }
            | Target::Object { class, .. } => {
                format!("{class}#{method}")
            }
        }
    }
}

/// Visibility flags `Delayed::PerformableMethod` records from its `sender:` arg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sender {
    /// `sender: nil` (production `delay`, `Delayed::PerformableMethod.new`,
    /// `Progress::Work.new`, `SisBatch::Work.new`): `sender_is_object: true`,
    /// `sender_is_class: false`. Calls via `__send__` (permits private methods).
    #[default]
    Bypass,
    /// `sender.equal?(object)` (self-call in local/test env): both `true`.
    SelfObject,
    /// External caller in local/test env: both `false` (`public_send`).
    Other,
    /// Another instance of the same class: `sender_is_object: false`, `sender_is_class: true`.
    SameClass,
}

impl Sender {
    fn flags(self) -> (bool, bool) {
        match self {
            Sender::Bypass => (true, false),
            Sender::SelfObject => (true, true),
            Sender::Other => (false, false),
            Sender::SameClass => (false, true),
        }
    }
}

/// `Delayed::PerformableMethod` payload.
#[derive(Debug, Clone, PartialEq)]
pub struct PerformableMethod {
    pub object: Target,
    pub method: String,
    pub args: Vec<RubyValue>,
    pub kwargs: Vec<(String, RubyValue)>,
    pub fail_cb: Option<String>,
    pub permanent_fail_cb: Option<String>,
    pub sender: Sender,
}

impl PerformableMethod {
    pub fn on_record(class: impl Into<String>, id: i64, method: impl Into<String>) -> Self {
        Self::new(Target::ActiveRecord { class: class.into(), id }, method)
    }

    pub fn on_class(class: impl Into<String>, method: impl Into<String>) -> Self {
        Self::new(Target::Class(class.into()), method)
    }

    pub fn on_module(module: impl Into<String>, method: impl Into<String>) -> Self {
        Self::new(Target::Module(module.into()), method)
    }

    pub fn on_object(
        class: impl Into<String>,
        ivars: Vec<(RubyValue, RubyValue)>,
        method: impl Into<String>,
    ) -> Self {
        Self::new(Target::Object { class: class.into(), ivars }, method)
    }

    pub fn new(object: Target, method: impl Into<String>) -> Self {
        Self {
            object,
            method: method.into(),
            args: Vec::new(),
            kwargs: Vec::new(),
            fail_cb: None,
            permanent_fail_cb: None,
            sender: Sender::Bypass,
        }
    }

    pub fn arg(mut self, val: RubyValue) -> Self {
        self.args.push(val);
        self
    }

    pub fn args(mut self, vals: Vec<RubyValue>) -> Self {
        self.args = vals;
        self
    }

    pub fn kwarg(mut self, key: impl Into<String>, val: RubyValue) -> Self {
        self.kwargs.push((key.into(), val));
        self
    }

    pub fn kwargs(mut self, pairs: Vec<(String, RubyValue)>) -> Self {
        self.kwargs = pairs;
        self
    }

    pub fn fail_cb(mut self, cb: impl Into<String>) -> Self {
        self.fail_cb = Some(cb.into());
        self
    }

    pub fn permanent_fail_cb(mut self, cb: impl Into<String>) -> Self {
        self.permanent_fail_cb = Some(cb.into());
        self
    }

    pub fn sender(mut self, sender: Sender) -> Self {
        self.sender = sender;
        self
    }

    pub fn tag(&self) -> String {
        self.object.tag_for(&self.method)
    }

    fn to_ruby_value_as(
        &self,
        struct_class: &str,
        extra_fields: Vec<(RubyValue, RubyValue)>,
    ) -> RubyValue {
        let (sender_is_object, sender_is_class) = self.sender.flags();
        let kwargs = self
            .kwargs
            .iter()
            .map(|(k, v)| (RubyValue::Symbol(k.clone()), v.clone()))
            .collect();
        let mut fields = vec![
            (RubyValue::Str("object".into()), self.object.to_ruby_value()),
            (RubyValue::Str("method".into()), RubyValue::Symbol(self.method.clone())),
            (RubyValue::Str("args".into()), RubyValue::Array(self.args.clone())),
            (RubyValue::Str("kwargs".into()), RubyValue::Hash(kwargs)),
            (
                RubyValue::Str("fail_cb".into()),
                self.fail_cb.clone().map(RubyValue::Symbol).unwrap_or(RubyValue::Nil),
            ),
            (
                RubyValue::Str("permanent_fail_cb".into()),
                self.permanent_fail_cb.clone().map(RubyValue::Symbol).unwrap_or(RubyValue::Nil),
            ),
            (RubyValue::Str("sender".into()), RubyValue::Nil),
            (RubyValue::Str("sender_is_object".into()), RubyValue::Bool(sender_is_object)),
            (RubyValue::Str("sender_is_class".into()), RubyValue::Bool(sender_is_class)),
        ];
        fields.extend(extra_fields);
        RubyValue::Struct {
            class: struct_class.into(),
            fields,
        }
    }
}

/// One enqueued item inside a `Delayed::Batch::PerformableBatch`.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchItem {
    pub job: RubyJob,
    pub opts: RubyOptions,
}

/// Any Ruby job payload written to `delayed_jobs.handler`.
#[derive(Debug, Clone, PartialEq)]
pub enum RubyJob {
    /// Standard `Delayed::PerformableMethod` (`obj.delay...`, `delay_if_production`,
    /// `send_later`, `handle_asynchronously`).
    PerformableMethod(PerformableMethod),
    /// `Progress::Work < Delayed::PerformableMethod` (`progress.process_job`).
    ProgressWork {
        progress_id: i64,
        method: PerformableMethod,
    },
    /// `SisBatch::Work < Delayed::PerformableMethod` (`SisBatch.queue_job_for_account`).
    SisBatchWork(PerformableMethod),
    /// `MessageDispatcher < Delayed::PerformableMethod` (`MessageDispatcher.batch_dispatch`).
    MessageDispatcher(PerformableMethod),
    /// `MessageDispatcher::DeliverWorker = Struct.new(:message)` (`MessageDispatcher.dispatch`).
    MessageDeliverWorker { message_id: i64 },
    /// Content migration workers (`CourseCopyWorker`, `ZipFileWorker`, `CCWorker`, `QtiWorker`),
    /// all `Struct.new(:migration_id)`.
    MigrationWorker { class: String, migration_id: i64 },
    /// Generic Ruby `Struct` job class responding to `#perform`.
    Struct {
        class: String,
        fields: Vec<(String, RubyValue)>,
        tag: Option<String>,
    },
    /// Generic Ruby class responding to `#perform` (serialized as `!ruby/object:<class>`).
    Object {
        class: String,
        ivars: Vec<(String, RubyValue)>,
        tag: Option<String>,
    },
    /// `Delayed::Batch::PerformableBatch` (`Delayed::Batch.serial_batch`).
    SerialBatch(Vec<BatchItem>),
}

impl RubyJob {
    /// `delayed_jobs.tag` (`payload_object.respond_to?(:tag) ? payload_object.tag : "#{class}#perform"`).
    pub fn tag(&self) -> String {
        match self {
            RubyJob::PerformableMethod(pm)
            | RubyJob::ProgressWork { method: pm, .. }
            | RubyJob::SisBatchWork(pm)
            | RubyJob::MessageDispatcher(pm) => pm.tag(),
            RubyJob::MessageDeliverWorker { .. } => "MessageDispatcher::DeliverWorker#perform".into(),
            RubyJob::MigrationWorker { class, .. } => format!("{class}#perform"),
            RubyJob::Struct { class, tag, .. } | RubyJob::Object { class, tag, .. } => {
                tag.clone().unwrap_or_else(|| format!("{class}#perform"))
            }
            RubyJob::SerialBatch(_) => "Delayed::Batch.serial".into(),
        }
    }

    /// Build the Psych [`RubyValue`] tree for this job.
    pub fn to_ruby_value(&self) -> RubyValue {
        match self {
            RubyJob::PerformableMethod(pm) => {
                pm.to_ruby_value_as("Delayed::PerformableMethod", Vec::new())
            }
            RubyJob::ProgressWork { progress_id, method } => method.to_ruby_value_as(
                "Progress::Work",
                vec![(
                    RubyValue::Str("progress".into()),
                    RubyValue::ActiveRecord {
                        class: "Progress".into(),
                        id: *progress_id,
                    },
                )],
            ),
            RubyJob::SisBatchWork(pm) => pm.to_ruby_value_as("SisBatch::Work", Vec::new()),
            RubyJob::MessageDispatcher(pm) => pm.to_ruby_value_as("MessageDispatcher", Vec::new()),
            RubyJob::MessageDeliverWorker { message_id } => RubyValue::Struct {
                class: "MessageDispatcher::DeliverWorker".into(),
                fields: vec![(
                    RubyValue::Str("message".into()),
                    RubyValue::ActiveRecord {
                        class: "Message".into(),
                        id: *message_id,
                    },
                )],
            },
            RubyJob::MigrationWorker { class, migration_id } => RubyValue::Struct {
                class: class.clone(),
                fields: vec![(RubyValue::Str("migration_id".into()), RubyValue::Int(*migration_id))],
            },
            RubyJob::Struct { class, fields, .. } => RubyValue::Struct {
                class: class.clone(),
                fields: fields
                    .iter()
                    .map(|(k, v)| (RubyValue::Str(k.clone()), v.clone()))
                    .collect(),
            },
            RubyJob::Object { class, ivars, .. } => RubyValue::Object {
                class: class.clone(),
                ivars: ivars
                    .iter()
                    .map(|(k, v)| (RubyValue::Str(k.clone()), v.clone()))
                    .collect(),
            },
            RubyJob::SerialBatch(items) => serial_batch_ruby_value(items),
        }
    }

    /// Psych 5.3 YAML string stored in `delayed_jobs.handler`.
    pub fn handler(&self) -> String {
        yaml::encode_ruby(&self.to_ruby_value())
    }
}

fn serial_batch_ruby_value(items: &[BatchItem]) -> RubyValue {
    // Psych anchors repeated references to Switchman::DefaultShard.instance (&1 / *1).
    let default_shard_count = items.iter().filter(|i| i.opts.shard_id.is_none()).count();
    let mut anchored_default_shard = false;
    // Psych preserves class identity (e.g. DelayedMessage.summarize) and
    // the singleton BroadcastPolicy.notifier across calls in a serial batch.
    fn receiver(item: &BatchItem) -> Option<(&str, bool)> {
        let RubyJob::PerformableMethod(method) = &item.job else { return None };
        match &method.object {
            Target::Class(name) => Some((name, true)),
            Target::Object { class, ivars } if class == "Notifier" && ivars.is_empty() => Some((class, false)),
            _ => None,
        }
    }
    let mut references = BTreeMap::new();
    for key in items.iter().filter_map(receiver) {
        *references.entry(key).or_insert(0) += 1;
    }
    let mut anchors = BTreeMap::new();
    let mut next_anchor = if default_shard_count > 1 { 2 } else { 1 };

    let set_entries: Vec<(RubyValue, RubyValue)> = items
        .iter()
        .map(|item| {
            let shard_val = match item.opts.shard_id {
                Some(sid) => RubyValue::ActiveRecord {
                    class: "Switchman::Shard".into(),
                    id: sid,
                },
                None => {
                    let obj = RubyValue::Object {
                        class: "Switchman::DefaultShard".into(),
                        ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str("public".into()))],
                    };
                    if default_shard_count > 1 {
                        if !anchored_default_shard {
                            anchored_default_shard = true;
                            RubyValue::Anchor(1, Box::new(obj))
                        } else {
                            RubyValue::Alias(1)
                        }
                    } else {
                        obj
                    }
                }
            };
            let mut payload = item.job.to_ruby_value();
            if let Some(key) = receiver(item).filter(|key| references[key] > 1) {
                if let RubyValue::Struct { fields, .. } = &mut payload {
                    let object = &mut fields[0].1;
                    *object = if let Some(&anchor) = anchors.get(&key) {
                        RubyValue::Alias(anchor)
                    } else {
                        let anchor = next_anchor;
                        next_anchor += 1;
                        anchors.insert(key, anchor);
                        RubyValue::Anchor(anchor, Box::new(object.clone()))
                    };
                }
            }
            let mut map = vec![
                (RubyValue::Symbol("current_shard".into()), shard_val),
                (RubyValue::Symbol("payload_object".into()), payload),
                (RubyValue::Symbol("priority".into()), RubyValue::Int(i64::from(item.opts.priority))),
            ];
            if let Some(run_at) = item.opts.run_at {
                map.push((
                    RubyValue::Symbol("run_at".into()),
                    RubyValue::Time(naive_utc_to_yaml_time(run_at)),
                ));
            }
            map.push((RubyValue::Symbol("strand".into()), RubyValue::Nil));
            map.push((
                RubyValue::Symbol("max_attempts".into()),
                RubyValue::Int(i64::from(item.opts.max_attempts)),
            ));
            if let Some(src) = &item.opts.source {
                map.push((RubyValue::Symbol("source".into()), RubyValue::Str(src.clone())));
            }
            map.push((
                RubyValue::Symbol("expires_at".into()),
                item.opts
                    .expires_at
                    .map(|t| RubyValue::Time(naive_utc_to_yaml_time(t)))
                    .unwrap_or(RubyValue::Nil),
            ));
            map.push((RubyValue::Symbol("queue".into()), RubyValue::Str(item.opts.queue.clone())));
            map.push((RubyValue::Symbol("singleton".into()), RubyValue::Nil));
            (RubyValue::Hash(map), RubyValue::Bool(true))
        })
        .collect();

    RubyValue::Struct {
        class: "Delayed::Batch::PerformableBatch".into(),
        fields: vec![
            (RubyValue::Str("mode".into()), RubyValue::Symbol("serial".into())),
            (
                RubyValue::Str("items".into()),
                RubyValue::Object {
                    class: "Set".into(),
                    ivars: vec![(RubyValue::Str("hash".into()), RubyValue::Hash(set_entries))],
                },
            ),
        ],
    }
}

/// `Delayed::Job.enqueue` options for a Ruby job on `canvas_queue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RubyOptions {
    pub priority: i32,
    pub run_at: Option<NaiveDateTime>,
    pub expires_at: Option<NaiveDateTime>,
    pub strand: Strand,
    pub singleton: Option<String>,
    /// `on_conflict:` when `singleton` is set (defaults to `UseEarliest`).
    /// Providing `Some(_)` without a `singleton` returns `EnqueueError::Invalid`.
    pub on_conflict: Option<OnConflict>,
    /// Canvas sets `Delayed::Settings.max_attempts = 1`.
    pub max_attempts: i32,
    /// Defaults to [`CANVAS_QUEUE`] (`"canvas_queue"`).
    pub queue: String,
    /// `None` for `Switchman::DefaultShard` (`NULL` in `delayed_jobs.shard_id`);
    /// `Some(id)` for a `switchman_shards` row.
    pub shard_id: Option<i64>,
    pub source: Option<String>,
}

impl Default for RubyOptions {
    fn default() -> Self {
        Self {
            priority: priority::NORMAL,
            run_at: None,
            expires_at: None,
            strand: Strand::None,
            singleton: None,
            on_conflict: None,
            max_attempts: 1,
            queue: CANVAS_QUEUE.into(),
            shard_id: None,
            source: None,
        }
    }
}

/// `Delayed::Job.enqueue(job, **opts)` for a Ruby job, inside the caller's
/// transaction (or its own when `conn` has none).
pub async fn enqueue(
    conn: &mut PgConnection,
    job: &RubyJob,
    opts: &RubyOptions,
    now: NaiveDateTime,
) -> Result<Enqueued, EnqueueError> {
    enqueue_at(conn, job, opts, opts.run_at.unwrap_or(now).into(), now).await
}

/// Schedule an explicit run time over the full PostgreSQL timestamp range.
pub async fn enqueue_at(
    conn: &mut PgConnection,
    job: &RubyJob,
    opts: &RubyOptions,
    run_at: canvas_db::civil_date::WideTime,
    now: NaiveDateTime,
) -> Result<Enqueued, EnqueueError> {
    if opts.queue.is_empty() {
        return Err(EnqueueError::Invalid("queue name can't be blank"));
    }
    if opts.singleton.is_none() && opts.on_conflict.is_some() {
        return Err(EnqueueError::Invalid("on_conflict can only be provided with singleton"));
    }
    let stranded = opts.strand != Strand::None;
    if stranded && run_at > (now + STRANDED_RUN_AT_GRACE).into() {
        return Err(EnqueueError::Invalid("Do not use run_at with strand"));
    }

    let mut tx = conn.begin().await?;
    let (strand, max_concurrent) = match &opts.strand {
        Strand::None => (None, None),
        Strand::One(s) => (Some(s.clone()), None),
        Strand::N(name, ext) => {
            let full = match ext {
                Some(ext) => format!("{name}/{ext}"),
                None => name.clone(),
            };
            let mut n = None;
            if ext.is_some() {
                n = num_strands(&mut tx, &full).await?;
            }
            if n.is_none() {
                n = num_strands(&mut tx, name).await?;
            }
            (Some(full), Some(n.unwrap_or(1)))
        }
    };
    if let Some(s) = &strand {
        sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
            .bind(s)
            .execute(&mut *tx)
            .await?;
    }

    let handler = job.handler();
    let tag = job.tag();
    let mut q = QueryBuilder::<Postgres>::new(
        "INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, \
         max_attempts, strand, shard_id, source, expires_at, singleton",
    );
    if max_concurrent.is_some() {
        q.push(", max_concurrent");
    }
    q.push(") VALUES (");
    let mut v = q.separated(", ");
    v.push_bind(opts.priority)
        .push_bind(handler)
        .push_bind(&opts.queue)
        .push_bind(run_at)
        .push_bind(now)
        .push_bind(now)
        .push_bind(tag)
        .push_bind(opts.max_attempts)
        .push_bind(strand)
        .push_bind(opts.shard_id)
        .push_bind(&opts.source)
        .push_bind(opts.expires_at)
        .push_bind(&opts.singleton);
    if let Some(n) = max_concurrent {
        v.push_bind(n);
    }
    q.push(")");
    if opts.singleton.is_some() {
        q.push(" ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL DO ");
        q.push(match opts.on_conflict.unwrap_or_default() {
            OnConflict::Patient => "NOTHING",
            OnConflict::Overwrite => "UPDATE SET run_at=EXCLUDED.run_at, handler=EXCLUDED.handler",
            OnConflict::UseEarliest => {
                "UPDATE SET run_at=EXCLUDED.run_at WHERE EXCLUDED.run_at<delayed_jobs.run_at"
            }
        });
    }
    q.push(" RETURNING id, (xmax = 0) AS inserted");
    let row: Option<(i64, bool)> = q.build_query_as().fetch_optional(&mut *tx).await?;
    tx.commit().await?;
    Ok(match row {
        Some((id, true)) => Enqueued::Inserted(id),
        Some((id, false)) => Enqueued::Updated(id),
        None => Enqueued::Dropped,
    })
}

/// `Delayed::Batch.serial_batch(priority:)`: batches unstranded, non-singleton,
/// immediate items by `(queue, priority)` (or just `queue` when `batch_priority`
/// is set). Single-item groups enqueue directly; multi-item groups enqueue one
/// `Delayed::Batch::PerformableBatch`. Stranded/singleton/delayed items enqueue
/// individually right away, matching `Delayed::Backend::Base#enqueue`.
pub async fn enqueue_serial_batch(
    conn: &mut PgConnection,
    items: Vec<BatchItem>,
    batch_priority: Option<i32>,
    now: NaiveDateTime,
    shard_id: Option<i64>,
) -> Result<Vec<Enqueued>, EnqueueError> {
    let mut results = Vec::new();
    let mut groups: BTreeMap<(String, Option<i32>), Vec<BatchItem>> = BTreeMap::new();

    for item in items {
        let can_batch = item.opts.singleton.is_none()
            && item.opts.strand == Strand::None
            && item.opts.run_at.is_none();
        if !can_batch {
            results.push(enqueue(conn, &item.job, &item.opts, now).await?);
            continue;
        }
        let key = (
            item.opts.queue.clone(),
            if batch_priority.is_some() { None } else { Some(item.opts.priority) },
        );
        groups.entry(key).or_default().push(item);
    }

    for ((queue, group_prio), mut group) in groups {
        if group.is_empty() {
            continue;
        }
        if group.len() == 1 {
            let mut single = group.pop().expect("len == 1");
            if let Some(p) = batch_priority {
                single.opts.priority = p;
            }
            results.push(enqueue(conn, &single.job, &single.opts, now).await?);
        } else {
            let prio = batch_priority.or(group_prio).unwrap_or(priority::NORMAL);
            let batch_opts = RubyOptions {
                priority: prio,
                queue,
                shard_id,
                ..RubyOptions::default()
            };
            let batch_job = RubyJob::SerialBatch(group);
            results.push(enqueue(conn, &batch_job, &batch_opts, now).await?);
        }
    }
    Ok(results)
}

/// `Progress#process_job` for a Ruby job (`Progress::Work`), setting
/// `progresses.delayed_job_id` and canceling orphaned queued progresses on
/// `OnConflict::Overwrite`.
#[allow(clippy::too_many_arguments)]
pub async fn progress_process_job(
    conn: &mut PgConnection,
    progress: &Progress,
    target: Target,
    method: impl Into<String>,
    mut args: Vec<RubyValue>,
    kwargs: Vec<(String, RubyValue)>,
    mut opts: RubyOptions,
    preserve_method_args: bool,
    now: NaiveDateTime,
) -> Result<Enqueued, EnqueueError> {
    if !preserve_method_args {
        args.insert(
            0,
            RubyValue::ActiveRecord {
                class: "Progress".into(),
                id: progress.id,
            },
        );
    }
    let pm = PerformableMethod::new(target, method).args(args).kwargs(kwargs);
    let job = RubyJob::ProgressWork {
        progress_id: progress.id,
        method: pm,
    };
    if opts.queue.is_empty() {
        opts.queue = CANVAS_QUEUE.into();
    }
    let result = enqueue(conn, &job, &opts, now).await?;
    let job_id = result.id().map(|id| id.to_string());
    if job_id != progress.delayed_job_id {
        sqlx::query("UPDATE progresses SET delayed_job_id = $2, updated_at = $3 WHERE id = $1")
            .bind(progress.id)
            .bind(&job_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    if opts.on_conflict == Some(OnConflict::Overwrite) && matches!(result, Enqueued::Updated(_)) {
        sqlx::query(
            "UPDATE progresses SET workflow_state = 'canceled' \
             WHERE delayed_job_id = $1 AND workflow_state = 'queued' AND id <> $2",
        )
        .bind(&job_id)
        .bind(progress.id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(result)
}

/// Default `RubyOptions` matching `Progress#process_job` (`priority: LOW`, `max_attempts: 1`).
pub fn progress_job_options(shard_id: Option<i64>) -> RubyOptions {
    RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        shard_id,
        ..RubyOptions::default()
    }
}

/// `Setting.get("#{strand}_num_strands", nil)&.to_i`.
async fn num_strands(conn: &mut PgConnection, strand: &str) -> Result<Option<i32>, sqlx::Error> {
    let value: Option<Option<String>> =
        sqlx::query_scalar("SELECT value FROM settings WHERE name = $1")
            .bind(format!("{strand}_num_strands"))
            .fetch_optional(conn)
            .await?;
    Ok(value.flatten().map(|v| ruby_to_i(&v)))
}

fn ruby_to_i(s: &str) -> i32 {
    let t = s.trim_start();
    let (sign, digits) = match t.as_bytes().first() {
        Some(b'-') => (-1i64, &t[1..]),
        Some(b'+') => (1, &t[1..]),
        _ => (1, t),
    };
    let n: i64 = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |acc, d| acc.saturating_mul(10).saturating_add(i64::from(d - b'0')));
    (sign * n).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// ============================================================================
// Typed constructors for Canvas Ruby jobs reached by the check suite
// ============================================================================

/// `Course#recompute_student_scores` (`app/models/course.rb:1735`).
pub fn course_recompute_student_scores(
    course_id: i64,
    course_global_id: i64,
    student_ids: Option<Vec<i64>>,
    grading_period_id: Option<i64>,
    update_all_grading_period_scores: bool,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let student_ids_blank = student_ids.as_ref().is_none_or(Vec::is_empty);
    let singleton = if student_ids_blank && grading_period_id.is_none() && update_all_grading_period_scores {
        Some(format!("recompute_student_scores:{course_global_id}"))
    } else if student_ids_blank && let Some(gp_id) = grading_period_id {
        Some(format!("recompute_student_scores:{course_global_id}:{gp_id}"))
    } else {
        None
    };
    let student_arg = match student_ids {
        None => RubyValue::Nil,
        Some(ids) => RubyValue::Array(ids.into_iter().map(RubyValue::Int).collect()),
    };
    let gp_arg = grading_period_id.map(RubyValue::Int).unwrap_or(RubyValue::Nil);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Course", course_id, "recompute_student_scores_without_send_later")
            .arg(student_arg)
            .kwarg("grading_period_id", gp_arg)
            .kwarg(
                "update_all_grading_period_scores",
                RubyValue::Bool(update_all_grading_period_scores),
            ),
    );
    let opts = RubyOptions {
        priority: priority::NORMAL,
        max_attempts: 10,
        singleton,
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `EnrollmentTerm#recompute_course_scores_later` (`app/models/enrollment_term.rb:96`).
pub fn enrollment_term_recompute_scores_for_batch(
    term_id: i64,
    min_course_id: i64,
    max_course_id: i64,
    update_all_grading_period_scores: bool,
    strand_identifier: &str,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("EnrollmentTerm", term_id, "recompute_scores_for_batch")
            .arg(RubyValue::Int(min_course_id))
            .arg(RubyValue::Int(max_course_id))
            .arg(RubyValue::Bool(update_all_grading_period_scores)),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        strand: Strand::N(
            format!("EnrollmentTerm#recompute_scores_for_batch:{strand_identifier}"),
            None,
        ),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `GradingPeriodGroup#recompute_course_scores` after a `weighted` change:
/// production's `handle_asynchronously` queues the method itself, which
/// then calls `recompute_course_scores_later` per term
/// (`app/models/grading_period_group.rb:93`).
pub fn grading_period_group_recompute_course_scores(
    group_id: i64,
    group_global_id: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("GradingPeriodGroup", group_id, "recompute_course_scores")
            .kwarg("synchronous", RubyValue::Bool(true)),
    );
    let opts = RubyOptions {
        singleton: Some(format!("grading_period_group:recompute:GradingPeriodGroup:{group_global_id}")),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `GradingPeriodGroup#cleanup_associations_and_recompute_scores_later`
/// (`app/models/grading_period_group.rb:123`).
pub fn grading_period_group_cleanup_and_recompute(
    group_id: i64,
    root_account_global_id: i64,
    updating_user_id: Option<i64>,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let user_val = updating_user_id
        .map(|id| RubyValue::ActiveRecord { class: "User".into(), id })
        .unwrap_or(RubyValue::Nil);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record(
            "GradingPeriodGroup",
            group_id,
            "cleanup_associations_and_recompute_scores",
        )
        .kwarg("updating_user", user_val),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        strand: Strand::One(format!(
            "GradingPeriodGroup#cleanup_associations_and_recompute_scores:Account{root_account_global_id}"
        )),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `SubmissionLifecycleManager.recompute_course` (`lib/submission_lifecycle_manager.rb:124`).
#[allow(clippy::too_many_arguments)]
pub fn submission_lifecycle_manager_recompute_course(
    course_id: i64,
    course_global_id: i64,
    assignment_ids: Vec<i64>,
    auditable_assignment_ids: Vec<i64>,
    update_grades: bool,
    executing_user_id: Option<i64>,
    original_caller: impl Into<String>,
    create_sub_assignment_submissions: bool,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let mut ivars = vec![
        (
            RubyValue::Str("course".into()),
            RubyValue::ActiveRecord { class: "Course".into(), id: course_id },
        ),
        (
            RubyValue::Str("assignment_ids".into()),
            RubyValue::Array(assignment_ids.into_iter().map(RubyValue::Int).collect()),
        ),
        (
            RubyValue::Str("assignments_auditable_by_id".into()),
            ruby_set(auditable_assignment_ids.into_iter().map(RubyValue::Int).collect()),
        ),
        (RubyValue::Str("user_ids".into()), RubyValue::Array(Vec::new())),
        (RubyValue::Str("update_grades".into()), RubyValue::Bool(update_grades)),
        (RubyValue::Str("original_caller".into()), RubyValue::Str(original_caller.into())),
        (RubyValue::Str("skip_late_policy_applicator".into()), RubyValue::Bool(false)),
        (
            RubyValue::Str("create_sub_assignment_submissions".into()),
            RubyValue::Bool(create_sub_assignment_submissions),
        ),
        (
            RubyValue::Str("run_late_policy_applicator_for_course".into()),
            RubyValue::Bool(false),
        ),
    ];
    if let Some(uid) = executing_user_id {
        ivars.push((RubyValue::Str("executing_user_id".into()), RubyValue::Int(uid)));
    }
    let job = RubyJob::PerformableMethod(PerformableMethod::on_object(
        "SubmissionLifecycleManager",
        ivars,
        "recompute",
    ));
    let ug = if update_grades { 1 } else { 0 };
    let opts = RubyOptions {
        priority: priority::NORMAL,
        max_attempts: 10,
        singleton: Some(format!("cached_due_date:calculator:Course:{course_global_id}:UpdateGrades:{ug}")),
        strand: Strand::One(format!("cached_due_date:calculator:Course:{course_global_id}")),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `ContentZipper.delay(priority: Delayed::LOW_PRIORITY).process_attachment(attachment)`
/// (`app/controllers/eportfolios_controller.rb:240`).
pub fn content_zipper_process_attachment(
    attachment_id: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("ContentZipper", "process_attachment").arg(
            RubyValue::ActiveRecord {
                class: "Attachment".into(),
                id: attachment_id,
            },
        ),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `report.delay.send_to_external` (`app/controllers/errors_controller.rb:175`).
pub fn error_report_send_to_external(
    error_report_id: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
        "ErrorReport",
        error_report_id,
        "send_to_external",
    ));
    let opts = RubyOptions {
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `SisBatch.queue_job_for_account` (`app/models/sis_batch.rb:167`).
pub fn sis_batch_queue_job_for_account(
    account_id: i64,
    account_global_id: i64,
    run_at: Option<NaiveDateTime>,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::SisBatchWork(
        PerformableMethod::on_class("SisBatch", "process_all_for_account").arg(
            RubyValue::ActiveRecord {
                class: "Account".into(),
                id: account_id,
            },
        ),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        singleton: Some(format!("sis_batch:account:{account_global_id}")),
        run_at,
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `GroupCategory#assign_unassigned_members_in_background`
/// (`app/models/group_category.rb:539`).
pub fn group_category_assign_unassigned_members(
    group_category_id: i64,
    by_section: bool,
    updating_user_id: Option<i64>,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let user_val = updating_user_id
        .map(|id| RubyValue::ActiveRecord { class: "User".into(), id })
        .unwrap_or(RubyValue::Nil);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("GroupCategory", group_category_id, "assign_unassigned_members")
            .kwarg("by_section", RubyValue::Bool(by_section))
            .kwarg("updating_user", user_val),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// Group#bulk_add_users_to_group delays a call even when the notification
/// lookup returns nil. The worker resolves recipients at delivery time.
pub fn group_membership_notification(
    membership_id: i64,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    notification_id: Option<i64>,
    shard_id: Option<i64>,
) -> BatchItem {
    let record = |class: &str, id| RubyValue::ActiveRecord { class: class.to_owned(), id };
    let method = PerformableMethod::on_object("Notifier", vec![], "send_notification")
        .sender(Sender::Other)
        .arg(record("GroupMembership", membership_id))
        .arg(RubyValue::Symbol("new_context_group_membership".into()))
        .arg(notification_id.map_or(RubyValue::Nil, |id| record("Notification", id)))
        .arg(RubyValue::Array(vec![record("User", user_id)]))
        .arg(RubyValue::Hash(vec![
            (RubyValue::Symbol("course_id".into()), RubyValue::Int(course_id)),
            (RubyValue::Symbol("root_account_id".into()), RubyValue::Int(root_account_id)),
        ]));
    BatchItem {
        job: RubyJob::PerformableMethod(method),
        opts: RubyOptions { priority: priority::LOW, shard_id, ..RubyOptions::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grading_period_group_recompute_handler_matches_rails() {
        let (job, opts) = grading_period_group_recompute_course_scores(3, 10000000000003, None);
        assert_eq!(job.tag(), "GradingPeriodGroup#recompute_course_scores");
        assert_eq!(opts.singleton.as_deref(), Some("grading_period_group:recompute:GradingPeriodGroup:10000000000003"));
        assert_eq!(opts.priority, priority::NORMAL);
        assert_eq!(opts.max_attempts, 1);
        assert!(job.handler().starts_with(concat!(
            "--- !ruby/struct:Delayed::PerformableMethod\n",
            "object: !ruby/ActiveRecord:GradingPeriodGroup 3\n",
            "method: :recompute_course_scores\n",
            "args: []\n",
            "kwargs:\n",
            "  :synchronous: true\n",
        )));
    }

    #[test]
    fn course_recompute_handler_and_opts_match_rails() {
        let (job, opts) = course_recompute_student_scores(18484, 18484, None, None, true, None);
        assert_eq!(job.tag(), "Course#recompute_student_scores_without_send_later");
        assert_eq!(opts.priority, priority::NORMAL);
        assert_eq!(opts.max_attempts, 10);
        assert_eq!(opts.singleton.as_deref(), Some("recompute_student_scores:18484"));
        assert_eq!(opts.queue, CANVAS_QUEUE);
        assert_eq!(opts.shard_id, None);
        assert_eq!(
            job.handler(),
            concat!(
                "--- !ruby/struct:Delayed::PerformableMethod\n",
                "object: !ruby/ActiveRecord:Course 18484\n",
                "method: :recompute_student_scores_without_send_later\n",
                "args:\n",
                "- \n",
                "kwargs:\n",
                "  :grading_period_id: \n",
                "  :update_all_grading_period_scores: true\n",
                "fail_cb: \n",
                "permanent_fail_cb: \n",
                "sender: \n",
                "sender_is_object: true\n",
                "sender_is_class: false\n",
            )
        );
    }

    #[test]
    fn slm_handler_and_opts_match_rails() {
        let (job, opts) = submission_lifecycle_manager_recompute_course(
            18484,
            18484,
            vec![5970],
            vec![],
            false,
            Some(38106),
            "rust:grading_periods",
            true,
            None,
        );
        assert_eq!(job.tag(), "SubmissionLifecycleManager#recompute");
        assert_eq!(opts.max_attempts, 10);
        assert_eq!(opts.singleton.as_deref(), Some("cached_due_date:calculator:Course:18484:UpdateGrades:0"));
        assert_eq!(opts.strand, Strand::One("cached_due_date:calculator:Course:18484".into()));
        assert_eq!(
            job.handler(),
            concat!(
                "--- !ruby/struct:Delayed::PerformableMethod\n",
                "object: !ruby/object:SubmissionLifecycleManager\n",
                "  course: !ruby/ActiveRecord:Course 18484\n",
                "  assignment_ids:\n",
                "  - 5970\n",
                "  assignments_auditable_by_id: !ruby/object:Set\n",
                "    hash: {}\n",
                "  user_ids: []\n",
                "  update_grades: false\n",
                "  original_caller: rust:grading_periods\n",
                "  skip_late_policy_applicator: false\n",
                "  create_sub_assignment_submissions: true\n",
                "  run_late_policy_applicator_for_course: false\n",
                "  executing_user_id: 38106\n",
                "method: :recompute\n",
                "args: []\n",
                "kwargs: {}\n",
                "fail_cb: \n",
                "permanent_fail_cb: \n",
                "sender: \n",
                "sender_is_object: true\n",
                "sender_is_class: false\n",
            )
        );
    }

    #[test]
    fn progress_work_and_sis_batch_and_deliver_worker_handlers() {
        let pw = RubyJob::ProgressWork {
            progress_id: 1465,
            method: PerformableMethod::on_class("ContentZipper", "process_attachment")
                .arg(RubyValue::ActiveRecord { class: "Progress".into(), id: 1465 })
                .arg(RubyValue::ActiveRecord { class: "User".into(), id: 38105 }),
        };
        assert_eq!(pw.tag(), "ContentZipper.process_attachment");
        assert_eq!(
            pw.handler(),
            concat!(
                "--- !ruby/struct:Progress::Work\n",
                "object: !ruby/class 'ContentZipper'\n",
                "method: :process_attachment\n",
                "args:\n",
                "- !ruby/ActiveRecord:Progress 1465\n",
                "- !ruby/ActiveRecord:User 38105\n",
                "kwargs: {}\n",
                "fail_cb: \n",
                "permanent_fail_cb: \n",
                "sender: \n",
                "sender_is_object: true\n",
                "sender_is_class: false\n",
                "progress: !ruby/ActiveRecord:Progress 1465\n",
            )
        );

        let dw = RubyJob::MessageDeliverWorker { message_id: 999 };
        assert_eq!(dw.tag(), "MessageDispatcher::DeliverWorker#perform");
        assert_eq!(
            dw.handler(),
            "--- !ruby/struct:MessageDispatcher::DeliverWorker\nmessage: !ruby/ActiveRecord:Message 999\n"
        );

        let ccw = RubyJob::MigrationWorker {
            class: "Canvas::Migration::Worker::CourseCopyWorker".into(),
            migration_id: 630,
        };
        assert_eq!(ccw.tag(), "Canvas::Migration::Worker::CourseCopyWorker#perform");
        assert_eq!(
            ccw.handler(),
            "--- !ruby/struct:Canvas::Migration::Worker::CourseCopyWorker\nmigration_id: 630\n"
        );
    }

    #[test]
    fn serial_batch_shares_the_broadcast_policy_notifier() {
        let items = vec![
            group_membership_notification(14, 3, 1, 1, None, None),
            group_membership_notification(15, 4, 1, 1, None, None),
        ];
        let handler = RubyJob::SerialBatch(items).handler();
        assert!(handler.contains("object: &2 !ruby/object:Notifier {}"));
        assert!(handler.contains("object: *2"));
        assert!(handler.contains("!ruby/ActiveRecord:GroupMembership 15"));
    }

    #[test]
    fn serial_batch_handler_matches_rails_anchors_and_order() {
        let batch = RubyJob::SerialBatch(vec![
            BatchItem {
                job: RubyJob::PerformableMethod(
                    PerformableMethod::on_record(
                        "Course",
                        18486,
                        "recompute_student_scores_without_send_later",
                    )
                    .arg(RubyValue::Nil)
                    .kwarg("grading_period_id", RubyValue::Nil)
                    .kwarg("update_all_grading_period_scores", RubyValue::Bool(true))
                    .sender(Sender::Other),
                ),
                opts: RubyOptions::default(),
            },
            BatchItem {
                job: RubyJob::PerformableMethod(
                    PerformableMethod::on_record("EnrollmentTerm", 22249, "recompute_scores_for_batch")
                        .arg(RubyValue::Int(18486))
                        .arg(RubyValue::Int(18486))
                        .arg(RubyValue::Bool(true))
                        .sender(Sender::SelfObject),
                ),
                opts: RubyOptions::default(),
            },
        ]);
        assert_eq!(batch.tag(), "Delayed::Batch.serial");
        assert_eq!(
            batch.handler(),
            concat!(
                "--- !ruby/struct:Delayed::Batch::PerformableBatch\n",
                "mode: :serial\n",
                "items: !ruby/object:Set\n",
                "  hash:\n",
                "    ? :current_shard: &1 !ruby/object:Switchman::DefaultShard\n",
                "        name: public\n",
                "      :payload_object: !ruby/struct:Delayed::PerformableMethod\n",
                "        object: !ruby/ActiveRecord:Course 18486\n",
                "        method: :recompute_student_scores_without_send_later\n",
                "        args:\n",
                "        - \n",
                "        kwargs:\n",
                "          :grading_period_id: \n",
                "          :update_all_grading_period_scores: true\n",
                "        fail_cb: \n",
                "        permanent_fail_cb: \n",
                "        sender: \n",
                "        sender_is_object: false\n",
                "        sender_is_class: false\n",
                "      :priority: 10\n",
                "      :strand: \n",
                "      :max_attempts: 1\n",
                "      :expires_at: \n",
                "      :queue: canvas_queue\n",
                "      :singleton: \n",
                "    : true\n",
                "    ? :current_shard: *1\n",
                "      :payload_object: !ruby/struct:Delayed::PerformableMethod\n",
                "        object: !ruby/ActiveRecord:EnrollmentTerm 22249\n",
                "        method: :recompute_scores_for_batch\n",
                "        args:\n",
                "        - 18486\n",
                "        - 18486\n",
                "        - true\n",
                "        kwargs: {}\n",
                "        fail_cb: \n",
                "        permanent_fail_cb: \n",
                "        sender: \n",
                "        sender_is_object: true\n",
                "        sender_is_class: true\n",
                "      :priority: 10\n",
                "      :strand: \n",
                "      :max_attempts: 1\n",
                "      :expires_at: \n",
                "      :queue: canvas_queue\n",
                "      :singleton: \n",
                "    : true\n",
            )
        );
    }
}

/// `DeveloperKey#manage_external_tools` for one non-Site-Admin account:
/// `delay(**tool_management_enqueue_args).manage_external_tools_on_shard(method, account, start_time)`
/// (`app/models/developer_key.rb:544`). `owner_global_id` is the key's
/// account's global id, `None` for a Site Admin key.
pub fn developer_key_manage_external_tools(
    developer_key_id: i64,
    owner_global_id: Option<i64>,
    method: &str,
    account_id: i64,
    start_time: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("DeveloperKey", developer_key_id, "manage_external_tools_on_shard")
            .args(vec![
                RubyValue::Symbol(method.into()),
                RubyValue::ActiveRecord { class: "Account".into(), id: account_id },
                RubyValue::Int(start_time),
            ])
            .sender(Sender::SelfObject),
    );
    let ext = owner_global_id.map_or_else(|| "site_admin".to_string(), |id| id.to_string());
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 4,
        strand: Strand::N("developer_key_tool_management".into(), Some(ext)),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `DeveloperKey#manage_external_tools` when `affected_account` is blank or
/// Site Admin: `delay(**enqueue_args).manage_external_tools_multi_shard(...)`.
pub fn developer_key_manage_external_tools_multi_shard(
    developer_key_id: i64,
    owner_global_id: Option<i64>,
    method: &str,
    affected_account_id: Option<i64>,
    start_time: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let ext = owner_global_id.map_or_else(|| "site_admin".to_string(), |id| id.to_string());
    let enqueue_args = RubyValue::Hash(vec![
        (
            RubyValue::Symbol("n_strand".into()),
            RubyValue::Array(vec![
                RubyValue::Str("developer_key_tool_management".into()),
                match owner_global_id {
                    Some(id) => RubyValue::Int(id),
                    None => RubyValue::Str("site_admin".into()),
                },
            ]),
        ),
        (RubyValue::Symbol("priority".into()), RubyValue::Int(priority::LOW as i64)),
        (RubyValue::Symbol("max_attempts".into()), RubyValue::Int(4)),
    ]);
    let affected = affected_account_id
        .map(|id| RubyValue::ActiveRecord { class: "Account".into(), id })
        .unwrap_or(RubyValue::Nil);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("DeveloperKey", developer_key_id, "manage_external_tools_multi_shard")
            .args(vec![
                enqueue_args,
                RubyValue::Symbol(method.into()),
                affected,
                RubyValue::Int(start_time),
            ])
            .sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 4,
        strand: Strand::N("developer_key_tool_management".into(), Some(ext)),
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}

/// `handle_asynchronously :update_unified_tool_id, priority: Delayed::LOW_PRIORITY`
/// on `Lti::ToolConfiguration` and `ContextExternalTool`.
pub fn update_unified_tool_id(
    class: &str,
    record_id: i64,
    shard_id: Option<i64>,
) -> (RubyJob, RubyOptions) {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record(class, record_id, "update_unified_tool_id")
            .kwarg("synchronous", RubyValue::Bool(true))
            .sender(Sender::SelfObject),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        shard_id,
        ..RubyOptions::default()
    };
    (job, opts)
}
