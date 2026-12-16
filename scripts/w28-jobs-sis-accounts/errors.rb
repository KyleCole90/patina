# Compare bytes, metadata, batch reference and queue after replay on a private slot.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 6, 1)) do
  batch = SisBatch.create!(account: Account.where("id > 1").first!, workflow_state: "failed", progress: 0)
  SisBatch.add_error({ file: "a,b.csv" }, "student \"quoted\"\nmsg", row: 43, sis_batch: batch)
  SisBatch.add_error(nil, "", sis_batch: batch)
  last = Delayed::Job.maximum(:id) || 0
  batch.delay(max_attempts: 5).write_errors_to_file
  job = Delayed::Job.where("id > ?", last).sole
  puts "JOB=#{[job.id, job.tag, batch.id].to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      job.invoke_job
      job.destroy!
      attachment = Attachment.where(context: batch).sole
      puts "CSV=#{attachment.open.read.to_json}"
      puts "FILE=#{attachment.filename}"
      puts "META=#{ApplicationRecord.connection.select_value("SELECT to_jsonb(a) - 'id' - 'filename' - 'uuid' FROM public.attachments a WHERE id = #{attachment.id}")}"
      raise if batch.reload.errors_attachment_id
      puts "QUEUE=#{Delayed::Job.connection.select_value("SELECT COALESCE(jsonb_agg(j ORDER BY id), '[]') FROM public.delayed_jobs j")}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
