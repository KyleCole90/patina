# Run with rails runner on an isolated test slot, then replay the jobs in Rust.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 6, 1)) do
  account = Account.create!(name: "SIS rollback")
  course = Course.create!(account:, name: "SIS course", workflow_state: "completed")
  child = account.sub_accounts.create!(name: "Subaccount")
  term = account.enrollment_terms.create!(name: "Imported", workflow_state: "deleted")
  user = User.create!(name: "Enrolled", workflow_state: "registered")
  enrollment = course.enroll_user(user, "StudentEnrollment", enrollment_state: "active")
  enrollment.enrollment_state.ensure_current_state
  category = account.group_categories.create!(name: "Students")
  category.update_columns(deleted_at: Time.now.utc)
  batch = account.sis_batches.create!(workflow_state: "imported", data: { import_type: "instructure_csv" })
  [[child, "non-existent", "active", false], [course, "available", "completed", false],
   [enrollment, "deleted", "active", false], [category, "active", "deleted", false],
   [term, "active", "deleted", true]].each do |record, before, after, mode|
    batch.roll_back_data.create!(context: record, previous_workflow_state: before, updated_workflow_state: after,
                                 batch_mode_delete: mode, workflow_state: "active")
  end
  initial = Delayed::Job.maximum(:id) || 0
  batch.restore_states_later(unconclude_only: true)
  batch.restore_states_later(batch_mode: true)
  batch.restore_states_later(undelete_only: true)
  batch.restore_states_later
  jobs = Delayed::Job.where("id > ?", initial).order(:id).to_a
  raise jobs.map(&:tag).inspect unless jobs.size == 4
  puts "JOBS=#{jobs.map { |job| [job.id, job.tag] }.to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      jobs.each do |job|
        Delayed::Worker.define_singleton_method(:current_job) { job }
        job.invoke_job
        job.destroy!
        puts "STATE=#{[batch.reload.workflow_state, batch.job_ids, batch.roll_back_data.restored.order(:id).pluck(:id)].to_json}"
      end
      tables = %w[accounts courses enrollment_terms sis_batches sis_batch_roll_back_data sis_batch_errors
                  enrollments enrollment_states scores users user_account_associations group_categories
                  progresses delayed_jobs failed_jobs messages]
      result = tables.to_h do |table|
        connection = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
        key = table == "enrollment_states" ? "enrollment_id" : "id"
        [table, connection.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY #{key}),'[]') FROM public.#{table} t")]
      end
      puts "RESULT=#{result.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
