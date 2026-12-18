require "/gate/case_helper"
gate_case do
  root = Account.default
  root.settings[:enable_as_k5_account] = { value: true }
  root.save!
  course = Course.find(W[:course]); home = Course.find(W[:other])
  home.update!(homeroom_course: true)
  kid = User.create!(name: "Kim Kid")
  home.enroll_student(kid, enrollment_state: "active")
  course.update_columns(settings: course.settings.merge(sync_enrollments_from_homeroom: true, homeroom_course_id: home.id))
  course.delay.sync_homeroom_enrollments
end
