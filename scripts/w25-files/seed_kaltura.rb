# frozen_string_literal: true

# Gate 1 seed for the Kaltura-configured media paths (slot 7, fake-kaltura-7).
raise "gate requires slot 7" unless ActiveRecord::Base.connection.current_database == "canvas_test_7"
root = Account.default
PluginSetting.where(name: "kaltura").delete_all
PluginSetting.create!("name" => "kaltura", settings: {
                        "partner_id" => "1234", "subpartner_id" => "123400", "domain" => "fake-kaltura-7:8080",
                        "resource_domain" => "kaltura.example.com", "rtmp_domain" => "rtmp.example.com", "protocol" => "http",
                        "secret_key" => "sek", "user_secret_key" => "usk", "player_ui_conf" => "11", "kcw_ui_conf" => "12",
                        "upload_ui_conf" => "13", "js_uploader" => "yes"
                      })
make_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "w25k#{u.id}@example.com",
                           password: "pass12345", password_confirmation: "pass12345")
  [u, p]
end
teacher, tp = make_user.call("KTeacher")
student, sp = make_user.call("KStudent")
other, op = make_user.call("KOther")
course = Course.create!(name: "Kaltura", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
# a rerun: detach the last run's media rows so `create_attachment` runs again
ids = %w[e_ready e_conv e_none e_dl e_err e_ready_r e_lone]
MediaTrack.where(media_object_id: MediaObject.where(media_id: ids).select(:id)).delete_all
MediaObject.where(media_id: ids).delete_all
Attachment.where(media_entry_id: ids).update_all(media_entry_id: nil)
mos = {}
%w[e_ready e_conv e_none e_dl e_err].each do |mid|
  mo = MediaObject.create!(media_id: mid, media_type: "video", title: "T #{mid}", context: course, user: teacher)
  mos[mid] = mo
end
mos["e_ready"].media_tracks.create!(kind: "subtitles", locale: "en", content: "WEBVTT", user: teacher)
mos["e_ready"].media_tracks.create!(kind: "captions", locale: "fr", content: "WEBVTT", user: teacher)
rolling = MediaObject.create!(media_id: "e_ready_r", media_type: "video", title: "Rolling", context: course, user: teacher,
                              viewer_restrictions: { show_rolling_transcript: true })
root.enable_feature!(:rce_asr_captioning_improvements)
mos.each_value { |m| m.attachment.update_columns(file_state: "available", workflow_state: "processed") }
rolling.attachment.update_columns(file_state: "available", workflow_state: "processed")
# an attachment whose media object doesn't exist yet
lone = course.attachments.create!(uploaded_data: StringIO.new("vid"), filename: "lone.mp4", display_name: "lone.mp4",
                                  content_type: "video/mp4", folder: Folder.root_folders(course).first)
lone.update_columns(media_entry_id: "e_lone")
Delayed::Job.delete_all
puts({ root: root.id, course: course.id, teacher: teacher.id, teacher_p: tp.id, student_p: sp.id, other_p: op.id,
       **mos.transform_values { |m| m.attachment_id }.transform_keys { |k| "att_#{k}" },
       att_rolling: rolling.attachment_id, att_lone: lone.id,
       track_en: mos["e_ready"].media_tracks.find_by(locale: "en").id }.to_json)
