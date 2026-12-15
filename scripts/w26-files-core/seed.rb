# frozen_string_literal: true

# Gate 1 seed for the Kaltura-configured media paths (slot 6, fake-kaltura-6).
raise "gate requires slot 6" unless ActiveRecord::Base.connection.current_database == "canvas_test_6"
root = Account.default
PluginSetting.where(name: "kaltura").delete_all
PluginSetting.create!("name" => "kaltura", settings: {
                        "partner_id" => "1234", "subpartner_id" => "123400", "domain" => "fake-kaltura-6:8080",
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
assignment = course.assignments.create!(name: "My Files", submission_types: "online_upload", workflow_state: "published", points_possible: 5)
assignment.find_or_create_submission(student).update_column(:lti_id, SecureRandom.uuid)
file = student.attachments.create!(uploaded_data: StringIO.new("my paper"), filename: "paper.txt", display_name: "My paper.txt",
                                   content_type: "text/plain", folder: Folder.root_folders(student).first, user: student)
root.enable_feature!(:rce_asr_captioning_improvements)
Account.site_admin.enable_feature!(:authenticated_iframe_content)
ids = %w[e_ready e_dl e_none e_conv]
MediaTrack.where(media_object_id: MediaObject.where(media_id: ids).select(:id)).delete_all
MediaObject.where(media_id: ids).delete_all
Attachment.where(media_entry_id: ids).update_all(media_entry_id: nil)
mo = MediaObject.create!(media_id: "e_ready", media_type: "video", title: "Test video", context: course, user: teacher,
                         viewer_restrictions: { show_rolling_transcript: true })
mo.attachment.update_columns(file_state: "available", workflow_state: "processed")
track = mo.media_tracks.create!(kind: "subtitles", locale: "en", content: "WEBVTT", user: teacher)
token = teacher.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "files-core")
group = course.groups.create!(name: "Files group")
group.add_user(student)
folder = Folder.root_folders(course).first
source = course.folders.create!(name: "Source", parent_folder: folder)
bank = course.assessment_question_banks.create!(title: "Bank")
aq = bank.assessment_questions.create!(question_data: { question_type: "essay_question", question_text: "q" })
make_file = lambda do |context, name|
  context.attachments.create!(uploaded_data: StringIO.new("plain"), filename: name, display_name: name,
                              content_type: "text/plain", user: teacher)
end
question_file = make_file.call(aq, "question.txt")
deleted = make_file.call(aq, "deleted.txt")
deleted.update_column(:file_state, "deleted")
plain = make_file.call(course, "note.txt")
plain.update_column(:folder_id, folder.id)
locked = make_file.call(course, "locked.txt")
locked.update_columns(locked: true, folder_id: folder.id)
thumbnail = plain.thumbnails.build(filename: "missing.jpg", content_type: "image/jpeg", size: 50)
thumbnail.save!(validate: false)
pending = make_file.call(aq, "pending.txt")
pending.update_column(:file_state, "deleted")
blueprint = Course.create!(name: "Blueprint", account: root, workflow_state: "available")
blueprint.enroll_teacher(teacher, enrollment_state: "active")
template = MasterCourses::MasterTemplate.set_as_master_course(blueprint)
bp_file = make_file.call(blueprint, "blueprint.txt")
template.master_content_tags.create!(content: bp_file, restrictions: { content: "locked", settings: false })
locations = {}
if defined?(LOCATION_GATE)
  root.enable_feature!(:file_association_access)
  root.enable_feature!(:file_association_access_conversation)
  conv = Conversation.initiate([teacher, student], true, context_type: "Course", context_id: course.id, subject: "Question")
  conv.conversation_participants.find_by!(user_id: student.id).add_message("Read this")
  message = conv.conversation_messages.last
  message.update_column(:root_account_ids, root.id.to_s)
  event = course.calendar_events.create!(title: "Event", start_at: Time.utc(2026, 5, 5))
  page = course.wiki_pages.create!(title: "Public page", body: "Read", workflow_state: "active")
  outcome = course.created_learning_outcomes.create!(short_description: "Outcome")
  notification = AccountNotification.create!(account: root, user: teacher, subject: "Notice", message: "Read",
                                              icon: "warning", start_at: Time.utc(2026, 5, 1), end_at: Time.utc(2026, 5, 10))
  [event, page, message, outcome, course.root_outcome_group, notification].each do |obj|
    AttachmentAssociation.create!(attachment: file, context: obj, user: student, root_account_id: root.id)
    locations[obj.class.name.underscore] = obj.id
  end
else
  root.disable_feature!(:file_association_access)
end
Delayed::Job.delete_all
puts({ root: root.id, course: course.id, teacher: teacher.id, teacher_p: tp.id, student_p: sp.id, other_p: op.id,
       locations:, bp_file: bp_file.id, token: token.full_token, group: group.id, folder: folder.id, source: source.id, aq: aq.id,
       question_file: question_file.id, deleted: deleted.id, plain: plain.id, locked: locked.id,
       thumbnail: thumbnail.id, pending: pending.id, uuid: pending.uuid,
       etag: Digest::MD5.hexdigest(track.cache_key_with_version),
       attachment: mo.attachment_id, track: track.id, assignment: assignment.id, file: file.id }.to_json)
