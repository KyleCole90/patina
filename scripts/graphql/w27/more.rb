# Run after nodes.rb and before probe.py --snap.
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = User.find(seed.fetch("teacher_id"))
assignment = Assignment.find(seed.fetch("assignment"))
category = course.group_categories.create!(name: "Project teams")
assignment_group = assignment.assignment_group
term = course.enrollment_term
[category, assignment_group, term, course, course.course_sections.find(seed.fetch("section")), Group.find(seed.fetch("group")), assignment].each do |row|
  row.update_column(:sis_source_id, "sis-#{row.class.name}")
end
comment = CommentBankItem.create!(user: teacher, course: course, comment: "Good work")
policy = assignment.post_policy || PostPolicy.create!(assignment: assignment, course: course)
progress = Progress.create!(context: course, tag: "export")
outcome = course.created_learning_outcomes.create!(short_description: "Course skills")
grading = GradingPeriodGroup.create!(course: course, title: "Semesters")
period = grading.grading_periods.create!(title: "Fall", start_date: 1.day.ago, end_date: 1.day.from_now)
seed["extra"] = {GroupSet: category.id, AssignmentGroup: assignment_group.id, Term: term.id,
                 CommentBankItem: comment.id, PostPolicy: policy.id, Progress: progress.id,
                 LearningOutcome: outcome.id, GradingPeriod: period.id, GradingPeriodGroup: grading.id}
topic = DiscussionTopic.find(seed.fetch("topic"))
entry = topic.discussion_entries.create!(user: teacher, message: "Example")
rubric = course.rubrics.create!(title: "Example", data: [])
quiz = course.quizzes.create!(title: "Quiz")
seed.fetch("extra").merge!(DiscussionEntry: entry.id, Page: course.wiki_pages.first.id,
                           Rubric: rubric.id, Quiz: quiz.id)
mod = ContextModule.find(seed.fetch("module"))
seed.fetch("extra").merge!(ModuleItem: mod.content_tags.first.id)
root = Account.find(seed.fetch("root"))
root.enable_feature!(:institutional_tags)
category = InstitutionalTagCategory.create!(description: "Location", name: "City", account: root)
tag = InstitutionalTag.create!(description: "Location", name: "City Center", category: category)
association = InstitutionalTagAssociation.create!(institutional_tag: tag, context: Course.find(seed.fetch("course")))
setting = Setting.create!(name: "graphql.test", value: "GraphQL fixture")
seed.fetch("extra").merge!(InternalSetting: setting.id, InstitutionalTag: tag.id,
                           InstitutionalTagCategory: category.id, InstitutionalTagAssociation: association.id)
Account.site_admin.enable_feature!(:inbox_settings)
File.write(ARGV.fetch(0), JSON.generate(seed))
