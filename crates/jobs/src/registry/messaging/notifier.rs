//! Group#bulk_add_users_to_group queues Notifier with a membership, its
//! notification (possibly nil), user list and optional broadcast data.
use super::{
    Call, Env, JobError, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender, ruby,
};

fn notification(call: &Call, local: bool) -> Result<RubyJob, JobError> {
    let [record, _, message, recipients, data @ ..] = call.args.as_slice() else {
        return Err(JobError::new("invalid notification arguments"));
    };
    let recipients = match recipients {
        R::Nil => &[][..],
        R::Array(list) => list.as_slice(),
        _ => return Err(JobError::new("invalid notification recipients")),
    };
    let mut keys = vec![];
    for value in recipients {
        match value {
            R::Nil => continue,
            R::Str(_) => keys.push(value.clone()),
            R::ActiveRecord { class, id } if class == "User" => {
                keys.push(R::Str(format!("user_{id}")))
            }
            R::ActiveRecord { class, id } if class == "CommunicationChannel" => {
                keys.push(R::Str(format!("communication_channel_{id}")))
            }
            _ => return Err(JobError::new("invalid notification recipient")),
        }
    }
    Ok(RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process")
            .args(vec![
                record.clone(),
                message.clone(),
                R::Array(keys),
                data.first().cloned().unwrap_or(R::Nil),
            ])
            .sender(if local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            }),
    ))
}

pub(super) async fn send(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let job = notification(call, env.local)?;
    let opts = RubyOptions {
        priority: 30,
        shard_id: call.shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue group notification: {e:?}")))?;
    Ok(())
}

#[test]
fn membership_without_notification_still_queues_the_recipient_and_data() {
    let job = ruby::group_membership_notification(281640, 281611, 281630, 16628, None, None).job;
    let call = Call::parse(1, None, &job.tag(), &job.handler()).unwrap();
    let queued = notification(&call, true).unwrap();
    assert_eq!(
        queued.handler(),
        concat!(
            "--- !ruby/struct:Delayed::PerformableMethod\n",
            "object: !ruby/class 'DelayedNotification'\n",
            "method: :process\nargs:\n- !ruby/ActiveRecord:GroupMembership 281640\n",
            "- \n- - user_281611\n- :course_id: 281630\n  :root_account_id: 16628\n",
            "kwargs: {}\nfail_cb: \npermanent_fail_cb: \nsender: \n",
            "sender_is_object: true\nsender_is_class: true\n"
        )
    );
}
