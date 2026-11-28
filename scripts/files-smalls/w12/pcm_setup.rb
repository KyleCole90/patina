# frozen_string_literal: true
# Fixture for eportfolio page comments in the page view (wave 12).
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
c = Course.create!(name: "PCM Course")
c.offer!
owner, owner_p = mk("PCM Owner")
other, other_p = mk("PCM Other <i>x</i>")
[owner, other].each { |u| c.enroll_student(u, enrollment_state: "active") }
pub = owner.eportfolios.create!(name: "PCM public", public: true)
pub.ensure_defaults
e = pub.eportfolio_entries.first
e.update!(allow_comments: true, show_comments: true)
e.page_comments.create!(message: "hello <b>there</b>", user: other)
priv_c = owner.eportfolios.create!(name: "PCM write-only", public: true)
priv_c.ensure_defaults
e2 = priv_c.eportfolio_entries.first
e2.update!(allow_comments: true, show_comments: false)
pages = [["comments other", "/eportfolios/#{pub.id}", "other", 200], ["comments owner preview", "/eportfolios/#{pub.id}?view=preview", "owner", 200],
         ["write-only other", "/eportfolios/#{priv_c.id}", "other", 200], ["write-only owner preview", "/eportfolios/#{priv_c.id}?view=preview", "owner", 200]]
puts({ owner_p: owner_p.id, other_p: other_p.id, pages: }.to_json)
