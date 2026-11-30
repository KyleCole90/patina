# frozen_string_literal: true
# Fixture for the rce_next_spec broken-image 404s (wave 15 media).
require "json"
u = User.create!(name: "MI15 Teacher")
p = u.pseudonyms.create!(unique_id: "mi15_#{SecureRandom.hex(4)}@example.com", account: Account.default)
c = Course.create!(name: "MI15", account: Account.default)
c.offer!
c.enroll_teacher(u, enrollment_state: "active")
c.wiki_pages.create!(title: "title", body: "<p>x</p>")
puts({ user_p: p.id, course: c.id }.to_json)
