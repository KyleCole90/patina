# frozen_string_literal: true
# Fixture for eportfolios#show HTML parity (wave 12).
require "json"
account = Account.default
course = Course.create!(name: "EP Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
owner, owner_p = mk("EP Owner")
other, other_p = mk("EP Other")
course.enroll_student(owner, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
fresh = owner.eportfolios.create!(name: "Fresh Portfolio")
pub = owner.eportfolios.create!(name: "Public Portfolio", public: true)
pub.ensure_defaults
pub.eportfolio_entries.first.update!(content: [{ section_type: "rich_text", content: "<p>Hi <script>x()</script> \"q\" #{"#"}{x}</p>" }, { section_type: "html", content: "<b>bold</b>" }])
priv = owner.eportfolios.create!(name: "Private One")
priv.ensure_defaults
cat = priv.eportfolio_categories.first
entry = cat.eportfolio_entries.first
entry.update!(content: [{ section_type: "rich_text", content: "<p>Hi</p>" }])
pages = [
  ["fresh owner", "/eportfolios/#{fresh.id}", "owner", 200],
  ["public owner", "/eportfolios/#{pub.id}", "owner", 200],
  ["public preview", "/eportfolios/#{pub.id}?view=preview", "owner", 200],
  ["public other", "/eportfolios/#{pub.id}", "other", 200],
  ["public anon", "/eportfolios/#{pub.id}", nil, 200],
  ["private owner", "/eportfolios/#{priv.id}", "owner", 200],
  ["private preview", "/eportfolios/#{priv.id}?view=preview", "owner", 200],
  ["private other refused", "/eportfolios/#{priv.id}", "other", 401],
  ["private anon refused", "/eportfolios/#{priv.id}", nil, 302],
]
puts({ owner_p: owner_p.id, other_p: other_p.id, fresh: fresh.id, pub: pub.id, priv: priv.id, pages: }.to_json)
