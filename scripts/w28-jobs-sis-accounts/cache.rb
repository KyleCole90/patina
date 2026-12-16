# Run on a private slot with the same test environment as oracle.rb.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 6, 1)) do
  account = Account.create!(name: "Cache root")
  child = account.sub_accounts.create!(name: "Cache child")
  user = User.create!(name: "Cache student", workflow_state: "registered")
  course = Course.create!(account: child, name: "Cache course", workflow_state: "available")
  enrollment = course.enroll_user(user, "StudentEnrollment", enrollment_state: "active")
  enrollment.enrollment_state.ensure_current_state
  enrollment.enrollment_state.update_columns(state: "completed", restricted_access: true)
  initial = Delayed::Job.maximum(:id) || 0
  account.clear_k5_cache
  account.delay.clear_downstream_caches(:role_overrides)
  Account.delay.invalidate_inherited_caches(account, [:restrict_student_past_view])
  jobs = Delayed::Job.where("id > ?", initial).order(:id).to_a
  raise jobs.map(&:tag).inspect unless jobs.size == 3
  puts "JOBS=#{jobs.map { |job| [job.id, job.tag] }.to_json}"
  puts "KEYS=#{["{#{User.base_cache_register_key_for(user)}}/k5_user",
                "{#{Account.base_cache_register_key_for(account)}}/role_overrides",
                "{#{Account.base_cache_register_key_for(child)}}/role_overrides",
                Rails.cache.send(:normalize_key, [:restrict_student_past_view, child.global_id].cache_key, {})].to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      tables = %w[accounts users enrollments enrollment_states delayed_jobs failed_jobs messages]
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
