# frozen_string_literal: true
# Gate 1 fixture for discussion topic pages whose topic is missing or deleted,
# and the discussion APIs' page numbers: a course with a teacher, a student
# (also in a group) and an outsider.
require "json"
root = Account.default
mk = lambda do |n|
  u = User.create!(name: "da #{n}", workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "da#{n}#{u.id}@example.com", account: root)
  u
end
t, s, o = mk.("teacher"), mk.("student"), mk.("outsider")
c = Course.create!(name: "da course", account: root, workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
live = c.discussion_topics.create!(title: "da live", message: "hi", user: t)
e = live.discussion_entries.create!(message: "root", user: s)
live.discussion_entries.create!(message: "reply", user: t, parent_entry: e)
gone = c.discussion_topics.create!(title: "da deleted", message: "x", user: t)
gone.destroy
c.announcements.create!(title: "da ann", message: "a", user: t)
c.external_feeds.create!(url: "http://example.com/feed", user: t)
gc = c.group_categories.create!(name: "da cat")
g = c.groups.create!(name: "da group", group_category: gc)
g.add_user(s)
gt = g.discussion_topics.create!(title: "da group topic", message: "g", user: s)
gd = g.discussion_topics.create!(title: "da group deleted", message: "g", user: s)
gd.destroy
puts({ c: c.id, live: live.id, e: e.id, gone: gone.id, g: g.id, gt: gt.id, gd: gd.id,
       t: t.pseudonym.id, s: s.pseudonym.id, o: o.pseudonym.id }.to_json)
