# The production worker loop (Delayed::Worker#run): configure_for_job { perform }.
require "timecop"
Timecop.freeze(Time.iso8601("2026-06-15T12:00:00Z")) do
  # Rust's run_jobs drain locks as "spec run_jobs", like Delayed::Testing.drain.
  worker = Delayed::Worker.new
  while (job = Delayed::Job.get_and_lock_next_available("spec run_jobs", Delayed::Settings.queue, 0, Delayed::MAX_PRIORITY))
    worker.send(:configure_for_job, job) { worker.perform(job) }
  end
  puts "RAILS_RAN remaining=#{Delayed::Job.count} failed=#{Delayed::Job::Failed.count} reports=#{ErrorReport.count}"
  Delayed::Job::Failed.order(:id).each { |f| puts "FAILED #{f.tag}: #{f.last_error.to_s.lines.first}" }
end
