# frozen_string_literal: true

# Gate 1 fixture for GetExternalToolsQuery: a course with no tools, a course
# with one link_selection tool, a teacher, an outsider.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 ET #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_et_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
_o, op = mk.call("Outsider")
sub = root.sub_accounts.create!(name: "W12 ET sub #{tag}")
plain = Course.create!(name: "W12 ET plain #{tag}", account: sub, workflow_state: "available")
tooled = Course.create!(name: "W12 ET tools #{tag}", account: sub, workflow_state: "available")
[plain, tooled].each { |c| c.enroll_teacher(teacher, enrollment_state: "active") }
tooled.context_external_tools.create!(name: "Tool", consumer_key: "k", shared_secret: "s", url: "http://example.com/launch",
                                      link_selection: { url: "http://example.com/ls", text: "LS" })
File.write(ARGV[0], JSON.generate({ plain: plain.id, tooled: tooled.id, teacher_pid: tp.id, outsider_pid: op.id }))
