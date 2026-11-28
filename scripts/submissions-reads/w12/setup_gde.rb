# Seeds canvas_test_$SLOT: a graded group discussion (entries in the group
# child topics and the root topic) for submission discussion_entries.
# Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Stu One", tag)
s2, = mk(root, "Stu Two", tag)
course = root.courses.create!(name: "GDE #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
cat = course.group_categories.create!(name: "Cat #{tag}")
g1 = cat.groups.create!(name: "G1", context: course)
g2 = cat.groups.create!(name: "G2", context: course)
g1.add_user(s1)
g2.add_user(s2)
topic = DiscussionTopic.create_graded_topic!(course:, title: "Group disc #{tag}", user: teacher)
topic.update!(group_category: cat)
topic.refresh_subtopics
child = topic.child_topics.find_by(context: g1)
e = child.discussion_entries.create!(user: s1, message: "in group")
child.discussion_entries.create!(user: s1, message: "reply", parent_entry: e)
topic.discussion_entries.create!(user: s1, message: "in root") rescue nil
a = topic.assignment
puts({ course: course.id, a: a.id, s1: s1.id, s2: s2.id, teacher: tt, t1: }.to_json)
