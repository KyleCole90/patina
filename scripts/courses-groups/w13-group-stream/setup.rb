# frozen_string_literal: true
# Gate 1 fixtures for groups#show with stream items.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
c = Course.create!(name: "Stream Course", account: root)
c.offer!
t = mk.("Stream Teacher"); s1 = mk.("Stream One"); s2 = mk.("Stream Two"); out = mk.("Stream Outsider")
c.enroll_teacher(t, enrollment_state: "active")
[s1, s2, out].each { |s| c.enroll_student(s, enrollment_state: "active") }
cat = c.group_categories.create!(name: "Projects")
g = c.groups.create!(name: "Stream <Group> & Co", group_category: cat)
g.add_user(s1); g.add_user(s2)
g.announcements.create!(title: "Group news", message: "<p>hi</p>", user: s1)
g.discussion_topics.create!(title: "Group talk", message: "<p>talk</p>", user: s2)
g.discussion_topics.create!(title: "Second talk", message: "<p>more</p>", user: s1)
empty = c.groups.create!(name: "Empty Group", group_category: c.group_categories.create!(name: "Solo"))
empty.add_user(s1)
puts JSON.generate(course: c.id, group: g.id, empty: empty.id, s1: s1.pseudonyms.first.id, s2: s2.pseudonyms.first.id, teacher: t.pseudonyms.first.id, outsider: out.pseudonyms.first.id)
