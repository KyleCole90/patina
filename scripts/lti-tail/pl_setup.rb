# Seeds canvas_test_$SLOT for gate 1 of assignments#show for an external tool
# assignment in a module: one with a config tool (`tool_settings_tool`) in a
# must_mark_done module, as context_modules_student_shared_examples builds it,
# and one in two modules (the footer names the first tag).
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "pl_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  teacher = mk.call("Pl Teacher", "t")
  student = mk.call("Pl Student", "s")
  student2 = mk.call("Pl Student2", "s2")
  course = Account.default.courses.create!(name: "PL #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(student2, enrollment_state: "active")
  tool = course.context_external_tools.create!(name: "a", url: "http://localhost:3000/", consumer_key: "12345", shared_secret: "secret")
  a = course.assignments.create!
  a.tool_settings_tool = tool
  a.submission_types = "external_tool"
  a.external_tool_tag_attributes = { url: tool.url }
  a.save!
  mod = course.context_modules.create!(name: "Mark Done Module")
  t = mod.add_item({ id: a.id, type: "assignment" })
  mod.completion_requirements = { t.id => { type: "must_mark_done" } }
  mod.save!
  # student2 has marked it done
  prog = mod.evaluate_for(student2)
  prog.requirements_met = [{ id: t.id, type: "must_mark_done" }]
  prog.save!
  a2 = course.assignments.create!(title: "two modules", submission_types: "external_tool", external_tool_tag_attributes: { url: tool.url })
  m2 = course.context_modules.create!(name: "Second")
  m3 = course.context_modules.create!(name: "Third")
  t3 = m3.add_item({ id: a2.id, type: "assignment" })
  t2 = m2.add_item({ id: a2.id, type: "assignment" })
  out[side] = { course: course.id, a: a.id, a2: a2.id, tool: tool.id, t: teacher.pseudonyms.first.id, s: student.pseudonyms.first.id,
                s2: student2.pseudonyms.first.id, ut: teacher.id, us: student.id, us2: student2.id, mod: mod.id, tag: t.id,
                m2: m2.id, m3: m3.id, tag2: t2.id, tag3: t3.id,
                lc: { a: a.lti_context_id, a2: a2.reload.lti_context_id } }
end
puts JSON.generate(out)
