# frozen_string_literal: true
# GET /profile with enable_name_pronunciation.
require_relative "_reset"
root = Account.default
root.settings[:enable_profiles] = true
root.settings[:enable_name_pronunciation] = true
root.save!
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
a, ap = mk.call("Empty Person")
b, bp = mk.call("Said Person")
b.profile.update!(pronunciation: "SED <per-sun> & co")
c, cp = mk.call("Blank Person")
c.profile.update!(pronunciation: "   ")
puts({ a: ap.id, b: bp.id, c: cp.id }.to_json)
