# Seeds canvas_test_$SLOT for gate 1 of wave 11 target 3 (submission_comments, trailing slash, media comment, provisional, rubric_assessment).
require "json"
tag = "w11c#{Time.now.to_i}#{rand(1000)}"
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

  c = Course.create!(account: root, name: "W11C #{side}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")

  asg = c.assignments.create!(title: "cmt_asg", points_possible: 12, grading_type: "points", submission_types: "online_text_entry")
  sub = asg.submit_homework(student, submission_type: "online_text_entry", body: "hello")
  c_draft_edit = sub.add_comment(author: teacher, comment: "draft1", draft_comment: true)
  c_draft_pub = sub.add_comment(author: teacher, comment: "draft2", draft_comment: true)
  c_del_post = sub.add_comment(author: teacher, comment: "del_post")
  c_del_http = sub.add_comment(author: teacher, comment: "del_http")
  c_refused = sub.add_comment(author: teacher, comment: "cant_touch")

  # Media comment object
  MediaObject.create!(media_id: "mc_#{tag}_#{side}", media_type: "audio", user: teacher, context: teacher)
  media_asg = c.assignments.create!(title: "mc_asg", points_possible: 12, grading_type: "points")

  # Moderated assignment for provisional grading
  mod_asg = c.assignments.create!(
    title: "mod_asg",
    points_possible: 100,
    grading_type: "points",
    submission_types: "online_text_entry",
    moderated_grading: true,
    grader_count: 2,
    final_grader: teacher
  )
  mod_asg.submit_homework(student, submission_type: "online_text_entry", body: "mod work")

  # Rubric assignment (active + soft-deleted) for submissions_api#update rubric_assessment
  rub_data = [
    { id: "crit1", description: "Quality", points: 10, ratings: [
      { id: "rat1", description: "Full", points: 10 },
      { id: "rat2", description: "B", points: 7 },
      { id: "rat3", description: "None", points: 0 }
    ] },
    { id: "crit2", description: "Effort", points: 2, ratings: [
      { id: "rat4", description: "Pass", points: 2 },
      { id: "rat5", description: "Fail", points: 0 }
    ] }
  ]
  rubric = Rubric.create!(context: c, user: teacher, title: "W11Rubric", points_possible: 12, data: rub_data)
  rub_asg = c.assignments.create!(title: "rub_asg", points_possible: 12, grading_type: "points")
  rub_asg.create_rubric_association!(rubric:, purpose: "grading", use_for_grading: true, context: c)
  rub_del_asg = c.assignments.create!(title: "rub_del_asg", points_possible: 12, grading_type: "points")
  ra_del = rub_del_asg.create_rubric_association!(rubric:, purpose: "grading", use_for_grading: true, context: c)
  ra_del.destroy

  # Comment file attachments (allowed teacher file on assignment + refused student file on course)
  att_ok = Attachment.create!(context: asg, user: teacher, display_name: "note.txt", filename: "note.txt", content_type: "text/plain", uploaded_data: StringIO.new("note"), workflow_state: "active")
  att_bad = Attachment.create!(context: c, user: student, display_name: "other.txt", filename: "other.txt", content_type: "text/plain", uploaded_data: StringIO.new("other"), workflow_state: "active")

  out[side] = {
    course: c.id,
    asg: asg.id,
    media_asg: media_asg.id,
    media_id: "mc_#{tag}_#{side}",
    mod_asg: mod_asg.id,
    rub_asg: rub_asg.id,
    rub_del_asg: rub_del_asg.id,
    att_ok: att_ok.id,
    att_bad: att_bad.id,
    teacher: teacher.id,
    student: student.id,
    student2: student2.id,
    c_draft_edit: c_draft_edit.id,
    c_draft_pub: c_draft_pub.id,
    c_del_post: c_del_post.id,
    c_del_http: c_del_http.id,
    c_refused: c_refused.id,
    ttok:, stok:, stok2:,
    tlogin: "#{tag}_#{side}teach",
    slogin: "#{tag}_#{side}stud"
  }
end
Rails.cache.clear
puts "SEED " + out.to_json
