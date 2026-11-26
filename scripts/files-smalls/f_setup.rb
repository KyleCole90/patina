# frozen_string_literal: true
# Fixture data for Target F: GroupShell, plugin tabs, group/user files HTML,
# collaborations HTML, conferences HTML, and files#show JSON.

require "json"

account = Account.default
course = Course.create!(name: "Collab Conf Course", course_code: "CCC101", account: account)
course.offer!

def make_user(name)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(
    unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com",
    account: Account.default
  )
  [u, p]
end

teacher, teacher_p = make_user("F Teacher")
student, student_p = make_user("F Student")
_outsider, outsider_p = make_user("F Outsider")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

# Enable etherpad + wimba + big_blue_button plugins (tests plugin tabs + collab + conf!)
PluginSetting.where(name: %w[etherpad wimba big_blue_button]).delete_all
PluginSetting.create!(name: "etherpad", settings: { domain: "ep.example.com" })
PluginSetting.create!(name: "wimba", settings: { domain: "wimba.example.com" })
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.example.com", secret: "sec", recording_enabled: true })

cat = course.group_categories.create!(name: "Project Groups")
grp1 = course.groups.create!(name: "Alpha Group", group_category: cat)
grp2 = course.groups.create!(name: "Beta Group", group_category: cat)
grp1.add_user(student, "accepted")

# Collaborations
c_ep = EtherpadCollaboration.create!(
  context: course,
  user: teacher,
  title: "Course Pad",
  description: "Shared notes",
  collaboration_type: "EtherPad"
)
c_ep.collaborators.create!(user: student)

g_ep = EtherpadCollaboration.create!(
  context: grp1,
  user: student,
  title: "Group Pad",
  description: "Group notes",
  collaboration_type: "EtherPad"
)

# Conferences (1 Wimba + 1 unstarted BBB -> zero external HTTP calls)
c_wimba = WimbaConference.create!(
  context: course,
  user: teacher,
  title: "Office Hours",
  description: "Weekly Q&A",
  duration: 60,
  conference_type: "Wimba"
)
c_wimba.add_initiator(teacher)
c_wimba.add_invitee(student)

c_bbb = BigBlueButtonConference.create!(
  context: course,
  user: teacher,
  title: "BBB Lecture",
  description: "Live lecture",
  duration: 45,
  conference_type: "BigBlueButton"
)
c_bbb.add_initiator(teacher)
c_bbb.add_invitee(student)

g_bbb = BigBlueButtonConference.create!(
  context: grp1,
  user: student,
  title: "Group Sync",
  description: "Standup",
  duration: 30,
  conference_type: "BigBlueButton"
)
g_bbb.add_initiator(student)

# Files for files#show JSON
c_file = course.attachments.create!(
  uploaded_data: StringIO.new("hello course"),
  filename: "course.txt",
  display_name: "course.txt",
  content_type: "text/plain"
)
u_file = student.attachments.create!(
  uploaded_data: StringIO.new("hello user"),
  filename: "user.txt",
  display_name: "user.txt",
  content_type: "text/plain"
)

puts({
  course: course.id,
  grp1: grp1.id,
  grp2: grp2.id,
  c_wimba: c_wimba.id,
  c_bbb: c_bbb.id,
  c_file: c_file.id,
  u_file: u_file.id,
  teacher: teacher.id,
  teacher_p: teacher_p.id,
  student: student.id,
  student_p: student_p.id,
  outsider_p: outsider_p.id,
}.to_json)
