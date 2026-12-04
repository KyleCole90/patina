# frozen_string_literal: true

# courses-a's seed_tail3 plus module overrides for the date_details cases.
require "json"
require "stringio"

real = $stdout
$stdout = StringIO.new
load "/usr/src/app/rust/scripts/courses-a/seed_tail3.rb"
out = $stdout.string
$stdout = real
s = JSON.parse(out.lines.grep(/\A\{/).last)

course = Course.find(s["course"])
mod_plain = course.context_modules.create!(name: "Plain module")
mod_ov = course.context_modules.create!(name: "Override module", unlock_at: Time.utc(2026, 6, 1, 12))
section = course.default_section
mod_ov.assignment_overrides.create!(set: section)
adhoc = mod_ov.assignment_overrides.create!(set_type: "ADHOC", title: "Two students")
adhoc.assignment_override_students.create!(user: User.find(s["s1_id"]))
adhoc.assignment_override_students.create!(user: User.find(s["s2_id"]))
mod_del = course.context_modules.create!(name: "Gone")
mod_del.destroy
file = course.attachments.where.not(file_state: "deleted").order(:id).first

puts(s.merge(mod_plain: mod_plain.id, mod_ov: mod_ov.id, mod_del: mod_del.id, cfile: file.id).to_json)
