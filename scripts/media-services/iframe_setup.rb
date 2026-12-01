# frozen_string_literal: true
# Fixture for media_attachments_iframe and media_attachments/:id/info (w16).
require "json"
tag = SecureRandom.hex(4)
t = User.create!(name: "MS16 Teacher")
tp = t.pseudonyms.create!(unique_id: "ms16t_#{tag}@example.com", account: Account.default)
o = User.create!(name: "MS16 Outsider")
op = o.pseudonyms.create!(unique_id: "ms16o_#{tag}@example.com", account: Account.default)
c = Course.create!(name: "MS16", account: Account.default)
c.offer!
c.enroll_teacher(t, enrollment_state: "active")
folder = Folder.root_folders(c).first
a = c.attachments.create!(uploaded_data: StringIO.new("x"), filename: "lecture.mp4",
                          display_name: "lecture.mp4", folder:, media_entry_id: "ms16_#{tag}")
MediaObject.create!(attachment: a, media_id: "ms16_#{tag}", title: "lecture.mp4",
                    media_type: "video/mp4", viewer_restrictions: { show_rolling_transcript: true })
plain = c.attachments.create!(uploaded_data: StringIO.new("y"), filename: "doc.txt", folder:)
tok = t.access_tokens.create!(purpose: "ms16").full_token
puts({ user_id: t.id, token: tok, user_p: tp.id, outsider_p: op.id, course: c.id, att: a.id, plain: plain.id }.to_json)
