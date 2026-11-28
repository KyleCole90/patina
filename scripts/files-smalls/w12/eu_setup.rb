# frozen_string_literal: true
# Fixture for eportfolios#user_index (/dashboard/eportfolios) parity (wave 12).
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
c = Course.create!(name: "EU Course")
c.offer!
owner, owner_p = mk("EU Owner")
empty, empty_p = mk("EU Empty")
[owner, empty].each { |u| c.enroll_student(u, enrollment_state: "active") }
owner.eportfolios.create!(name: "First <b>folio</b>")
sleep 0.01
owner.eportfolios.create!(name: "Second", public: true)
pages = [["owner list", "/dashboard/eportfolios", "owner", 200], ["empty list", "/dashboard/eportfolios", "empty", 200], ["anon", "/dashboard/eportfolios", nil, 302]]
puts({ owner_p: owner_p.id, empty_p: empty_p.id, pages: }.to_json)
