# frozen_string_literal: true
# Gate 1 fixtures for logged-out access to public courses.
require "json"

def course(name, **attrs)
  c = Course.create!(name:, course_code: name.upcase.tr(" ", "_"), account: Account.default, **attrs)
  c.offer!
  c
end

pub = course("Anon Public", is_public: true)
priv = course("Anon Private")
syl = course("Anon Syllabus")
syl.public_syllabus = true
syl.syllabus_body = "<p>Public syllabus</p>"
syl.save!
pub.syllabus_body = "<p>Course syllabus</p>"
pub.save!

out = { pub: pub.id, priv: priv.id, syl: syl.id }
[[:pub, pub], [:priv, priv]].each do |key, c|
  m = c.context_modules.create!(name: "module 1")
  a = c.assignments.create!(name: "assignment 1", points_possible: 10)
  m.add_item(type: "assignment", id: a.id)
  ga = c.assignments.create!(name: "graded topic assignment")
  d = c.discussion_topics.create!(title: "Graded Discussion", assignment: ga)
  m.add_item(type: "discussion_topic", id: d.id)
  q = c.quizzes.create!(title: "quiz 1")
  q.publish!
  pg = c.wiki_pages.create!(title: "Anon Page", body: "<p>hello</p>")
  out[:"#{key}_assignment"] = a.id
  out[:"#{key}_topic"] = d.id
  out[:"#{key}_quiz"] = q.id
  out[:"#{key}_page"] = pg.url
end
puts out.to_json
