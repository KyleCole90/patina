# frozen_string_literal: true
# Fixture: a course created with a syllabus linking a course file and the
# admin's own file (LinkedAttachmentHandler on a new Course, wave 14).
require "json"
account = Account.default
account.enable_feature!(:allow_attachment_association_creation)
admin = User.create!(name: "CC14 Admin")
admin_p = admin.pseudonyms.create!(unique_id: "cc14_#{SecureRandom.hex(4)}@example.com", account:)
account.account_users.create!(user: admin)
src = Course.create!(name: "CC14 Source", account:)
src.enroll_teacher(admin, enrollment_state: "active")
cf = src.attachments.create!(uploaded_data: StringIO.new("c"), filename: "c.txt", content_type: "text/plain")
uf = admin.attachments.create!(uploaded_data: StringIO.new("u"), filename: "u.txt", content_type: "text/plain")
html = %(<p><a href="/courses/#{src.id}/files/#{cf.id}/download">c</a> <a href="/users/#{admin.id}/files/#{uf.id}/download">u</a></p>)
puts({ admin_p: admin_p.id, account: account.id, html:, cf: cf.id, uf: uf.id }.to_json)
