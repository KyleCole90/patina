# frozen_string_literal: true
# POST /api/v1/users/:id/observees with access_token.
require_relative "_reset"
root = Account.default
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
parent, pp = mk.call("Pa Rent")
admin, ap = mk.call("Ad Min")
root.account_users.create!(user: admin)
stud, _ = mk.call("Stu Dent")
stud2, _ = mk.call("Stu Two")
stud3, _ = mk.call("Stu Three")
nobody, np = mk.call("No Body")
dk = DeveloperKey.default
good = stud.access_tokens.create!(developer_key: dk, purpose: "obs").full_token
good2 = stud2.access_tokens.create!(developer_key: dk, purpose: "obs2").full_token
t3 = stud3.access_tokens.create!(developer_key: dk, purpose: "obs3")
deleted = t3.full_token
t3.destroy
expired = stud3.access_tokens.create!(developer_key: dk, purpose: "exp", permanent_expires_at: 1.day.ago).full_token
puts({ parent: [parent.id, pp.id], admin: ap.id, nobody: np.id, good:, good2:, deleted:, expired: }.to_json)
