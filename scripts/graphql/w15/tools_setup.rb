# frozen_string_literal: true
# Twin fixtures for GetExternalToolsQuery with tools (wave 15).
require "json"
tag = "w15tl_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: "#{n} #{side}")
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  _, op = mk.call("outsider")
  course = root.courses.create!(name: "TL #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  t1 = course.context_external_tools.create!(
    url: "https://example.com", shared_secret: "fake", consumer_key: "fake", name: "Test External Tool",
    description: "An external tool for testing", settings: { "platform" => "canvas.instructure.com" }, workflow_state: "active"
  )
  t1.context_external_tool_placements.create!(placement_type: "link_selection")
  # placement settings with their own url and text, plus a menu placement row
  course.context_external_tools.create!(
    name: "alpha tool", consumer_key: "k", shared_secret: "s", domain: "alpha.example.com",
    settings: { "resource_selection" => { "url" => "https://alpha.example.com/rs", "text" => "Alpha RS" },
                "module_menu_modal" => { "url" => "https://alpha.example.com/mm" } }
  )
  # no placement rows: LTI 1.1 default placement through url
  course.context_external_tools.create!(name: "Zeta Default", consumer_key: "k", shared_secret: "s", url: "https://zeta.example.com/launch")
  # not selectable and no rows: excluded
  course.context_external_tools.create!(name: "Hidden", consumer_key: "k", shared_secret: "s", url: "https://h.example.com", not_selectable: true)
  # deleted: excluded
  course.context_external_tools.create!(name: "Gone", consumer_key: "k", shared_secret: "s", url: "https://g.example.com").destroy
  empty = root.courses.create!(name: "TL empty #{side}", workflow_state: "available")
  empty.enroll_teacher(teacher, enrollment_state: "active")
  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "outsider_pid" => op.id, "course_id" => course.id, "empty_id" => empty.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
