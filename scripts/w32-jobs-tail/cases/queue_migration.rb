require "/gate/case_helper"
# ContentMigration#queue_migration retries: blocked by a running migration
# (re-queued), out of retries (fail_with_error!), and unblocked (queued; the
# worker job it enqueues fails with no file).
gate_case do
  teacher = User.find(W[:teacher]); account = Account.default
  deadline = 18.hours.from_now # a TimeWithZone, as queue_migration defaults it
  [2, 6, 1].each_with_index do |attempt, i|
    course = Course.create!(account:, name: "Import #{i}")
    if i < 2
      course.content_migrations.create!(user: teacher, migration_type: "common_cartridge_importer", workflow_state: "importing",
                                        started_at: 10.minutes.ago)
    end
    cm = course.content_migrations.create!(user: teacher, migration_type: "common_cartridge_importer", workflow_state: "queued")
    cm.reset_job_progress
    cm.delay(sender: cm).queue_migration(nil, retry_count: attempt, expires_at: deadline)
  end
end
