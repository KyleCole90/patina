# frozen_string_literal: true
# Fixture for files api_show view/location and preflight estimated_duration (wave 12).
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("FA Teacher")
sub = Account.default.sub_accounts.create!(name: "FA Horizon")
sub.enable_feature!(:horizon_course_setting)
horizon = Course.create!(name: "FA Horizon", account: sub, horizon_course: true)
plain = Course.create!(name: "FA Plain", account: Account.default)
[horizon, plain].each { |c| c.offer!; c.enroll_teacher(teacher, enrollment_state: "active") }
att = ->(c) { Attachment.create!(context: c, filename: "a.txt", display_name: "a.txt", uploaded_data: StringIO.new("x"), folder: Folder.root_folders(c).first) }
ha, pa = att.call(horizon), att.call(plain)
puts({ teacher_p: teacher_p.id, horizon: horizon.id, plain: plain.id, ha: ha.id, pa: pa.id }.to_json)
