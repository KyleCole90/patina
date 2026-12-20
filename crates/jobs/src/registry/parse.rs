use super::Call;
use crate::ruby::{RubyValue as R, yaml};
use crate::worker::JobError;

pub(super) fn text(value: &R) -> Option<&str> {
    match value {
        R::Str(s) | R::Symbol(s) => Some(s),
        _ => None,
    }
}

pub(super) fn field<'a>(value: &'a R, key: &str) -> Option<&'a R> {
    let pairs = match value {
        R::Struct { fields, .. }
        | R::Object { ivars: fields, .. }
        | R::Hash(fields)
        | R::HashWithIndifferentAccess(fields) => fields,
        _ => return None,
    };
    pairs.iter().rev().find(|(k, _)| text(k) == Some(key)).map(|(_, v)| v)
}

impl Call {
    pub fn parse(job_id: i64, shard_id: Option<i64>, tag: &str, handler: &str) -> Result<Self, JobError> {
        let invalid = || JobError::new(format!("Invalid delayed job payload for {tag}"));
        let payload = yaml::decode_job(handler).map_err(|e| JobError::new(e.ruby_message()))?;
        let class = match &payload {
            R::Struct { class, .. } | R::Object { class, .. } => class.as_str(),
            _ => return Err(invalid()),
        };
        let (receiver, method, args) = match class {
            "Delayed::PerformableMethod" | "Progress::Work" | "SisBatch::Work" | "MessageDispatcher" => {
                let receiver = field(&payload, "object").ok_or_else(invalid)?;
                let method = field(&payload, "method").and_then(text).ok_or_else(invalid)?;
                let expected = match receiver {
                    R::Module(name) | R::Class(name) => format!("{name}.{method}"),
                    R::ActiveRecord { class, .. }
                    | R::ActiveRecordKey { class, .. }
                    | R::Object { class, .. }
                    | R::Struct { class, .. } => format!("{class}#{method}"),
                    _ => return Err(invalid()),
                };
                if expected != tag {
                    return Err(invalid());
                }
                let Some(R::Array(args)) = field(&payload, "args") else {
                    return Err(invalid());
                };
                (receiver.clone(), method.to_owned(), args.clone())
            }
            "ActiveJob::QueueAdapters::DelayedJobAdapter::JobWrapper" => {
                let data = field(&payload, "job_data").ok_or_else(invalid)?;
                let name = field(data, "job_class").and_then(text).ok_or_else(invalid)?;
                if tag != name && tag != format!("{name}#perform") && tag != format!("{class}#perform") {
                    return Err(invalid());
                }
                let Some(R::Array(args)) = field(data, "arguments") else {
                    return Err(invalid());
                };
                (payload.clone(), "perform".into(), args.clone())
            }
            _ => (payload.clone(), "perform".into(), vec![]),
        };
        Ok(Self {
            job_id,
            shard_id,
            tag: tag.into(),
            payload,
            method,
            args,
            receiver,
        })
    }

    pub fn keyword(&self, name: &str) -> Option<&R> {
        field(field(&self.payload, "kwargs")?, name)
    }

    pub fn field(&self, name: &str) -> Option<&R> {
        field(&self.payload, name)
    }

    /// Jobs whose Rails body runs on its record's shard: inst-jobs loads the
    /// record by global id and the method activates its shard
    /// (`ContentExport#export`: `shard.activate`; `CourseCopyWorker`:
    /// `cm.shard.activate`). Rewrites that id to the record's local id and
    /// returns the shard to run on, when it names another shard.
    pub fn retarget_to_record_shard(&mut self) -> Option<i64> {
        let id = match self.tag.as_str() {
            "ContentExport#export"
            | "MasterCourses::MasterMigration#perform_exports"
            | "MasterCourses::MasterTemplate#destroy_subscriptions" => match &mut self.receiver {
                R::ActiveRecord { id, .. } => id,
                _ => return None,
            },
            "Canvas::Migration::Worker::CourseCopyWorker#perform" => {
                let R::Struct { fields, .. } = &mut self.payload else { return None };
                match fields.iter_mut().rev().find(|(k, _)| text(k) == Some("migration_id")) {
                    Some((_, R::Int(id))) => id,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let global = canvas_core::id::GlobalId(*id);
        let shard = global.shard();
        if shard == 0 {
            return None;
        }
        *id = global.local();
        Some(shard)
    }
}
