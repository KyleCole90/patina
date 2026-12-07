require "json"
s = JSON.parse(File.read("/out/gx_7.json"))
zone = ARGV[0] == "utc" ? nil : ARGV[0]
User.where(id: [s["teacher_id"], s["student_id"], Pseudonym.find(s["outsider_pid"]).user_id]).find_each { |u| u.update_column(:time_zone, zone) }
puts User.where(id: [s["teacher_id"], s["student_id"]]).pluck(:id, :time_zone).inspect
