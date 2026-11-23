# Seeds a rich world of Folders, Attachments, Courses, Groups, Users, Accounts,
# Submissions, ContextModules, UsageRights, and RoleOverrides in canvas_policy_files
# for both the policy differential test and the attachment/folder serializer differential test.
require "fileutils"

Account.delete_all
site_admin = Account.site_admin
root = Account.default
sub = root.sub_accounts.create!(name: "Files Subaccount")

# Feature flags variety
site_admin.enable_feature!(:files_a11y_rewrite)
site_admin.enable_feature!(:files_a11y_folder_duplicates)

# Users
def make_user(name, account)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W+/, '_')}@example.com", account:)
  p.update!(workflow_state: "active")
  u
end

admin = make_user("Root Admin", root)
root.account_users.create!(user: admin)
teacher = make_user("Teacher One", root)
ta = make_user("TA One", root)
student = make_user("Student One", root)
student2 = make_user("Student Two", root)
observer = make_user("Observer One", root)
outsider = make_user("Outsider One", root)

# Role override: strip manage_files_delete from TA on sub-account
ta_role = Role.get_built_in_role("TaEnrollment", root_account_id: root.id)
RoleOverride.manage_role_override(sub, ta_role, "manage_files_delete", enabled: false)

# Courses
c_normal = sub.courses.create!(name: "Normal Course", workflow_state: "available")
c_normal.enroll_teacher(teacher, enrollment_state: "active")
c_normal.enroll_ta(ta, enrollment_state: "active")
c_normal.enroll_student(student, enrollment_state: "active")
c_normal.enroll_student(student2, enrollment_state: "active")
oe = c_normal.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe.update!(associated_user_id: student.id)

c_public = root.courses.create!(name: "Public Course", workflow_state: "available", is_public: true)
c_public.enroll_teacher(teacher, enrollment_state: "active")
c_public.enroll_student(student, enrollment_state: "active")

c_inst = root.courses.create!(name: "Institution Course", workflow_state: "available", is_public_to_auth_users: true)
c_inst.enroll_teacher(teacher, enrollment_state: "active")

c_hidden_tab = root.courses.create!(
  name: "Hidden Files Tab",
  workflow_state: "available"
)
c_hidden_tab.update!(tab_configuration: [{ id: Course::TAB_FILES, hidden: true }])
c_hidden_tab.enroll_teacher(teacher, enrollment_state: "active")
c_hidden_tab.enroll_student(student, enrollment_state: "active")

c_unpub = root.courses.create!(name: "Unpublished Course", workflow_state: "created")
c_unpub.enroll_teacher(teacher, enrollment_state: "active")
c_unpub.enroll_student(student, enrollment_state: "active")

# Group
gc = c_normal.group_categories.create!(name: "Project Groups")
grp = gc.groups.create!(name: "Team Alpha", context: c_normal)
grp.add_user(student)

# Folders across Course, Group, User, Account
f_c_root = Folder.root_folders(c_normal).first
f_c_vis = c_normal.folders.create!(name: "Visible Sub", parent_folder: f_c_root, workflow_state: "visible")
f_c_hid = c_normal.folders.create!(name: "Hidden Sub", parent_folder: f_c_root, workflow_state: "hidden")
f_c_hid_child = c_normal.folders.create!(name: "Child Of Hidden", parent_folder: f_c_hid, workflow_state: "visible")
f_c_locked = c_normal.folders.create!(name: "Locked Sub", parent_folder: f_c_root, workflow_state: "visible", locked: true)
f_c_locked_child = c_normal.folders.create!(name: "Child Of Locked", parent_folder: f_c_locked, workflow_state: "visible")
f_c_future = c_normal.folders.create!(name: "Future Unlock", parent_folder: f_c_root, workflow_state: "visible", unlock_at: 2.days.from_now)
f_c_past = c_normal.folders.create!(name: "Past Lock", parent_folder: f_c_root, workflow_state: "visible", lock_at: 2.days.ago)

f_ht_root = Folder.root_folders(c_hidden_tab).first
f_pub_root = Folder.root_folders(c_public).first
f_inst_root = Folder.root_folders(c_inst).first
f_unpub_root = Folder.root_folders(c_unpub).first

f_grp_root = Folder.root_folders(grp).first
f_grp_sub = grp.folders.create!(name: "Group Docs", parent_folder: f_grp_root, workflow_state: "visible")
f_usr_root = Folder.root_folders(student).first
f_usr_subm = student.submissions_folder(c_normal)
f_acc_root = Folder.root_folders(root).first

# Usage rights
ur_cc = c_normal.usage_rights.create!(use_justification: "creative_commons", license: "cc_by", legal_copyright: "(C) 2026 Canvas Test")
ur_own = c_normal.usage_rights.create!(use_justification: "own_copyright", legal_copyright: "Own Copyright")

