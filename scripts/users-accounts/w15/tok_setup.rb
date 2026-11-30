# frozen_string_literal: true
# Token deletes sent as POST + _method=DELETE.
require_relative "_reset"
root = Account.default
u = User.create!(name: "Tok", workflow_state: "registered")
p = u.pseudonyms.create!(account: root, unique_id: "tok@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
t1 = u.access_tokens.create!(purpose: "one")
t2 = u.access_tokens.create!(purpose: "two")
t3 = u.access_tokens.create!(purpose: "three")
o = User.create!(name: "Other", workflow_state: "registered")
op = o.pseudonyms.create!(account: root, unique_id: "other@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
puts({ who: p.id, other: op.id, t1: t1.id, hint2: t2.token_hint, t3: t3.id }.to_json)
