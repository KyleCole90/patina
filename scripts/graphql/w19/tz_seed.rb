require "json"
s = JSON.parse(File.read("/out/gx_7.json"))
course = Course.find(s["course"])
u = User.create!(name: "W19 Denver Teacher")
u.update!(time_zone: "America/Denver")
p = u.pseudonyms.create!(unique_id: "w19-denver-#{u.id}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.find(s["root"]))
course.enroll_teacher(u, enrollment_state: "active")
a = Assignment.find(s["assignment"])
a.update!(due_at: Time.utc(2026, 11, 3, 6, 30)) if a.due_at.nil?
sub = Submission.find(s["submission"])
File.write("/out/tz/seed.json", JSON.dump(denver_pid: p.id, denver_id: u.id, due_at: a.due_at.utc.iso8601, submitted_at: sub.submitted_at&.utc&.iso8601))
