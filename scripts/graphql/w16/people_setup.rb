# frozen_string_literal: true
# Fixtures for Wave 10 getCoursePeopleQuery Gate 1 parity test.
require "json"

tag = "w10cp_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

mk = lambda do |n, sis: nil, pronouns: nil|
  u = User.create!(name: n, short_name: n, sortable_name: n, pronouns: pronouns)
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{n.downcase.gsub(/\W+/, '_')}@example.com", account: root, sis_user_id: sis && "#{sis}-#{tag}")
  [u, p]
end

teacher, tp = mk.call("Alice Teacher", sis: "SIS-T1", pronouns: "she/her")
ta, tap = mk.call("Bob TA", sis: "SIS-TA1")
stu1, sp1 = mk.call("Charlie Student", sis: "SIS-S1", pronouns: "he/him")
stu2, sp2 = mk.call("Dana Student", sis: "SIS-S2")
obs, _ = mk.call("Eve Observer", sis: "SIS-O1")
outsider, op = mk.call("Frank Outsider")

course = root.courses.create!(name: "People Course #{tag}", workflow_state: "available")
sec1 = course.default_section
sec2 = course.course_sections.create!(name: "Section Beta")

et = course.enroll_teacher(teacher, enrollment_state: "active", course_section: sec1)
et.update!(last_activity_at: 2.hours.ago, total_activity_time: 1200)
eta = course.enroll_ta(ta, enrollment_state: "active", course_section: sec2)
eta.update!(last_activity_at: 5.hours.ago, total_activity_time: 600)
es1 = course.enroll_student(stu1, enrollment_state: "active", course_section: sec1)
es1.update!(last_activity_at: 1.hour.ago, total_activity_time: 300)
es2 = course.enroll_student(stu2, enrollment_state: "inactive", course_section: sec2)
es2.update!(last_activity_at: 10.hours.ago, total_activity_time: 50)
eo = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", course_section: sec1)
eo.update!(associated_user_id: stu1.id)
course.student_view_student # creates test student to verify excludeTestStudents: true
# wave 16: ties on role and section_name
%w[Dana Eve Finn Gus Hal].each { |n| s = User.create!(name: "#{n} #{tag}"); course.enroll_student(s, enrollment_state: "active", course_section: sec1) }

puts JSON.generate(
  "course_id" => course.id,
  "teacher_pid" => tp.id,
  "ta_pid" => tap.id,
  "student_pid" => sp1.id,
  "outsider_pid" => op.id,
  "student_role_id" => es1.role_id,
  "teacher_role_id" => et.role_id
)
