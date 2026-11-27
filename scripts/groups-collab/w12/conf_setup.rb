# frozen_string_literal: true
# Twin fixtures for wave 12 conferences#create / #close parity.
require "json"
PluginSetting.create!(name: "wimba", settings: { domain: "wimba.instructure.com" }) unless PluginSetting.where(name: "wimba").exists?
unless PluginSetting.where(name: "big_blue_button").exists?
  PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.instructure.com", secret: "secret", recording_enabled: true })
end
root = Account.default
tag = "w12conf_#{Time.now.to_i}_#{rand(100_000)}"
out = {}
%w[rails rust].each do |side|
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  student2, = mk.call("student2")
  observer, = mk.call("observer")
  outsider, op = mk.call("outsider")
  course = root.courses.create!(name: "CONF #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(student2, enrollment_state: "active")
  course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
  group = course.groups.create!(name: "CG #{side}")
  group.add_user(student, "accepted")
  conf = course.web_conferences.build(title: "To close", conference_type: "Wimba", duration: 60)
  conf.user = teacher
  conf.save!
  conf.restart
  conf.add_initiator(teacher)
  conf.save!
  out[side] = { "teacher" => tp.id, "student" => sp.id, "outsider" => op.id, "course" => course.id, "group" => group.id,
                "teacher_id" => teacher.id, "student_id" => student.id, "student2_id" => student2.id, "observer_id" => observer.id, "close" => conf.id }
end
puts out.to_json
