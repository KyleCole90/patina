# Builds a rich world of accounts, courses, groups, wikis, wiki pages,
# roles, overrides, and users to test Wiki and WikiPage policies against Rails.

root = Account.default
sub = Account.create!(name: "Sub", parent_account: root, root_account: root)
site_admin = Account.site_admin

# Users across roles
u_admin = User.create!(name: "Root Admin")
u_teacher = User.create!(name: "Teacher")
u_ta = User.create!(name: "TA")
u_designer = User.create!(name: "Designer")
u_student = User.create!(name: "Student")
u_student2 = User.create!(name: "Student 2")
u_observer = User.create!(name: "Observer")
u_outsider = User.create!(name: "Outsider")
u_deleted = User.create!(name: "Deleted User")
u_deleted.destroy!

admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
root.account_users.create!(user: u_admin, role: admin_role)

# Custom role with manage_wiki_update disabled
no_update_role = Role.create!(name: "NoWikiUpdate", base_role_type: "TeacherEnrollment", account: root, root_account: root)
RoleOverride.create!(permission: "manage_wiki_update", enabled: false, role: no_update_role, account: root)
RoleOverride.create!(permission: "manage_wiki_delete", enabled: false, role: no_update_role, account: root)
u_limited_teacher = User.create!(name: "Limited Teacher")

# Course 1: available, default teachers-only wiki
c1 = Course.create!(name: "Course 1", account: root, root_account: root, workflow_state: "available")
c1.enroll_teacher(u_teacher, enrollment_state: "active")
c1.enroll_ta(u_ta, enrollment_state: "active")
c1.enroll_user(u_designer, "DesignerEnrollment", enrollment_state: "active")
c1.enroll_user(u_limited_teacher, "TeacherEnrollment", enrollment_state: "active", role: no_update_role)
c1.enroll_student(u_student, enrollment_state: "active")
c1.enroll_student(u_student2, enrollment_state: "completed")
c1.enroll_user(u_observer, "ObserverEnrollment", enrollment_state: "active")

# Course 2: available, allow_student_wiki_edits + default_wiki_editing_roles="teachers,students"
c2 = Course.create!(
  name: "Course 2",
  account: sub,
  root_account: root,
  workflow_state: "available",
  default_wiki_editing_roles: "teachers,students",
  is_public: true
)
c2.enroll_teacher(u_teacher, enrollment_state: "active")
c2.enroll_student(u_student, enrollment_state: "active")
c2.enroll_user(u_limited_teacher, "TeacherEnrollment", enrollment_state: "active", role: no_update_role)

# Course 3: completed course
c3 = Course.create!(name: "Course 3 Completed", account: root, root_account: root, workflow_state: "completed", default_wiki_editing_roles: "teachers,students")
c3.enroll_teacher(u_teacher, enrollment_state: "active")
c3.enroll_student(u_student, enrollment_state: "active")

# Course 4: unpublished (created) course
c4 = Course.create!(name: "Course 4 Draft", account: root, root_account: root, workflow_state: "created")
c4.enroll_teacher(u_teacher, enrollment_state: "active")
c4.enroll_student(u_student, enrollment_state: "active")

# Group 1: collaborative group in Course 1
g1 = c1.groups.create!(name: "Group 1", root_account: root, account: root)
g1.add_user(u_student)
g1.add_user(u_outsider) # not in course

# Group 2: account-level group
g2 = root.groups.create!(name: "Account Group", root_account: root)
g2.add_user(u_student)

# Pages in c1
c1.wiki_pages.create!(title: "Active Teachers", body: "body", workflow_state: "active", editing_roles: "teachers")
c1.wiki_pages.create!(title: "Unpublished Teachers", body: "body", workflow_state: "unpublished", editing_roles: "teachers")
c1.wiki_pages.create!(title: "Active Students", body: "body", workflow_state: "active", editing_roles: "teachers,students")
c1.wiki_pages.create!(title: "Active Public", body: "body", workflow_state: "active", editing_roles: "public")
c1.wiki_pages.create!(title: "Active Members", body: "body", workflow_state: "active", editing_roles: "members")
c1.wiki_pages.create!(title: "Locked Future", body: "body", workflow_state: "active", editing_roles: "teachers,students", unlock_at: 2.days.from_now)
c1.wiki_pages.create!(title: "Locked Past", body: "body", workflow_state: "active", editing_roles: "teachers,students", lock_at: 2.days.ago)
deleted_p = c1.wiki_pages.create!(title: "Deleted Page", body: "body", workflow_state: "active")
deleted_p.destroy!

