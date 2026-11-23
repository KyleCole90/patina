# frozen_string_literal: true

# Seeds a world covering ContextModule and ContentTag policy rules across
# roles, workflow states, public/private courses, concluded courses,
# granular manage_course_content_* role overrides, and account/course/other tags.

seed = Integer(ENV.fetch("POLICY_SEED", "4242"))
srand(seed)

site_admin = Account.site_admin
root = Account.create!(name: "Modules Root")
sub = Account.create!(name: "Modules Sub", parent_account: root, root_account: root)
other_root = Account.create!(name: "Other Root")

# Courses: active private, active public, unpublished, concluded
c_active = Course.create!(name: "Active Course", account: sub, root_account: root, workflow_state: "available")
c_public = Course.create!(name: "Public Course", account: root, root_account: root, workflow_state: "available", is_public: true)
c_unpub = Course.create!(name: "Unpub Course", account: root, root_account: root, workflow_state: "created")
c_concluded = Course.create!(
  name: "Concluded Course",
  account: root,
  root_account: root,
  workflow_state: "available",
  conclude_at: 2.days.ago,
  restrict_enrollments_to_course_dates: true
)

# Users
u_site_admin = User.create!(name: "Site Admin")
site_admin.account_users.create!(user: u_site_admin)

u_root_admin = User.create!(name: "Root Admin")
root.account_users.create!(user: u_root_admin)

u_sub_admin = User.create!(name: "Sub Admin")
sub.account_users.create!(user: u_sub_admin)

u_other_admin = User.create!(name: "Other Admin")
other_root.account_users.create!(user: u_other_admin)

u_teacher = User.create!(name: "Teacher")
u_ta = User.create!(name: "TA")
u_designer = User.create!(name: "Designer")
u_student = User.create!(name: "Student")
u_observer = User.create!(name: "Observer")
u_outsider = User.create!(name: "Outsider")

# Custom TA role with granular manage_course_content overrides on sub account
ta_role = Role.get_built_in_role("TaEnrollment", root_account_id: root.id)
RoleOverride.create!(account: sub, role: ta_role, permission: "manage_course_content_delete", enabled: false)
RoleOverride.create!(account: sub, role: ta_role, permission: "manage_course_content_add", enabled: true)
RoleOverride.create!(account: sub, role: ta_role, permission: "manage_course_content_edit", enabled: false)

# Custom sub-admin role with manage_course_content_delete disabled
custom_admin_role = root.roles.create!(name: "Limited Admin", base_role_type: "AccountMembership")
RoleOverride.create!(account: root, role: custom_admin_role, permission: "manage_course_content_delete", enabled: false)
RoleOverride.create!(account: root, role: custom_admin_role, permission: "manage_course_content_add", enabled: true)
u_limited_admin = User.create!(name: "Limited Admin")
root.account_users.create!(user: u_limited_admin, role: custom_admin_role)

[c_active, c_public, c_unpub, c_concluded].each do |c|
  c.enroll_teacher(u_teacher, enrollment_state: "active")
  c.enroll_ta(u_ta, enrollment_state: "active")
  c.enroll_user(u_designer, "DesignerEnrollment", enrollment_state: "active")
  c.enroll_student(u_student, enrollment_state: "active")
  e = c.enroll_user(u_observer, "ObserverEnrollment", enrollment_state: "active")
  e.update!(associated_user_id: u_student.id)
end

# ContextModules: active, unpublished, deleted across courses
modules = []
[c_active, c_public, c_unpub, c_concluded].each do |c|
  %w[active unpublished deleted].each_with_index do |state, i|
    m = c.context_modules.create!(name: "#{c.name} Mod #{state}", position: i + 1)
    m.update_columns(workflow_state: state)
    modules << m
  end
end

# ContentTags: Course context (module items), Account context, Assignment context
a1 = c_active.assignments.create!(title: "Asg 1", workflow_state: "published")
modules.first(4).each_with_index do |m, idx|
  m.content_tags.create!(
    context: m.context,
    title: "Header #{idx}",
    content_type: "ContextModuleSubHeader",
    tag_type: "context_module",
    workflow_state: idx.even? ? "active" : "unpublished"
  )
end

# Account-context content_tag and Assignment-context content_tag
ContentTag.create!(context: root, title: "Root Tag", tag_type: "default", workflow_state: "active")
ContentTag.create!(context: sub, title: "Sub Tag", tag_type: "default", workflow_state: "active")
ContentTag.create!(context: a1, title: "Asg Tag", tag_type: "default", workflow_state: "active")

puts "seeded #{Account.count} accounts, #{Course.count} courses, #{User.count} users, " \
     "#{ContextModule.count} context_modules, #{ContentTag.count} content_tags"
