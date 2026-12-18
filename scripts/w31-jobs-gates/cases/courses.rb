require "/gate/case_helper"
gate_case do
  root = Account.default
  course = Course.find(W[:course]); other = Course.find(W[:other])
  teacher = User.find(W[:teacher])
  pend = User.create!(name: "Pat Pending")
  pend.communication_channels.create!(path: "pat@example.com", path_type: "email")
  course.enroll_student(pend, enrollment_state: "creation_pending")
  course.delay.invite_uninvited_students
  course.delay.re_send_invitations!(teacher)
  course.delay.touch_admins
  # a deleted section whose enrollments still look active
  sec3 = course.course_sections.create!(name: "Section C")
  late = User.create!(name: "Lou Late")
  course.enroll_student(late, enrollment_state: "active", section: sec3)
  CourseSection.where(id: sec3).update_all(workflow_state: "deleted")
  sec3.reload.delay.delete_enrollments_if_deleted
  # a section moved to another course; its enrollments still name the old one
  sec2 = CourseSection.find(W[:sec2])
  CourseSection.where(id: sec2).update_all(course_id: other.id)
  sec2.reload.delay.ensure_enrollments_in_correct_section
  # enrollment state recalculation
  enr = course.enrollments.order(:id).pluck(:id)
  EnrollmentState.where(enrollment_id: enr).update_all(state_is_current: false, access_is_current: false)
  EnrollmentState.delay.process_states_for_ids(enr.first(2))
  EnrollmentState.delay.invalidate_states_for_course_or_section(course)
  EnrollmentState.delay.invalidate_access_for_course(course, [:restrict_student_future_view])
  EnrollmentState.delay.process_term_states_in_ranges(enr.first, enr.last, EnrollmentTerm.find(W[:term]))
  Enrollment::BatchStateUpdater.delay.run_call_backs_for(enr.last(2), root_account: root)
  ConditionalRelease::Service.delay.release_mastery_paths_content_in_course(course)
end
