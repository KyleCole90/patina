# frozen_string_literal: true

# Build the bench institution in canvas_bench: one root account with four
# sub-accounts, 300 courses, 6,000 users, 30 enrollments per course, and the
# assignments, submissions, discussions, announcements, pages and modules the
# endpoint mix reads. Run once, by rust/bench/seed/build.sh, on a database
# fresh from `db:initial_setup`. Every choice comes from one fixed seed, so a
# rebuild gives the same rows and ids (timestamps differ; the dump is the
# artifact both runs restore).
#
# Writes the users, tokens and ids k6 needs to $BENCH_FIXTURES_OUT.

require "json"
require "delayed/testing"

RNG = Random.new(20_261_122)
PASSWORD = "bench-password"
# A fixed school year, so a run weeks after the seed still lands mid-year and
# sees the same mix of past and upcoming work as the first run did.
YEAR_START = Time.utc(2026, 8, 24)
YEAR_END = Time.utc(2027, 6, 11)
# Work due before this date is mostly submitted and graded.
GRADED_UNTIL = Time.utc(2026, 11, 13)

# BENCH_SEED_TRIAL=1 builds 2 courses and 200 users, to try the script fast.
TRIAL = ENV["BENCH_SEED_TRIAL"] == "1"
N_COURSES = TRIAL ? 2 : 300
N_TEACHERS = TRIAL ? 2 : 150 # two courses each
N_ADMINS = 10                # four root admins, six sub-account admins
N_STUDENTS = (TRIAL ? 200 : 6_000) - N_TEACHERS - N_ADMINS
STUDENTS_PER_COURSE = 29 # plus one teacher: 30 enrollments
ASSIGNMENTS_PER_COURSE = 20
TOPICS_PER_COURSE = 5
ENTRIES_PER_TOPIC = 8
PAGES_PER_COURSE = 10
MODULES_PER_COURSE = 5
POOL = { "student" => 64, "teacher" => TRIAL ? 2 : 32, "admin" => 4 }.freeze

# The seed does not send notifications; no endpoint in the mix reads them.
BroadcastPolicy::NotificationPolicy.prepend(Module.new { def broadcast(_record) = nil })

FIRST = %w[Ava Ben Cara Dev Ema Finn Gia Hugo Ines Jon Kai Lena Milo Nia Omar Pia Quinn Rosa Sam Tara Uma Vic Wes Xena Yara Zed].freeze
LAST = %w[Abbott Baker Chen Diaz Evans Fischer Garcia Hughes Ito Jensen Khan Lopez Morris Novak Okafor Patel Quist Rossi Silva Tanaka Usman Vargas Weber Xu Young Zhou].freeze
LOREM = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. "

def text(sentences) = LOREM * sentences

def log(msg) = warn("[seed #{Time.now.utc.strftime("%H:%M:%S")}] #{msg}")

root = Account.default
root.update!(name: "Bench University")
term = root.enrollment_terms.create!(name: "2026-2027", start_at: YEAR_START, end_at: YEAR_END + 30.days)
subs = %w[Arts Sciences Engineering Business].map { |n| root.sub_accounts.create!(name: "College of #{n}") }

# Hash the password once and copy it; hashing 6,000 times adds minutes.
template_pseudonym = nil
make_user = lambda do |name, login|
  user = User.create!(name:, workflow_state: "registered")
  p = root.pseudonyms.build(user:, unique_id: login)
  if template_pseudonym
    p.password_auto_generated = true
    p.save_without_session_maintenance
    p.update_columns(crypted_password: template_pseudonym.crypted_password, password_salt: template_pseudonym.password_salt)
  else
    p.password = p.password_confirmation = PASSWORD
    p.save_without_session_maintenance
    template_pseudonym = p
  end
  user.communication_channels.create!(path: login, path_type: "email") { |cc| cc.workflow_state = "active" }
  user
end
person = ->(i) { "#{FIRST[i % FIRST.size]} #{LAST[(i / FIRST.size) % LAST.size]} #{i}" }

log "users"
teachers = Array.new(N_TEACHERS) { |i| make_user.call(person.call(i + 7), "teacher#{i}@canvas.bench") }
admins = Array.new(N_ADMINS) { |i| make_user.call(person.call(i + 3), "admin#{i}@canvas.bench") }
students = Array.new(N_STUDENTS) do |i|
  log "  student #{i}" if (i % 1000).zero?
  make_user.call(person.call(i + 11), "student#{i}@canvas.bench")
end
admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: root.id)
admins.each_with_index do |u, i|
  (i < 4 ? root : subs[(i - 4) % subs.size]).account_users.create!(user: u, role: admin_role)
end

# Each course takes the next 29 students from one shuffled ring, so every
# student is in at least one course and about half are in two.
ring = students.shuffle(random: RNG)
cursor = 0
courses = []
course_fixtures = {}

