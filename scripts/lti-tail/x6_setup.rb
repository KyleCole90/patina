# Seeds canvas_test_$SLOT for gate 1 of the formerly unregistered
# external_tools routes: finished (course, account, group), migration_info
# (idle and mid-migration tools), and POST resource_selection. Per server: a
# course with a teacher, a student in a group, an outsider, a sub-account
# admin, and three 1.1 tools.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "x6_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("X6 Teacher", "t")
  student = mk.call("X6 Student", "s")
  outsider = mk.call("X6 Outsider", "o")
  admin = mk.call("X6 Admin", "a")
  sub = Account.default.sub_accounts.create!(name: "X6 sub #{tag}")
  sub.account_users.create!(user: admin)
  course = sub.courses.create!(name: "X6 #{tag}", course_code: "X6-#{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  group = course.groups.create!(name: "X6 group")
  group.add_user(student, "accepted")
  tool = course.context_external_tools.create!(name: "X6 tool", url: "http://x6.example.com/launch", domain: "x6.example.com",
                                               consumer_key: "k", shared_secret: "s", privacy_level: "anonymous")
  tool.resource_selection = { url: "http://x6.example.com/select", selection_width: 400, selection_height: 300 }
  tool.save!
  moving = sub.context_external_tools.create!(name: "X6 moving", url: "http://x6.example.com/m", consumer_key: "k", shared_secret: "s")
  p = Progress.create!(context: moving, tag: "migrate_content_to_1_3", workflow_state: "running")
  p.set_results({ total_batches: 5, tool_id: moving.id })
  2.times { Kernel.delay(strand: "ContextExternalTool#migrate_content_to_1_3/#{moving.id}", run_at: 1.day.from_now).sleep(0) }
  wide = sub.context_external_tools.create!(name: "X6 wide", url: "http://x6.example.com/w", consumer_key: "k", shared_secret: "s")
  progress = Progress.create!(context: wide, tag: "migrate_content_to_1_3", workflow_state: "running")
  progress.set_results({ total_batches: 18_446_744_073_709_551_617, tool_id: wide.id })
  Kernel.delay(strand: "ContextExternalTool#migrate_content_to_1_3/#{wide.id}", run_at: 1.day.from_now).sleep(0)
  out[side] = { wide: wide.id, course: course.id, sub: sub.id, group: group.id, tool: tool.id, moving: moving.id, t: teacher.pseudonyms.first.id,
                s: student.pseudonyms.first.id, o: outsider.pseudonyms.first.id, a: admin.pseudonyms.first.id,
                ut: teacher.id, us: student.id, uo: outsider.id, ua: admin.id }
end
puts JSON.generate(out)
