# Running tool migrations can have partial or malformed results.
migrations = [
  nil, {}, "wrong", [], { total_batches: "4" }, { total_batches: 5 }, { total_batches: 1.5, tool_id: 123 },
  { total_batches: 3, tool_id: "1" }, { total_batches: 4, tool_id: 1 }.with_indifferent_access
].map.with_index do |results, i|
  tool = course.context_external_tools.create!(name: "Migration #{i}", domain: "example.org", consumer_key: "key", shared_secret: "secret")
  Progress.create!(context: tool, tag: "migration", workflow_state: "running", results:)
  tool.id
end
puts JSON.generate(root: root.id, course: course.id, key: key.id, migrations:, admin_p: admin_p.id, s1_p: s1_p.id)
