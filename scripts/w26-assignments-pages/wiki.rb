Account.site_admin.enable_feature!(:wiki_page_mastery_path_no_assignment_group)
%w[enabled disabled].each do |key|
  course = root.courses.create!(name: key, workflow_state: "available")
  course.update!(conditional_release: key == "enabled")
  course.enroll_teacher(users["teach"], enrollment_state: "active")
  course.enroll_student(users["stu"], enrollment_state: "active")
  out[key] = course.id
  out["section"] = course.default_section.id if key == "enabled"
  out[key + "_page"] = course.wiki_pages.create!(title: "My Page", workflow_state: "active").id
  next if key == "disabled"
  out["draft"] = course.wiki_pages.create!(title: "Draft", workflow_state: "unpublished").id
  old = course.assignments.create!(title: "Prior", submission_types: "wiki_page", grading_type: "not_graded")
  old.update_column(:workflow_state, "deleted")
  out["restore"] = course.wiki_pages.create!(title: "Restore", old_assignment_id: old.id, workflow_state: "active").id
end
puts out.to_json