# Page with adhoc override unlocking for u_student
ov_page = c1.wiki_pages.create!(title: "Override Page", body: "body", workflow_state: "active", editing_roles: "teachers,students", unlock_at: 2.days.from_now)
ov = ov_page.assignment_overrides.create!(set_type: "ADHOC", title: "For student", unlock_at: 1.day.ago, unlock_at_overridden: true)
ov.assignment_override_students.create!(user: u_student)

# Pages in c2, c3, c4
c2.wiki_pages.create!(title: "C2 Default Roles", body: "body", workflow_state: "active")
c2.wiki_pages.create!(title: "C2 Unpublished", body: "body", workflow_state: "unpublished")
c3.wiki_pages.create!(title: "C3 Completed", body: "body", workflow_state: "active", editing_roles: "teachers,students")
c4.wiki_pages.create!(title: "C4 Draft", body: "body", workflow_state: "active")

# Pages in g1, g2
g1.wiki_pages.create!(title: "G1 Active", body: "body", workflow_state: "active")
g1.wiki_pages.create!(title: "G1 Unpublished", body: "body", workflow_state: "unpublished")
g2.wiki_pages.create!(title: "G2 Active", body: "body", workflow_state: "active")

# Module progression locks in c1 (prerequisites, sequential progress, unpublished, unlock_at)
u_student_done = User.create!(name: "Student Done")
c1.enroll_student(u_student_done, enrollment_state: "active")

m_prereq = c1.context_modules.create!(name: "Prereq Module", workflow_state: "active")
p_prereq = c1.wiki_pages.create!(title: "Prereq Page", body: "body", workflow_state: "active", editing_roles: "teachers,students")
t_prereq = m_prereq.add_item(type: "wiki_page", id: p_prereq.id)
m_prereq.completion_requirements = { t_prereq.id => { type: "must_mark_done" } }
m_prereq.save!

m_dep = c1.context_modules.create!(name: "Dependent Module", workflow_state: "active")
m_dep.prerequisites = "module_#{m_prereq.id}"
m_dep.save!
p_dep = c1.wiki_pages.create!(title: "Dependent Page", body: "body", workflow_state: "active", editing_roles: "teachers,students")
m_dep.add_item(type: "wiki_page", id: p_dep.id)

m_seq = c1.context_modules.create!(name: "Sequential Module", workflow_state: "active", require_sequential_progress: true)
p_seq1 = c1.wiki_pages.create!(title: "Seq Page 1", body: "body", workflow_state: "active", editing_roles: "teachers,students")
p_seq2 = c1.wiki_pages.create!(title: "Seq Page 2", body: "body", workflow_state: "active", editing_roles: "teachers,students")
t_seq1 = m_seq.add_item(type: "wiki_page", id: p_seq1.id)
m_seq.add_item(type: "wiki_page", id: p_seq2.id)
m_seq.completion_requirements = { t_seq1.id => { type: "must_mark_done" } }
m_seq.save!

m_unpub = c1.context_modules.create!(name: "Unpub Module", workflow_state: "unpublished")
p_unpub_mod = c1.wiki_pages.create!(title: "Unpub Mod Page", body: "body", workflow_state: "active", editing_roles: "teachers,students")
m_unpub.add_item(type: "wiki_page", id: p_unpub_mod.id)

m_future = c1.context_modules.create!(name: "Future Module", workflow_state: "active", unlock_at: 2.days.from_now)
p_future_mod = c1.wiki_pages.create!(title: "Future Mod Page", body: "body", workflow_state: "active", editing_roles: "teachers,students")
m_future.add_item(type: "wiki_page", id: p_future_mod.id)

# Evaluate progressions: u_student has nothing done, u_student_done completed m_prereq & t_seq1
m_prereq.evaluate_for(u_student)
m_dep.evaluate_for(u_student)
m_seq.evaluate_for(u_student)

m_prereq.update_for(u_student_done, :done, t_prereq)
m_prereq.evaluate_for(u_student_done)
m_dep.evaluate_for(u_student_done)
m_seq.update_for(u_student_done, :done, t_seq1)
m_seq.evaluate_for(u_student_done)

puts "Built wiki policy world: #{Wiki.count} wikis, #{WikiPage.count} wiki_pages, #{User.count} users"
