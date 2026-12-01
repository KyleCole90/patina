# frozen_string_literal: true

# Twin fixtures: assignments_moderated_spec "with assignment moderation setting".
require "json"
Account.site_admin(force_create: true)
root = Account.default(force_create: true)
root.enable_feature!(:moderated_grading)
root.enable_feature!(:anonymous_marking)
tag = "w16mg_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  ta, = mk.call("ta")
  t2, = mk.call("teacher2")
  student, sp = mk.call("student")
  course = root.courses.create!(name: "MG", course_code: "MG")
  course.offer!
  course.enroll_teacher(teacher, enrollment_state: "active")
  other = course.assignments.create!(submission_types: "online_text_entry", title: "Test Assignment")
  other.update_attribute :moderated_grading, true
  other.update_attribute :grader_count, 2
  other.update_attribute :workflow_state, "published"
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_ta(ta, enrollment_state: "active")
  asg = course.assignments.create!(title: "Moderated Assignment", submission_types: "online_text_entry", points_possible: 10)
  sec2 = course.course_sections.create!
  course.enroll_teacher(t2, section: sec2, enrollment_state: "active")
  { "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id, "student_id" => student.id, "ta_id" => ta.id, "t2_id" => t2.id,
    "course_id" => course.id, "asg_id" => asg.id, "other_id" => other.id, "ag_id" => asg.assignment_group_id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
since = (Time.now.utc + 1).iso8601
sleep 1.1
puts "FIXTURES=#{JSON.generate({ "rails" => r.merge("since" => since), "rust" => u.merge("since" => since) })}"
