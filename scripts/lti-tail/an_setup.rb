# Seeds canvas_test_$SLOT for assignments#new with submission_type_selection
# tools, one requiring a resource selection (assignments_external_tool_spec:179).
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  u = User.create!(name: "AN Teacher")
  u.pseudonyms.create!(unique_id: "an_#{side}_#{tag}@example.com", account: Account.default)
  c = Account.default.courses.create!(name: "AN #{tag}", workflow_state: "available")
  c.enroll_teacher(u, enrollment_state: "active")
  tools = (1..2).map do |i|
    t = c.context_external_tools.create!(url: "http://www.justanexamplenotarealwebsite.com/tool#{i}", domain: "justanexamplenotarealwebsite.com",
                                         shared_secret: "test123", consumer_key: "test123", name: "tool #{i}")
    t.submission_type_selection = { text: "link to #{t.name} or whatever" }
    t.save!
    t
  end
  tools[0].settings["submission_type_selection"]["require_resource_selection"] = true
  tools[0].save!
  out[side] = { course: c.id, t: u.pseudonyms.first.id, t1: tools[0].id, t2: tools[1].id }
end
puts JSON.generate(out)
