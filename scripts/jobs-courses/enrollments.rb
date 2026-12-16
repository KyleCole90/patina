# Use an isolated Canvas test database. The jobs and the application data
# use separate database connections, so both transactions must roll back.
raise unless Rails.env.test?
Account.site_admin
root = Account.default
course = Course.create!(account: root, name: "State cases", workflow_state: "available")
section = course.default_section
other = course.course_sections.create!(name: "Second")
students = 5.times.map do |i|
  course.enroll_student(User.create!(name: "State #{i}"), enrollment_state: "active", section: i < 2 ? section : other)
end
students[0].update_columns(start_at: Time.utc(2027), end_at: Time.utc(2028))
students[1].update_columns(start_at: Time.utc(2024), end_at: Time.utc(2025))
students.drop(2).each { |e| e.update_columns(workflow_state: "inactive") }
EnrollmentState.where(enrollment_id: students.drop(2).map(&:id)).update_all(state_is_current: false)
origin = Course.create!(account: root, name: "Source", workflow_state: "available")
moved = origin.default_section
origin.enroll_student(User.create!(name: "Late student"), enrollment_state: "active")
origin.enroll_teacher(User.create!(name: "Late teacher"), enrollment_state: "active")
target = Course.create!(account: root, name: "Destination", workflow_state: "available")
moved.update_columns(course_id: target.id, nonxlist_course_id: origin.id)
previous = Delayed::Job.ids
moved.delay.ensure_enrollments_in_correct_section
EnrollmentState.delay.invalidate_states_for_course_or_section(section, invalidate_access: true)
EnrollmentState.delay.process_states_for_ids([students[2].id])
EnrollmentState.delay.process_term_states_in_ranges(students[3].id, students[3].id, course.enrollment_term, "StudentEnrollment")
EnrollmentState.delay.process_account_states_in_ranges(students[4].id, students[4].id, [course.account_id])
EnrollmentState.delay.invalidate_access_for_course(course, %i[restrict_student_future_view restrict_student_past_view])
jobs = Delayed::Job.where.not(id: previous).order(:id).to_a
raise jobs.map(&:tag).inspect unless jobs.size == 6
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
Timecop.freeze(Time.utc(2026, 4, 2)) do
  Course.transaction do
    Delayed::Job.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      %w[users courses enrollments enrollment_states user_account_associations scores course_sections messages delayed_jobs].each do |table|
        connection = table == "delayed_jobs" ? Delayed::Job.connection : Course.connection
        rows = connection.select_values("SELECT row_to_json(t)::text FROM public.#{table} t ORDER BY #{table == "enrollment_states" ? "enrollment_id" : "id"}")
        puts "EXPECT #{table} #{rows.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
