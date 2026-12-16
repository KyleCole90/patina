# Compare the blocked, exhausted and unblocked ContentMigration retries.
raise unless Rails.env.test?
Account.site_admin
account = Account.default
user = User.create!(name: "Migration teacher")
now = Time.utc(2026, 4, 2)
deadline = now + 18.hours
previous = Delayed::Job.ids
migrations = []
Timecop.freeze(now - 10.minutes) do
  [2, 6, 1].each_with_index do |attempt, i|
    course = Course.create!(account:, name: "Import #{i}")
    if i < 2
      course.content_migrations.create!(user:, migration_type: "common_cartridge_importer", workflow_state: "importing")
    end
    cm = course.content_migrations.create!(user:, migration_type: "common_cartridge_importer", workflow_state: "queued")
    cm.reset_job_progress
    cm.delay(sender: cm).queue_migration(nil, retry_count: attempt, expires_at: deadline.in_time_zone("Etc/UTC"))
    migrations << cm.id
  end
end
jobs = Delayed::Job.where.not(id: previous).where(tag: "ContentMigration#queue_migration").order(:id).to_a
raise jobs.map(&:tag).inspect unless jobs.size == 3
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
puts "MIGRATIONS #{migrations.to_json}"
Timecop.freeze(now) do
  unblocked = ContentMigration.find(migrations.last)
  original = unblocked.attributes.slice("workflow_state", "started_at", "progress", "updated_at", "migration_settings")
  Delayed::Job.transaction do
    last_id = Delayed::Job.maximum(:id)
    # Conversion enqueues after commit, so run it outside the course rollback.
    jobs.last.invoke_job
    jobs.last.destroy!
    Course.transaction do
      jobs.take(2).each do |job|
        job.invoke_job
        job.destroy!
      end
      ids = migrations.join(",")
      queries = {
        migrations: "SELECT to_jsonb(t)::text FROM public.content_migrations t WHERE id IN (#{ids}) ORDER BY id",
        issues: "SELECT (to_jsonb(t) - 'id')::text FROM public.migration_issues t WHERE content_migration_id IN (#{ids}) ORDER BY id",
        jobs: "SELECT (to_jsonb(t) - 'id')::text FROM public.delayed_jobs t WHERE id > #{last_id} ORDER BY id",
        progress: "SELECT (to_jsonb(t) - 'delayed_job_id')::text FROM public.progresses t WHERE context_type = 'ContentMigration' AND context_id IN (#{ids}) ORDER BY id"
      }
      queries.each do |name, sql|
        connection = name == :jobs ? Delayed::Job.connection : Course.connection
        puts "EXPECT #{name} #{connection.select_values(sql).to_json}"
      end
      linked = Progress.where(context_type: "ContentMigration", context_id: migrations.first).pick(:delayed_job_id)
      raise "missing retry reference" unless linked.to_i == Delayed::Job.where(id: (last_id + 1).., tag: "ContentMigration#queue_migration").minimum(:id)
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
  unblocked.update_columns(original)
end
