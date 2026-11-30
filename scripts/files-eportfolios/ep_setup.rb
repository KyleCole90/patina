# frozen_string_literal: true
# Fixture for wave 14 eportfolio parity: shared links, empty categories,
# submission sections, export and comment deletion. Writes get one copy per
# server ("a" for Rails, "b" for Rust).
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
owner, owner_p = mk("EP14 Owner")
other, other_p = mk("EP14 Other")
course = Course.create!(name: "EP14 Course", account:)
course.offer!
course.enroll_student(owner, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
asg = course.assignments.create!(title: "hardest <assignment> ever", submission_types: "online_url")
sub = asg.submit_homework(owner, submission_type: "online_url", url: "http://example.com")
priv = owner.eportfolios.create!(name: "Private Shared")
priv.ensure_defaults
pub = owner.eportfolios.create!(name: "Public With Sub", public: true)
pub.ensure_defaults
cat = pub.eportfolio_categories.create!(name: "category")
cat.eportfolio_entries.create!(eportfolio: pub, name: "hardest assignment ever",
                               content: [{ section_type: "submission", submission_id: sub.id },
                                         { section_type: "rich_text", content: "<p>after</p>" }])
cat.eportfolio_entries.create!(eportfolio: pub, name: "missing sub",
                               content: [{ section_type: "submission", submission_id: sub.id + 100_000 }])
pages = [
  ["sub section owner", "/eportfolios/#{pub.id}/category/hardest-assignment-ever", "owner", 200],
  ["sub section other", "/eportfolios/#{pub.id}/category/hardest-assignment-ever", "other", 200],
  ["sub section preview", "/eportfolios/#{pub.id}/category/hardest-assignment-ever?view=preview", "owner", 200],
  ["sub section missing", "/eportfolios/#{pub.id}/category/missing-sub", "other", 200],
  ["private refused", "/eportfolios/#{priv.id}", "other", 401],
]
pairs = {}
%w[a b].each do |k|
  e = owner.eportfolios.create!(name: "Empty Cat", public: true)
  e.ensure_defaults
  sc = e.eportfolio_categories.create!(name: "Something")
  x = owner.eportfolios.create!(name: "Export")
  x.ensure_defaults
  c = owner.eportfolios.create!(name: "Comments", public: true)
  c.ensure_defaults
  pg = c.eportfolio_entries.first
  pg.update!(allow_comments: true, show_comments: true)
  cm = pg.page_comments.create!(message: "hi", user: other)
  pairs[k] = { empty: e.id, empty_cat: sc.id, export: x.id, comments: c.id, entry: pg.id, comment: cm.id }
end
# the empty category, seen by someone who can't add a page: RecordNotFound redirect
pages << ["empty category other", "/eportfolios/#{pairs["a"][:empty]}/something", "other", 302]
puts({ owner_p: owner_p.id, other_p: other_p.id, priv: priv.id, priv_uuid: priv.uuid, pub: pub.id, pairs:, pages: }.to_json)
