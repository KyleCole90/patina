# frozen_string_literal: true
# Fixture for file_preview's media page (wave 14): a video in a module with a
# must_view requirement, an audio file; students a (Rails) and b (Rust).
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "FP14 Course", account:)
course.offer!
a, a_p = mk("FP14 A")
b, b_p = mk("FP14 B")
t, t_p = mk("FP14 T")
course.enroll_student(a, enrollment_state: "active")
course.enroll_student(b, enrollment_state: "active")
course.enroll_teacher(t, enrollment_state: "active")
video = course.attachments.create!(uploaded_data: StringIO.new("vid"), filename: "clip.mp4", content_type: "video/mp4")
audio = course.attachments.create!(uploaded_data: StringIO.new("aud"), filename: "song.mp3", content_type: "audio/mpeg")
mod = course.context_modules.create!(name: "M")
tag = mod.add_item(type: "attachment", id: video.id)
mod.completion_requirements = { tag.id => { type: "must_view" } }
mod.save!
mine = t.attachments.create!(uploaded_data: StringIO.new("vid"), filename: "mine.mp4", content_type: "video/mp4")
puts({ a_p: a_p.id, b_p: b_p.id, t_p: t_p.id, a: a.id, b: b.id, t: t.id, mod: mod.id,
       video: "/courses/#{course.id}/files/#{video.id}/file_preview",
       audio: "/courses/#{course.id}/files/#{audio.id}/file_preview",
       user_video: "/users/#{t.id}/files/#{mine.id}/file_preview" }.to_json)
