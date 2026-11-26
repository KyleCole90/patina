# frozen_string_literal: true
# Fixture data for files-smalls gate 1 on the current test DB.

require "json"

Account.site_admin.enable_feature!(:instui_for_import_page)
account = Account.default
course = Course.create!(name: "Import <Course>", account: account)
course.offer!
empty = Course.create!(name: "Import Empty", account: account)

def make_user(name)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end

teacher, teacher_p = make_user("Imp Teacher")
student, student_p = make_user("Imp Student")
admin, admin_p = make_user("Imp Admin")
_outsider, outsider_p = make_user("Imp Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
empty.enroll_teacher(teacher, enrollment_state: "active")
account.account_users.create!(user: admin)

root = Folder.root_folders(course).first
sub = root.sub_folders.create!(name: "B <sub>", context: course)
sub.sub_folders.create!(name: "deep", context: course)
root.sub_folders.create!(name: "A first", context: course)
dated = Course.create!(name: "Import Dated", account: account, start_at: Time.utc(2026, 1, 5, 14, 0), conclude_at: Time.utc(2027, 5, 9, 9, 30))
dated.enroll_teacher(teacher, enrollment_state: "active")
banked = Course.create!(name: "Import Banked", account: account)
banked.enroll_teacher(teacher, enrollment_state: "active")
banked.assessment_question_banks.create!(title: "Bank 1")

def att(course, folder, name, ct, extra = {})
  a = course.attachments.create!({ uploaded_data: StringIO.new("hello #{name}"), filename: name, display_name: name, content_type: ct, folder: folder }.merge(extra))
  a.update_columns(content_type: ct)
  a.id
end
txt = att(course, root, "notes.txt", "text/plain")
pdf = att(course, root, "doc.pdf", "application/pdf")
img = att(course, root, "pic.png", "image/png")
htm = att(course, root, "page.html", "text/html")
bin = att(course, root, "blob.bin", "application/octet-stream")
locked = att(course, root, "locked.txt", "text/plain", locked: true)

overview_json = {
  course: { title: "Src", syllabus_body: "<p>hi</p>" },
  modules: [
    {
      migration_id: "I_00000",
      title: "Unit 1",
      item_count: 2,
      submodules: [
        { migration_id: "I_00001", title: "Sub 1", item_count: 1 }
      ]
    }
  ],
  assignment_groups: [
    { migration_id: "ag1", title: "HW" }
  ],
  assignments: [
    { migration_id: "a1", title: "HW 1", assignment_group_migration_id: "ag1", quiz_migration_id: "q1" },
    { migration_id: "a2", title: "Loose" }
  ],
  discussion_topics: [
    { migration_id: "d1", title: "Disc 1", assignment_migration_id: "a1" },
    { migration_id: "ann1", title: "Ann 1", type: "announcement" }
  ],
  learning_outcome_groups: [
    { migration_id: "og1", title: "Group 1", child_groups: [] }
  ],
  learning_outcomes: [
    { migration_id: "o1", title: "Outcome 1", parent_migration_id: "og1" },
    { migration_id: "o2", title: "Top Outcome" }
  ],
  attachments: [
    { migration_id: "f1", path_name: "course files/docs/a.txt", file_name: "a.txt" },
    { migration_id: "f2", path_name: "course files/docs/b.txt", file_name: "b.txt" }
  ]
}.to_json
cm = course.content_migrations.create!(
  migration_type: "canvas_cartridge_importer",
  user: teacher,
  workflow_state: "exported",
  migration_settings: { import_immediately: false }
)
ov_att = Attachment.create!(
  context: cm,
  uploaded_data: StringIO.new(overview_json),
  filename: "overview.json",
  display_name: "overview.json",
  content_type: "application/json"
)
cm.update_columns(overview_attachment_id: ov_att.id)

puts({ dated: dated.id, txt: txt, pdf: pdf, img: img, htm: htm, bin: bin, locked: locked, cm_ov: cm.id, course: course.id, empty: empty.id, banked: banked.id, teacher_p: teacher_p.id, teacher: teacher.id, student_p: student_p.id, admin_p: admin_p.id, outsider_p: outsider_p.id }.to_json)
