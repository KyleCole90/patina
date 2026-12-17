# Run on an isolated Rails test slot. Leave the original jobs to replay.
raise unless Rails.env.test?
Account.site_admin
account = Account.default
courses = %w[First Second].map { |name| Course.create!(account:, name:, workflow_state: "available") }
first, second = courses
first.enroll_student(User.create!(name: "Enrolled"), enrollment_state: "active")
second.default_section
CourseAccountAssociation.where(course_id: first.id).update_all(depth: 99)
CourseAccountAssociation.where(course_id: second.id).delete_all
paced = second.assignments.create!(title: "Paced")
paced.assignment_overrides.create!(title: "Course Pacing", set_type: "ADHOC")
mastery = second.assignments.create!(title: "Mastery", only_visible_to_overrides: true)
mastery.assignment_overrides.create!(title: "Mastery Paths", set_type: "Noop", set_id: 1)
retired = Course.create!(account:, name: "Retired", workflow_state: "available")
section = retired.default_section
student = retired.enroll_student(User.create!(name: "Departed"), enrollment_state: "active")
retired.enroll_teacher(User.create!(name: "Former teacher"), enrollment_state: "active")
observer = User.create!(name: "Linked observer")
retired.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.user_id)
UserObservationLink.create_or_restore(student: student.user, observer:, root_account: account)
raise unless retired.enrollments.where(user: observer, associated_user: student.user).exists?
Score.create!(enrollment: student, current_score: 80)
group = retired.groups.create!(name: "Former group")
group.add_user(student.user)
section.update_columns(workflow_state: "deleted")
previous = Delayed::Job.ids
first.delay.update_account_associations
Course.delay.update_account_associations([second.id])
CoursePacing::RemoveOverridesService.delay.call(second.id)
ConditionalRelease::Service.delay.release_mastery_paths_content_in_course(second)
section.delay.delete_enrollments_if_deleted
jobs = Delayed::Job.where.not(id: previous).order(:id).to_a
raise jobs.map(&:tag).inspect unless jobs.size == 5
puts "INPUT #{jobs.map { |j| [j.id, j.tag, j.handler] }.to_json}"
puts "COURSES #{courses.map(&:id).to_json}"
puts "PACED #{paced.id}"
Timecop.freeze(Time.utc(2026, 4, 2)) do
  Course.transaction do
    Delayed::Job.transaction do
      jobs.each do |job|
        job.invoke_job
        job.destroy!
      end
      %w[course_account_associations user_account_associations assignments assignment_overrides assignment_groups versions submissions users enrollments enrollment_states scores groups group_memberships calendar_events delayed_jobs].each do |table|
        connection = table == "delayed_jobs" ? Delayed::Job.connection : Course.connection
        row = %w[course_account_associations versions].include?(table) ? "(to_jsonb(t) - 'id')" : "to_jsonb(t)"
        rows = connection.select_values("SELECT #{row}::text FROM public.#{table} t ORDER BY 1")
        puts "EXPECT #{table} #{rows.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
