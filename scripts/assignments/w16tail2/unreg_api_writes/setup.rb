# frozen_string_literal: true
# Twin fixtures: unregistered API write routes
# - POST /api/v1/courses/:course_id/assignments/:assignment_id/duplicate (assignments_api#duplicate)
# - POST /api/v1/courses/:course_id/assignments/:assignment_id/retry_alignment_clone (assignments_api#retry_alignment_clone)
# - PUT  /api/v1/courses/:course_id/assignments/bulk_update (assignments_api#bulk_update)
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_uw_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "UnregWrites", course_code: "UW", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")

  ag = course.assignment_groups.create!(name: "Assignments")
  a1 = course.assignments.create!(title: "First Asg", assignment_group: ag, position: 1, points_possible: 10, workflow_state: "published")
  a2 = course.assignments.create!(title: "Second Asg", assignment_group: ag, position: 2, points_possible: 20, workflow_state: "published")
  a_del = course.assignments.create!(title: "Deleted Asg", assignment_group: ag, workflow_state: "published")
  a_del.destroy!

  a_fail = course.assignments.create!(title: "Failed Clone", assignment_group: ag, position: 3, points_possible: 15, workflow_state: "published")
  a_fail.update_columns(workflow_state: "failed_to_clone_outcome_alignment", duplicate_of_id: a1.id)

  {
    "teacher_pid" => tp.id, "s1_pid" => s1p.id,
    "teacher_id" => teacher.id, "s1_id" => s1.id,
    "course_id" => course.id, "ag_id" => ag.id,
    "a1_id" => a1.id, "a2_id" => a2.id, "a_del_id" => a_del.id, "a_fail_id" => a_fail.id,
  }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
