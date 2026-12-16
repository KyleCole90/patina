# Run on a private test slot. Leave the same input rows and queued jobs for Rust.
raise unless Rails.env.test?
Account.site_admin
root = Account.default
course = Course.create!(account: root, name: "Job parity", workflow_state: "available")
section = course.default_section
course.wiki
course.assignments.create!(title: "Graded", points_possible: 10)
students = 5.times.map { |i| course.enroll_student(User.create!(name: "Student #{i}"), enrollment_state: "active") }
teacher = course.enroll_teacher(User.create!(name: "Teacher"), enrollment_state: "active")
attempt = Time.utc(2026, 4, 1, 0, 0, 0, 123456)
(students + [teacher]).each_with_index do |e, i|
  e.update_columns(grade_publishing_status: i == 1 ? "publishing" : "pending",
                   last_publish_attempt_at: i == 2 ? attempt + 1 : attempt)
end
students[3].update_columns(workflow_state: "inactive")
students[4].update_columns(workflow_state: "deleted")
[section.id.to_s, "other", section.id].each_with_index do |value, i|
  UserPreferenceValue.create!(user: students[i].user, key: "gradebook_settings", sub_key: course.global_id,
                              value: { "filter_rows_by" => { "section_id" => value, "other" => 2 } })
end
Score.where(enrollment_id: students.take(2).map(&:id)).update_all(final_score: 91)
other = Course.create!(account: root, name: "Source", workflow_state: "available")
students.first(2).each do |e|
  other.enroll_student(e.user, enrollment_state: "active")
  Favorite.create!(context: other, user: e.user)
end
previous = Delayed::Job.ids
CourseSection.delay.carry_over_course_favorites([students.first.user_id], other.id, course.id)
course.delay.expire_pending_grade_publishing_statuses(attempt)
section.delay(sender: section).remove_from_gradebook_filters
course.delay.touch_content_if_public_visibility_changed({ is_public: [true, false] })
course.delay.recompute_student_scores_without_send_later([students.first.user_id], grading_period_id: nil, update_all_grading_period_scores: true)
course.delay(sender: course).remap_enrollment_roles({ students.first.role_id => teacher.role_id })
jobs = Delayed::Job.where.not(id: previous).order(:id).to_a
raise jobs.map(&:tag).inspect unless jobs.size == 6
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
now = Time.utc(2026, 4, 2)
Timecop.freeze(now) do
  Course.transaction do
    Delayed::Job.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      %w[courses enrollments assignments attachments calendar_events context_modules discussion_topics quizzes wikis wiki_pages user_preference_values scores score_statistics messages delayed_jobs].each do |table|
        connection = table == "delayed_jobs" ? Delayed::Job.connection : Course.connection
        rows = connection.select_values("SELECT row_to_json(t)::text FROM public.#{table} t ORDER BY id")
        puts "EXPECT #{table} #{rows.to_json}"
      end
      rows = Course.connection.select_values("SELECT (to_jsonb(t) - 'id')::text FROM public.favorites t ORDER BY user_id, context_type, context_id")
      puts "EXPECT favorites #{rows.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
