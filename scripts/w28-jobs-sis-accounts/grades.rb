raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
Timecop.freeze(Time.utc(2026, 6, 1)) do
  account = Account.create!(name: "Grade root")
  child = account.sub_accounts.create!(name: "Grade child")
  user = User.create!(name: "Grade student", workflow_state: "registered")
  standard = GradingStandard.create!(context: account, title: "Job scheme", data: [["Pass", 0.6], ["Fail", 0.0]])
  assignments = [account, child].map do |root|
    course = Course.create!(account: root, name: "Grade course", workflow_state: "available")
    course.enroll_user(user, "StudentEnrollment", enrollment_state: "active")
    assignment = course.assignments.create!(title: "Letter", points_possible: 10, grading_type: "letter_grade", submission_types: "online_text_entry", workflow_state: "published")
    submission = assignment.submissions.first!
    submission.update_columns(score: 8.5, grade: "before", published_grade: "before", updated_at: 1.day.ago)
    submission.with_versioning(explicit: true) { submission.save! }
    raise unless submission.versions.exists?
    assignment
  end
  last = Delayed::Job.maximum(:id) || 0
  account.delay.recompute_assignments_using_account_default(standard.id)
  account.delay.regrade_affected_assignments([assignments.last.id], nil)
  jobs = Delayed::Job.where("id > ?", last).order(:id).to_a
  raise unless jobs.size == 2
  puts "JOBS=#{jobs.map { |j| [j.id, j.tag] }.to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      raise unless assignments.map { |a| a.submissions.reload.first.grade } == ["Pass", "B"]
      tables = %w[assignments submissions versions delayed_jobs failed_jobs messages]
      result = tables.to_h do |table|
        connection = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
        [table, connection.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY id),'[]') FROM public.#{table} t")]
      end
      puts "RESULT=#{result.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
  Account.class_eval do
    def delay_if_production(**opts)
      delay(**opts)
    end
  end
  Delayed::Job.transaction do
    Delayed::Job.find(jobs.first.id).invoke_job
    puts "PROD=#{Delayed::Job.connection.select_value("SELECT jsonb_agg(to_jsonb(t) - 'id' ORDER BY id) FROM public.delayed_jobs t WHERE id > #{jobs.last.id}")}"
    raise ActiveRecord::Rollback
  end
end
