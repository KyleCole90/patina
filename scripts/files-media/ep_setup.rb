# frozen_string_literal: true
# Fixture for eportfolios#show HTML parity (wave 13 named category/page).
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
c2 = pub.eportfolio_categories.create!(name: "Der Section")
e2 = c2.eportfolio_entries.create!(eportfolio: pub, name: "Das Page", content: [{ section_type: "rich_text", content: "<p>two</p>" }])
e3 = c2.eportfolio_entries.create!(eportfolio: pub, name: "Other Page", content: [{ section_type: "rich_text", content: "<p>three</p>" }])
pcat = pub.eportfolio_categories.first
ppage = pcat.eportfolio_entries.first
pages = [
  ["named category owner", "/eportfolios/#{pub.id}/#{c2.slug}", "owner", 200],
  ["named category other", "/eportfolios/#{pub.id}/#{c2.slug}", "other", 200],
  ["named category anon", "/eportfolios/#{pub.id}/#{c2.slug}", nil, 302],
  ["named entry owner", "/eportfolios/#{pub.id}/#{c2.slug}/#{e3.slug}", "owner", 200],
  ["named entry preview", "/eportfolios/#{pub.id}/#{c2.slug}/#{e3.slug}?view=preview", "owner", 200],
  ["named first category entry", "/eportfolios/#{pub.id}/#{pcat.slug}/#{ppage.slug}", "other", 200],
  ["named private refused", "/eportfolios/#{priv.id}/#{cat.slug}", "other", 401],
  ["named missing category", "/eportfolios/#{pub.id}/nope", "owner", 302],
  ["named missing page", "/eportfolios/#{pub.id}/#{c2.slug}/nope", "owner", 302],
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