N_COURSES.times do |ci|
  log "course #{ci}" if (ci % 25).zero?
  account = subs[ci % subs.size]
  course = Course.create!(account:, root_account: root, enrollment_term: term,
                          name: "#{account.name.delete_prefix("College of ")} #{101 + ci}",
                          course_code: "C#{101 + ci}", workflow_state: "available",
                          start_at: YEAR_START, conclude_at: YEAR_END)
  sections = [course.default_section, course.course_sections.create!(name: "Section B")]
  teacher = teachers[ci / 2]
  course.enroll_teacher(teacher, enrollment_state: "active", section: sections[0])
  roster = Array.new(STUDENTS_PER_COURSE) { ring[(cursor + _1) % ring.size] }
  cursor += STUDENTS_PER_COURSE
  roster.each_with_index do |s, si|
    course.enroll_student(s, enrollment_state: "active", section: sections[si % 2])
  end

  groups = %w[Homework Quizzes Projects Participation].map.with_index do |g, gi|
    course.assignment_groups.create!(name: g, position: gi + 1)
  end
  span = (YEAR_END - YEAR_START) / ASSIGNMENTS_PER_COURSE
  assignments = Array.new(ASSIGNMENTS_PER_COURSE) do |ai|
    course.assignments.create!(
      title: "#{groups[ai % 4].name} #{(ai / 4) + 1}", description: "<p>#{text(3)}</p>",
      assignment_group: groups[ai % 4], points_possible: [10, 20, 25, 50, 100][ai % 5],
      grading_type: "points", submission_types: "online_text_entry", workflow_state: "published",
      due_at: YEAR_START + (ai * span) + RNG.rand(0..(2 * 86_400))
    )
  end
  SubmissionLifecycleManager.recompute_course(course, run_immediately: true)

  # Past work: 85% submitted, nine in ten of those graded and posted.
  # Upcoming work: 10% submitted early.
  now = Time.now.utc
  assignments.each do |a|
    past = a.due_at < GRADED_UNTIL
    roster.each do |s|
      next unless RNG.rand < (past ? 0.85 : 0.10)

      submitted_at = a.due_at - RNG.rand(0..(3 * 86_400))
      attrs = { workflow_state: "submitted", submission_type: "online_text_entry", body: "<p>#{text(2)}</p>",
                submitted_at:, attempt: 1, updated_at: now }
      if past && RNG.rand < 0.9
        score = (a.points_possible * (0.55 + (RNG.rand * 0.45))).round
        attrs.merge!(workflow_state: "graded", score:, grade: score.to_s, published_score: score,
                     published_grade: score.to_s,
                     grader_id: teacher.id, graded_at: submitted_at + 86_400, posted_at: submitted_at + 86_400)
      end
      Submission.where(assignment_id: a.id, user_id: s.id).update_all(attrs)
    end
  end
  GradeCalculator.recompute_final_score(roster.map(&:id), course.id)

  topics = Array.new(TOPICS_PER_COURSE) do |ti|
    topic = course.discussion_topics.create!(title: "Week #{ti + 1} discussion", message: "<p>#{text(4)}</p>",
                                             user: teacher, discussion_type: "threaded", workflow_state: "active")
    top = []
    ENTRIES_PER_TOPIC.times do |ei|
      parent = (ei >= 4) ? top[RNG.rand(top.size)] : nil
      entry = topic.discussion_entries.create!(message: "<p>#{text(1 + RNG.rand(3))}</p>",
                                               user: roster[RNG.rand(roster.size)], parent_entry: parent)
      top << entry unless parent
    end
    topic
  end
  2.times { |n| course.announcements.create!(title: "Announcement #{n + 1}", message: "<p>#{text(2)}</p>", user: teacher) }

  pages = Array.new(PAGES_PER_COURSE) do |pi|
    course.wiki_pages.create!(title: "Unit #{pi + 1} notes", body: "<p>#{text(6)}</p>", workflow_state: "active")
  end
  MODULES_PER_COURSE.times do |mi|
    mod = course.context_modules.create!(name: "Module #{mi + 1}", position: mi + 1)
    assignments.each_slice(4).to_a[mi].each { |a| mod.add_item(type: "assignment", id: a.id) }
    pages.each_slice(2).to_a[mi].each { |pg| mod.add_item(type: "wiki_page", id: pg.id) }
  end

  courses << course
  course_fixtures[course.id] = { account_id: account.id, teacher_id: teacher.id,
                                 section_ids: sections.map(&:id), student_ids: roster.map(&:id),
                                 assignment_ids: assignments.map(&:id), topic_ids: topics.map(&:id) }
end

log "draining queued jobs: #{Delayed::Job.group(:tag).count.sort_by { -_2 }.first(8).to_h}"
Delayed::Testing.drain
Delayed::Job.delete_all
Delayed::Job::Failed.delete_all

log "tokens"
course_ids_of = ->(user) { Enrollment.active.where(user_id: user.id).order(:course_id).pluck(:course_id).uniq }
pool = lambda do |role, users|
  users.sample(POOL[role], random: RNG).map do |u|
    token = "bench~#{role}~#{u.id}~" + RNG.bytes(24).unpack1("H*")
    AccessToken.create!(user: u, developer_key: DeveloperKey.default, purpose: "bench", token:)
    { id: u.id, login: u.pseudonyms.first.unique_id, password: PASSWORD, token:,
      course_ids: (role == "admin") ? [] : course_ids_of.call(u) }
  end
end
fixtures = {
  root_account_id: root.id,
  sub_account_ids: subs.map(&:id),
  calendar: { start_date: YEAR_START.to_date.iso8601, end_date: YEAR_END.to_date.iso8601 },
  users: { student: pool.call("student", students), teacher: pool.call("teacher", teachers),
           admin: pool.call("admin", admins.first(4)) },
  courses: course_fixtures
}
File.write(ENV.fetch("BENCH_FIXTURES_OUT"), JSON.pretty_generate(fixtures))
log "done: #{User.count} users, #{Course.count} courses, #{Enrollment.count} enrollments, " \
    "#{Submission.count} submissions, #{DiscussionEntry.count} entries"
