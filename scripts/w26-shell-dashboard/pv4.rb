# With the fake on the slot network and config/pv5.yml mounted in both servers.
Setting.set("read_from_pv4", "true")
student = User.find_by!(name: "Student One")
course = Course.find_by!(name: "Biology")
code = "assignment_#{course.assignments.first.id}"
access = AssetUserAccess.find_or_initialize_by(id: 1)
access.update!(user: student, context: course, asset_code: code, asset_category: "assignments")
access.update_column(:display_name, code)
