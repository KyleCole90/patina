# Appended to courses-a's seed: SIS and LTI ids for every api_find form.
seed = JSON.parse($seed)
course = Course.find(seed["course"])
course.update_columns(sis_source_id: "SL-C", integration_id: "SL-CI", lti_context_id: "slctx")
Group.where(id: seed["group"]).update_all(sis_source_id: "SL-G", lti_context_id: "slgctx")
sub = Account.create!(name: "SL Sub", parent_account: Account.default, root_account: Account.default, sis_source_id: "SL-A")
Pseudonym.where(id: seed["teacher_p"]).update_all(sis_user_id: "SL-T", integration_id: "SL-TI")
s1 = User.find(seed["s1_id"])
s1.update_columns(lti_context_id: "sl-s1-lti", lti_id: "sl-s1-13")
UserPastLtiId.create!(user: s1, context: course, user_lti_id: "old", user_lti_context_id: "sl-s1-past", user_uuid: s1.uuid) rescue nil
puts seed.merge(sub: sub.id, course_uuid: course.uuid, s1_uuid: s1.uuid).to_json
