root.settings[:account_terms_required] = true
root.save!
TermsOfService.ensure_terms_for_account(root)
root.reload.terms_of_service.update!(passive: false, terms_type: "default")
terms_user, terms_p = make_user(root, "Terms User")
course.enroll_student(terms_user, enrollment_state: "active")
att = Attachment.create!(context: course, uploaded_data: StringIO.new("hello"), filename: "a.txt")
ids.merge!(file: att.id)
