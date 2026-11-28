# frozen_string_literal: true
# Fixture for the eportfolio preview editing templates: one file, one submission (wave 12).
require "json"
course = Course.create!(name: "ET Course")
course.offer!
u = User.create!(name: "ET Student")
p = u.pseudonyms.create!(unique_id: "et_#{SecureRandom.hex(4)}@example.com", account: Account.default)
course.enroll_student(u, enrollment_state: "active")
a = course.assignments.create!(title: "ET assignment", submission_types: "online_text_entry")
a.publish! if a.respond_to?(:publish!) && !a.published?
a.submit_homework(u, body: "x")
Attachment.create!(context: u, filename: "et.txt", display_name: "et.txt", uploaded_data: StringIO.new("x"), folder: Folder.root_folders(u).first)
Folder.unfiled_folder(u)
ep = u.eportfolios.create!(name: "ET folio")
ep.ensure_defaults
u2 = User.create!(name: "ET Two Files")
p2 = u2.pseudonyms.create!(unique_id: "et2_#{SecureRandom.hex(4)}@example.com", account: Account.default)
course.enroll_student(u2, enrollment_state: "active")
2.times { |i| Attachment.create!(context: u2, filename: "f#{i}.txt", display_name: "f#{i}.txt", uploaded_data: StringIO.new("x"), folder: Folder.root_folders(u2).first) }
Folder.unfiled_folder(u2)
ep2 = u2.eportfolios.create!(name: "ET two")
ep2.ensure_defaults
pages = [["preview one file + submission", "/eportfolios/#{ep.id}?view=preview", "owner", 200],
         ["owner view", "/eportfolios/#{ep.id}", "owner", 200],
         ["preview two files", "/eportfolios/#{ep2.id}?view=preview", "two", 200]]
puts({ owner_p: p.id, two_p: p2.id, pages: }.to_json)
