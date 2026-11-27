# Seeds canvas_test_$SLOT for gate 1 of wave 11 target 2 (submissions#create API & web).
require "json"
tag = "w11sub#{Time.now.to_i}#{rand(1000)}"
root = Account.default
Account.site_admin
Rails.cache.clear
b = DeveloperKey.default.developer_key_account_bindings.find_or_initialize_by(account: root)
b.update!(workflow_state: "on")

def mk(root, tag, name)
  u = User.create!(name:, short_name: name, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{tag}_#{name}", password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

out = {}
%w[rails rust].each do |side|
  teacher, ttok = mk(root, tag, "#{side}teach")
  student, stok = mk(root, tag, "#{side}stud")
  student2, stok2 = mk(root, tag, "#{side}stud2")

  c = Course.create!(account: root, name: "W11Sub #{side}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")
  sec = c.default_section

  url_asg = c.assignments.create!(title: "url_asg", points_possible: 12, submission_types: "online_url")
  text_asg = c.assignments.create!(title: "text_asg", points_possible: 12, submission_types: "online_text_entry")
  upload_asg = c.assignments.create!(title: "upload_asg", points_possible: 12, submission_types: "online_upload")
  media_asg = c.assignments.create!(title: "media_asg", points_possible: 12, submission_types: "media_recording")
  MediaObject.create!(media_id: "m_#{tag}_#{side}", media_type: "audio", user: student, context: student)

  ann_att = Attachment.create!(context: c, filename: "ann.pdf", display_name: "ann.pdf", content_type: "application/pdf", file_state: "available", size: 10)
  ann_asg = c.assignments.create!(title: "ann_asg", points_possible: 12, submission_types: "student_annotation", annotatable_attachment_id: ann_att.id)

  # Attachments for online_upload
  att_sub_folder = Attachment.create!(
    context: student,
    user: student,
    folder: student.submissions_folder(c),
    filename: "in_sub.txt",
    display_name: "in_sub.txt",
    content_type: "text/plain",
    file_state: "available",
    size: 5
  )
  att_unfiled = Attachment.create!(
    context: student,
    user: student,
    filename: "unfiled.txt",
    display_name: "unfiled.txt",
    content_type: "text/plain",
    file_state: "available",
    size: 5
  )
  att_other = Attachment.create!(
    context: c,
    filename: "course_file.txt",
    display_name: "course_file.txt",
    content_type: "text/plain",
    file_state: "available",
    size: 5
  )

  # Group assignment
  gcat = c.group_categories.create!(name: "SG #{side}")
  grp = c.groups.create!(name: "SG1", group_category: gcat, context: c)
  grp.add_user(student, "accepted")
  grp.add_user(student2, "accepted")
  grp_asg = c.assignments.create!(title: "grp_asg", points_possible: 10, submission_types: "online_url", group_category: gcat)
  grp_upload_asg = c.assignments.create!(title: "grp_up_asg", points_possible: 10, submission_types: "online_upload", group_category: gcat)
  att_grp_web = Attachment.create!(
    context: student,
    user: student,
    filename: "grp_file.pdf",
    display_name: "grp_file.pdf",
    content_type: "application/pdf",
    file_state: "available",
    size: 12
  )

  # Late assignment for web tardiness check
  late_asg = c.assignments.create!(title: "late_asg", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.ago)

  out[side] = {
    course: c.id,
    section: sec.id,
    teacher: teacher.id,
    student: student.id,
    student2: student2.id,
    url_asg: url_asg.id,
    text_asg: text_asg.id,
    upload_asg: upload_asg.id,
    media_asg: media_asg.id,
    media_id: "m_#{tag}_#{side}",
    ann_asg: ann_asg.id,
    ann_att: ann_att.id,
    att_sub_folder: att_sub_folder.id,
    att_unfiled: att_unfiled.id,
    att_other: att_other.id,
    grp_asg: grp_asg.id,
    grp_upload_asg: grp_upload_asg.id,
    att_grp_web: att_grp_web.id,
    late_asg: late_asg.id,
    ttok:, stok:, stok2:,
    slogin: "#{tag}_#{side}stud",
    tlogin: "#{tag}_#{side}teach"
  }
end
Rails.cache.clear
puts "SEED " + out.to_json
