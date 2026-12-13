# frozen_string_literal: true

require "json"
require "stringio"

raise "gate requires slot 13" unless ActiveRecord::Base.connection.current_database == "canvas_test_13"
root = Account.default
make_user = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "w24f#{u.id}@example.com",
                           password: "pass12345", password_confirmation: "pass12345")
  [u, p]
end
admin, ap = make_user.call("Admin")
root.account_users.create!(user: admin)
teacher, tp = make_user.call("Teacher")
student, sp = make_user.call("Student")
other, op = make_user.call("Outsider")
course = Course.create!(name: "Folders", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course2 = Course.create!(name: "Other", account: root, workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
froot = Folder.root_folders(course).first
sub = course.folders.create!(name: "Sub", parent_folder: froot)
child = course.folders.create!(name: "Child", parent_folder: sub)
f2 = Folder.root_folders(course2).first
other_sub = course2.folders.create!(name: "Elsewhere", parent_folder: f2)
file = course.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "a.txt", display_name: "a.txt",
                                  folder: sub, content_type: "text/plain")
uroot = Folder.root_folders(teacher).first
make_file = lambda do |ctx, name, folder = nil|
  ctx.attachments.create!(uploaded_data: StringIO.new("data #{name}"), filename: name, display_name: name,
                          folder: folder || Folder.root_folders(ctx).first, content_type: "text/plain")
end
replaceable = make_file.call(course, "replace.txt")
user_file = make_file.call(student, "mine.txt")
bp = Course.create!(name: "Blueprint", account: root, workflow_state: "available")
template = MasterCourses::MasterTemplate.set_as_master_course(bp)
template.add_child_course!(course)
bp_file = make_file.call(bp, "bp.txt")
tag = template.master_content_tags.create!(content: bp_file, restrictions: { content: true })
locked_child = make_file.call(course, "bp-locked.txt")
locked_child.update_columns(migration_id: tag.migration_id)
bp_file2 = make_file.call(bp, "bp2.txt")
tag2 = template.master_content_tags.create!(content: bp_file2, restrictions: {})
free_child = make_file.call(course, "bp-free.txt")
free_child.update_columns(migration_id: tag2.migration_id)
group = course.groups.create!(name: "Team")
group.add_user(student)
gcourse = Course.create!(name: "Hidden files", account: root, workflow_state: "available")
gcourse.enroll_student(student, enrollment_state: "active")
gcourse.update!(tab_configuration: [{ id: Course::TAB_FILES, hidden: true }])
hgroup = gcourse.groups.create!(name: "Hidden")
hgroup.add_user(student)
gone = course.attachments.create!(uploaded_data: StringIO.new("bye"), filename: "gone.txt", display_name: "gone.txt",
                                  folder: froot, content_type: "text/plain", user: teacher)
gone.destroy
gone_img = course.attachments.create!(uploaded_data: StringIO.new("img"), filename: "gone.png", display_name: "gone.png",
                                      folder: froot, content_type: "image/png", user: teacher)
gone_img.destroy
ggone = group.attachments.create!(uploaded_data: StringIO.new("g"), filename: "g.txt", display_name: "g.txt",
                                  content_type: "text/plain", user: student)
ggone.destroy
merged_from, = make_user.call("Merged away")
merged_to, = make_user.call("Merged into")
mfile = merged_from.attachments.create!(uploaded_data: StringIO.new("m"), filename: "m.txt", display_name: "m.txt",
                                        content_type: "text/plain")
UserMerge.from(merged_from).into(merged_to)
mk_cm = lambda do |type|
  cm = course.content_migrations.create!(user: teacher, migration_type: "common_cartridge_importer", workflow_state: "created")
  cm.update_columns(migration_type: type)
  cm
end
cm_bogus = mk_cm.call("bogus_importer")
cm_nil = mk_cm.call(nil)
cm_plain = mk_cm.call("common_cartridge_importer")
cm_gone = mk_cm.call("common_cartridge_importer")
ov = Attachment.create!(context: cm_gone, uploaded_data: StringIO.new("{}"), filename: "overview.json",
                       display_name: "overview.json", content_type: "application/json")
File.delete(ov.full_filename) if File.exist?(ov.full_filename)
cm_gone.update_columns(overview_attachment_id: ov.id)
course.assessment_question_banks.create!(title: "Bank B")
course.assessment_question_banks.create!(title: "Bank A")
qcourse = Course.create!(name: "Quizzes next", account: root, workflow_state: "available")
qcourse.enroll_teacher(teacher, enrollment_state: "active")
qcourse.enable_feature!(:quizzes_next)
root.enable_feature!(:newquizzes_on_quiz_page)
quiz = qcourse.quizzes.create!(title: "Old quiz")
fgroup = qcourse.assignment_groups.create!(name: "Retry group")
failed_asg = qcourse.assignments.create!(title: "Failed", assignment_group: fgroup)
failed_asg.update_columns(position: 7)
["beta", "Ätool", "alpha-2", "Alpha"].each_with_index do |name, i|
  settings = { migration_selection: { url: "http://tool.example.com/#{i}" } }
  settings[:migration_selection][:labels] = { "en" => "Label #{name}", "fr" => "Étiquette" } if i.zero?
  course.context_external_tools.create!(name:, consumer_key: "k", shared_secret: "s",
                                        url: "http://tool.example.com/#{i}", settings:)
end
root2 = Account.create!(name: "Other root")
xcourse = Course.create!(name: "Cross root", account: root2, workflow_state: "available")
# a root account's `associated_courses` is its own courses; a sub-account's
# follows course_account_associations, so it can name a cross-root course
sub = root.sub_accounts.create!(name: "Blueprint sub")
bp_sub = Course.create!(name: "Sub blueprint", account: sub, workflow_state: "available")
MasterCourses::MasterTemplate.set_as_master_course(bp_sub)
CourseAccountAssociation.create!(course: xcourse, account: sub, depth: 1, root_account_id: root2.id)
puts({ bp: bp.id, bp_sub: bp_sub.id, xcourse: xcourse.id, cm_bogus: cm_bogus.id, cm_nil: cm_nil.id, cm_plain: cm_plain.id, cm_gone: cm_gone.id,
       qcourse: qcourse.id, quiz: quiz.id, failed_asg: failed_asg.id, gone: gone.id, gone_img: gone_img.id, ggone: ggone.id, merged_from: merged_from.id, mfile: mfile.id,
       group: group.id, hgroup: hgroup.id, root: root.id, course: course.id, course2: course2.id, admin_p: ap.id, teacher_p: tp.id, student_p: sp.id,
       other_p: op.id, teacher: teacher.id, froot: froot.id, sub: sub.id, child: child.id, f2: f2.id,
       other_sub: other_sub.id, file: file.id, uroot: uroot.id,
       replaceable: replaceable.id, user_file: user_file.id, student: student.id, locked_child: locked_child.id,
       free_child: free_child.id }.to_json)
