# frozen_string_literal: true
# Fixture for content_shares parity (wave 12).
require "json"
account = Account.default
course = Course.create!(name: "Share Src", account:)
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
sender, sender_p = mk("CS Sender")
recv, recv_p = mk("CS Receiver")
_other, other_p = mk("CS Other")
course.enroll_teacher(sender, enrollment_state: "active")
a = course.assignments.create!(title: "shared a")
exp = ContentExport.create!(context: course, user: sender, export_type: "common_cartridge", workflow_state: "exported",
                            settings: { selected_content: { "assignments" => { a.id.to_s => "1" } } })
exp2 = ContentExport.create!(context: course, user: sender, export_type: "common_cartridge", workflow_state: "exported",
                             settings: { selected_content: { "context_modules" => { "1" => "1" }, "assignments" => { "1" => "1" } } })
s1 = sender.sent_content_shares.create!(content_export: exp, name: "shared a", read_state: "read")
r1 = s1.clone_for(recv)
s2 = sender.sent_content_shares.create!(content_export: exp2, name: "mod share", read_state: "read")
r2 = s2.clone_for(recv)
exp3 = ContentExport.create!(context: course, user: sender, export_type: "common_cartridge", workflow_state: "exported", settings: {})
r3 = sender.sent_content_shares.create!(content_export: exp3, name: "d1", read_state: "read").clone_for(recv)
exp4 = ContentExport.create!(context: course, user: sender, export_type: "common_cartridge", workflow_state: "exported", settings: {})
r4 = sender.sent_content_shares.create!(content_export: exp4, name: "d1", read_state: "read").clone_for(recv)
ContentShare.where(id: r1).update_all(created_at: 2.days.ago)
puts({ sender: sender.id, recv: recv.id, sender_p: sender_p.id, recv_p: recv_p.id, other_p: other_p.id,
       r1: r1.id, r2: r2.id, r3: r3.id, r4: r4.id, s1: s1.id }.to_json)
