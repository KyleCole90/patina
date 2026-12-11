# frozen_string_literal: true
# w22 graphql gate 1, part 2 (on seed.rb's gx_5.json): module-gated topics and
# files, a locked file from another context, a teacher in another zone.
require "json"
gx = JSON.parse(File.read(ARGV[0]))
course = Course.find(gx["course"])
teacher = Pseudonym.find(gx["teacher_pid"]).user
student = Pseudonym.find(gx["student_pid"]).user
teacher.update!(time_zone: "America/New_York")
page = course.wiki_pages.create!(title: "w22 gate page", body: "b")
m0 = course.context_modules.create!(name: "w22 m0")
pt = m0.add_item(type: "wiki_page", id: page.id)
m0.update!(completion_requirements: { pt.id => { type: "must_view" } })
gated = course.context_modules.create!(name: "w22 gated")
gated.update!(prerequisites: [{ type: "context_module", id: m0.id, name: m0.name }])
hidden = course.context_modules.create!(name: "w22 hidden")
hidden.update!(workflow_state: "unpublished")
open_mod = course.context_modules.create!(name: "w22 open")
out = {}
# a topic only in a gated module and an unpublished one (mixed)
t1 = course.discussion_topics.create!(user: teacher, title: "W22 gated topic", message: "g", discussion_type: "threaded")
gated.add_item(type: "discussion_topic", id: t1.id)
hidden.add_item(type: "discussion_topic", id: t1.id)
t1.update_column(:could_be_locked, true)
out["t_gated"] = t1.id
# a topic in a gated module and an open one
t2 = course.discussion_topics.create!(user: teacher, title: "W22 half gated topic", message: "h", discussion_type: "threaded")
gated.add_item(type: "discussion_topic", id: t2.id)
open_mod.add_item(type: "discussion_topic", id: t2.id)
t2.update_column(:could_be_locked, true)
out["t_half"] = t2.id
# files: a course file behind the gated module, a locked file of the teacher's own
cfile = Attachment.create!(context: course, filename: "gated.txt", uploaded_data: StringIO.new("gated"), could_be_locked: true)
gated.add_item(type: "attachment", id: cfile.id)
ufile = Attachment.create!(context: teacher, filename: "mine.txt", uploaded_data: StringIO.new("mine"), locked: true)
t3 = course.discussion_topics.create!(user: teacher, title: "W22 files topic", message: "f", discussion_type: "threaded")
t3.discussion_entries.create!(user: teacher, message: "gated file", attachment: cfile)
t3.discussion_entries.create!(user: teacher, message: "locked user file", attachment: ufile)
out["t_files"] = t3.id
t4 = course.discussion_topics.create!(user: teacher, title: "W22 topic file", message: "tf", discussion_type: "threaded", attachment: cfile)
out["t_topic_file"] = t4.id
out["cfile"] = cfile.id
out["ufile"] = ufile.id
File.write(ARGV[1], JSON.generate(gx.merge(out)))