# Helper to create an attachment with a real local file
def make_att(context, folder, user, name, content_type, body = "hello world", **attrs)
  a = Attachment.new(
    context:,
    folder:,
    user:,
    filename: name,
    display_name: attrs.delete(:display_name) || name,
    content_type:,
    size: body.bytesize,
    file_state: attrs.delete(:file_state) || "available",
    workflow_state: "processed",
    **attrs
  )
  a.save!
  FileUtils.mkdir_p(File.dirname(a.full_filename))
  File.binwrite(a.full_filename, body)
  a
end

# Attachments across states, folders, visibility levels, content types
a_avail = make_att(c_normal, f_c_vis, teacher, "syllabus.pdf", "application/pdf", "%PDF-1.4 test", usage_rights: ur_cc)
a_hidden = make_att(c_normal, f_c_vis, teacher, "answers.txt", "text/plain", "secret", file_state: "hidden")
a_in_hid = make_att(c_normal, f_c_hid, teacher, "nested_hidden.txt", "text/plain", "nested")
a_locked = make_att(c_normal, f_c_vis, teacher, "locked.txt", "text/plain", "locked", locked: true)
a_in_locked = make_att(c_normal, f_c_locked, teacher, "in_locked.txt", "text/plain", "in locked")
a_future = make_att(c_normal, f_c_vis, teacher, "future.txt", "text/plain", "future", unlock_at: 3.days.from_now)
a_past = make_att(c_normal, f_c_vis, teacher, "past.txt", "text/plain", "past", lock_at: 3.days.ago)
a_public = make_att(c_normal, f_c_vis, teacher, "public_img.png", "image/png", "\x89PNG\r\n\x1a\n", file_state: "public")
a_svg_small = make_att(c_normal, f_c_vis, teacher, "icon.svg", "image/svg+xml", "<svg></svg>", usage_rights: ur_own)
a_svg_big = make_att(c_normal, f_c_vis, teacher, "big.svg", "image/svg+xml", "<svg>" + ("a" * 20_000) + "</svg>")
a_vis_pub = make_att(c_normal, f_c_vis, teacher, "vis_pub.txt", "text/plain", "pub", visibility_level: "public")
a_vis_inst = make_att(c_normal, f_c_vis, teacher, "vis_inst.txt", "text/plain", "inst", visibility_level: "institution")
a_vis_ctx = make_att(c_public, f_pub_root, teacher, "vis_ctx.txt", "text/plain", "ctx", visibility_level: "context")
a_pub_course = make_att(c_public, f_pub_root, teacher, "pub_course.txt", "text/plain", "pub course")
a_inst_course = make_att(c_inst, f_inst_root, teacher, "inst_course.txt", "text/plain", "inst course")
a_unpub_course = make_att(c_unpub, f_unpub_root, teacher, "unpub.txt", "text/plain", "unpub", visibility_level: "public")
a_failed = make_att(c_normal, f_c_vis, teacher, "failed.txt", "text/plain", "err")
AttachmentUploadStatus.create!(attachment: a_failed, error: "virus scan failed")

# Module-locked attachment (unpublished module and future-unlock module)
m_unpub = c_normal.context_modules.create!(name: "Unpub Mod", workflow_state: "unpublished")
a_mod_unpub = make_att(c_normal, f_c_vis, teacher, "mod_unpub.txt", "text/plain", "mod", could_be_locked: true)
m_unpub.add_item(type: "attachment", id: a_mod_unpub.id)

m_future = c_normal.context_modules.create!(name: "Future Mod", workflow_state: "active", unlock_at: 4.days.from_now)
a_mod_future = make_att(c_normal, f_c_vis, teacher, "mod_future.txt", "text/plain", "modf", could_be_locked: true)
m_future.add_item(type: "attachment", id: a_mod_future.id)

# Group, User, Account, and Submission-associated attachments
a_grp = make_att(grp, f_grp_sub, student, "group_notes.txt", "text/plain", "group")
a_usr = make_att(student, f_usr_root, student, "my_doc.txt", "text/plain", "mine")
a_acc = make_att(root, f_acc_root, admin, "logo.png", "image/png", "\x89PNG\r\n\x1a\n")

asgn = c_normal.assignments.create!(title: "HW 1", submission_types: "online_upload", workflow_state: "published")
subm = asgn.submit_homework(student, submission_type: "online_upload", attachments: [
  make_att(student, f_usr_subm, student, "hw1.txt", "text/plain", "my hw")
])
a_subm = Attachment.find(subm.attachment_ids.split(",").first.to_i)
a_subm.associate_with(subm) unless AttachmentAssociation.where(attachment: a_subm, context: subm).exists?

puts({
  users: User.count,
  courses: Course.count,
  groups: Group.count,
  folders: Folder.count,
  attachments: Attachment.count
}.to_json)
