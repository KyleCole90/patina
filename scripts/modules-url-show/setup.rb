# frozen_string_literal: true
# Gate 1 fixture: ExternalUrl module items (url_show) for students, teachers, outsiders.
require "json"
course = Course.create!(name: "Url Show", account: Account.default)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}_#{SecureRandom.hex(3)}@x.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("uteacher")
student, student_p = mk("ustudent")
outsider, outsider_p = mk("uoutsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
m1 = course.context_modules.create!(name: "Links <1>")
t1 = m1.add_item(type: "external_url", title: "Plain & http", url: "http://example.com/a?b=1&c=2")
t1.publish!
t2 = m1.add_item(type: "external_url", title: "New tab", url: "https://example.com/new", new_tab: true)
t2.publish!
m1.completion_requirements = { t1.id => { type: "must_view" } }
m1.save!
m2 = course.context_modules.create!(name: "Gated")
t3 = m2.add_item(type: "external_url", title: "Gated link", url: "https://example.com/g")
t3.publish!
m2.prerequisites = "module_#{m1.id}"
m2.save!
m3 = course.context_modules.create!(name: "Later", unlock_at: 3.days.from_now)
t4 = m3.add_item(type: "external_url", title: "Later link", url: "https://example.com/l")
t4.publish!
cr = Course.create!(name: "CR on", account: Account.default)
cr.offer!
cr.conditional_release = true
cr.save!
cr.enroll_student(student, enrollment_state: "active")
crm = cr.context_modules.create!(name: "CR mod")
crm.add_item(type: "assignment", id: cr.assignments.create!(title: "trigger", points_possible: 10).id)
puts({ t4: t4.id, cr_course: cr.id, cr_module: crm.id, m1: m1.id, course: course.id, t1: t1.id, t2: t2.id, t3: t3.id, teacher_p: teacher_p.id,
       student_p: student_p.id, outsider_p: outsider_p.id }.to_json)
