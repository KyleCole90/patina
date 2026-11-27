# frozen_string_literal: true
# Twin users for Create/DeleteUserInboxLabel (wave 12 graphql-writes).
require "json"
tag = "w12il_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  u1, p1 = mk.call("labeled")
  u1.preferences[:inbox_labels] = ["Test 1", "Test 2"]
  u1.preferences[:custom_colors] = { "course_1" => "#ff0000" }
  u1.save!
  u2, p2 = mk.call("fresh")
  { "u1_pid" => p1.id, "u1_id" => u1.id, "u2_pid" => p2.id, "u2_id" => u2.id }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
