root.enable_feature!(:membership_service_for_lti_tools)
tool = course.context_external_tools.create!(name: "Membership", url: "https://membership.example.com",
                                            consumer_key: "membership-test", shared_secret: "test-secret",
                                            allow_membership_service_access: true)
group = course.groups.create!(name: "Group One")
group.add_user(s1)
group.update!(leader: s1)
course.groups.create!(name: "Group Two")
role = IMS::LIS::ContextType::URNs::Group
analytics = Lti::AnalyticsService.create_token(tool, s1, course)
missing_course = Lti::AnalyticsService.create_token(tool, s1, Course.new(id: 9876543))
missing_user = Lti::AnalyticsService.create_token(tool, User.new(id: 9876543), course)
puts JSON.generate(analytics:, missing_course:, missing_user:, root: root.id, course: course.id, group: group.id, role:, tool: tool.id,
                   admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id)
