# frozen_string_literal: true
# Mirrored attachments for DELETE /api/v1/files/:id?replace=1 parity (wave 12).
require "json"
account = Account.default
course = Course.create!(name: "FD Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
admin, admin_p = mk("FD Admin")
account.account_users.create!(user: admin)
owner, owner_p = mk("FD Owner")
teacher, teacher_p = mk("FD Teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(owner, enrollment_state: "active")
asg = course.assignments.create!(title: "fd")
quiz = course.quizzes.create!(title: "fdq")
qs = quiz.generate_submission(owner)
mkatt = ->(ctx) { Attachment.create!(context: ctx, filename: "t.txt", display_name: "t.txt", uploaded_data: StringIO.new("file")) }
pairs = {}
%w[user_self user_admin assignment quiz_sub refused].each do |k|
  ctx = case k
        when "assignment" then asg
        when "quiz_sub" then qs
        when "refused" then course
        else owner
        end
  pairs[k] = [mkatt.call(ctx).id, mkatt.call(ctx).id]
end
puts({ admin_p: admin_p.id, owner_p: owner_p.id, teacher_p: teacher_p.id, pairs: }.to_json)
