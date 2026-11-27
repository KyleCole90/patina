# frozen_string_literal: true
# Twin fixtures for wave 12 collaborations#destroy parity (one set per server).
require "json"
PluginSetting.create!(name: "etherpad", settings: { domain: "etherpad.example.com" }) unless PluginSetting.where(name: "etherpad").exists?
root = Account.default
tag = "w12col_#{Time.now.to_i}_#{rand(100_000)}"
out = {}
%w[rails rust].each do |side|
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}", short_name: n, sortable_name: n)
    p = u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)
    [u, p]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  student2, s2p = mk.call("student2")
  outsider, op = mk.call("outsider")
  course = root.courses.create!(name: "COL #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(student2, enrollment_state: "active")
  group = course.groups.create!(name: "G #{side}")
  group.add_user(student, "accepted")
  group.add_user(student2, "accepted")
  mkc = lambda do |ctx, user, title|
    c = EtherpadCollaboration.new(title: title, description: "d")
    c.context = ctx
    c.user = user
    c.save!
    c.update_members([student2], [])
    c
  end
  gd = GoogleDocsCollaboration.new(title: "gdoc", description: "d")
  gd.context = course
  gd.user = teacher
  gd.document_id = "doc_#{side}"
  gd.save!
  Collaborator.create!(collaboration: gd, user: student2)
  student.user_services.create!(service: "google_drive", token: "t", secret: "s", service_user_id: "x", service_user_name: "x")
  out[side] = {
    "gdoc" => gd.id,
    "teacher" => tp.id, "student" => sp.id, "student2" => s2p.id, "outsider" => op.id,
    "course" => course.id, "group" => group.id,
    "c_teacher" => mkc.call(course, teacher, "by teacher").id,
    "c_teacher2" => mkc.call(course, teacher, "by teacher 2").id,
    "c_student" => mkc.call(course, student, "by student").id,
    "g_student" => mkc.call(group, student, "group by student").id,
    "g_student2" => mkc.call(group, student, "group by student 2").id,
  }
end
puts out.to_json
