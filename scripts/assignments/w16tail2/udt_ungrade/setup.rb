# frozen_string_literal: true
# Twin fixtures: GraphQL UpdateDiscussionTopic graded -> ungraded with overrides (item 2).
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
tag = "w16at2_ungr_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "UNGR", course_code: "UNGR", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")

  dt = DiscussionTopic.create_graded_topic!(
    course:,
    title: "assignment topic title",
    user: teacher
  )
  dt.update!(message: "assignment topic message")
  asg = dt.assignment
  asg.update!(points_possible: 10)
  ov = asg.assignment_overrides.create!(
    set_type: "ADHOC",
    due_at: Time.zone.parse("2031-03-14 19:41:56"),
    unlock_at: Time.zone.parse("2031-03-06 19:41:56"),
    lock_at: Time.zone.parse("2031-03-16 19:41:56")
  )
  ov.assignment_override_students.create!(user: s1)

  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "teacher_id" => teacher.id, "s1_id" => s1.id,
    "course_id" => course.id, "ag_id" => asg.assignment_group_id, "dt_id" => dt.id, "asg_id" => asg.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = Time.now.utc.iso8601(6)
puts "FIXTURES=" + JSON.generate("rails" => r.merge("since" => since), "rust" => u.merge("since" => since))
