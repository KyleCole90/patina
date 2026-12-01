# Seeds canvas_test_$SLOT for gate 1 of the top navigation favorites API:
# per server, a sub-account with an admin, a teacher-only user, a tool with
# the top_navigation placement, one without, and one already favorited.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[rails rust].each do |side|
  mk = lambda do |name, key|
    u = User.create!(name:)
    u.pseudonyms.create!(unique_id: "tn_#{key}_#{side}_#{tag}@example.com", account: Account.default)
    u
  end
  admin = mk.call("TN Admin", "a")
  other = mk.call("TN Other", "o")
  sub = Account.default.sub_accounts.create!(name: "TN #{tag}")
  sub.account_users.create!(user: admin)
  mkt = lambda do |name, top|
    t = sub.context_external_tools.create!(name:, url: "http://tn.example.com/#{name}", consumer_key: "k", shared_secret: "s")
    if top
      t.top_navigation = { url: "http://tn.example.com/top", text: "Top" }
      t.save!
    end
    t
  end
  top1 = mkt.call("top1", true)
  top2 = mkt.call("top2", true)
  plain = mkt.call("plain", false)
  out[side] = { sub: sub.id, a: admin.pseudonyms.first.id, o: other.pseudonyms.first.id, top1: top1.id, top2: top2.id, plain: plain.id }
end
puts JSON.generate(out)
