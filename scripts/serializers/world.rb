# Runs under `rails runner` (test env) against a slot DB (see run.sh).
# Empties the DB, builds the seeded permission world from
# rust/scripts/policy/world.rb, then adds what the serializers read: name
# shapes, pronouns, avatars, emails, profiles, sections with SIS ids,
# SIS pseudonyms on enrollments, activity, scores and groups. Prints the
# ids the HTTP diff needs as one JSON line.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

ENV["POLICY_SEED"] ||= ENV.fetch("SERIALIZER_SEED", "4242")
load Rails.root.join("rust/scripts/policy/world.rb").to_s

S = Random.new(Integer(ENV["POLICY_SEED"]) + 7)
def spick(list) = list[S.rand(list.size)]
def schance(p) = S.rand < p

default = Account.default
other = Account.where(name: "Other U").first
default.allowed_services = "+avatars"
default.settings[:enable_profiles] = true
default.settings[:can_add_pronouns] = true
default.save!
other.update!(allowed_services: "avatars,-avatars") if schance(0.5)

users = User.order(:id).to_a
names = ["Doe, John", "Ho, Chi, Min", "John Doe Sr.", "Madonna", "  Ann  Marie  Smith ", "O'Brien, Pat",
         "Zoë Ölz", "lower case", "Smith, Jr., Bob", "<b>Bold</b> & Co"]
users.each_with_index do |u, i|
  attrs = {}
  if schance(0.35)
    attrs[:name] = spick(names)
    attrs[:sortable_name] = nil
  end
  attrs[:short_name] = "Shorty #{i}" if schance(0.2)
  attrs[:sortable_name] = "Custom, Sortable #{i}" if schance(0.1)
  u.assign_attributes(attrs)
  u.pronouns = spick(["she_her", "they_them", "Xe/Xir", nil]) if schance(0.4)
  if schance(0.5)
    u.avatar_image_source = spick(%w[no_pic external attachment gravatar])
    u.avatar_image_url = spick([nil, "https://cdn.example.org/a#{i}.png", "/images/thumbnails/#{i}/x"])
    u.avatar_state = spick(%w[none submitted approved locked reported])
  end
  u.locale = spick(%w[en es fr]) if schance(0.2)
  u.save!
  u.update_column(:sortable_name, nil) if schance(0.05)
  if schance(0.7)
    cc = u.communication_channels.create!(path: "u#{i}@mail.example", path_type: "email")
    cc.confirm! if schance(0.6)
    cc.update_column(:workflow_state, "retired") if schance(0.15)
    u.communication_channels.create!(path: "second#{i}@mail.example", path_type: "email") if schance(0.2)
  end
  if schance(0.4)
    p = u.profile
    p.bio = spick(["Hi", "I <3 math", nil])
    p.title = spick(["Dr", nil])
    p.save!
  end
end
deleted = users.select(&:deleted?)
deleted.first&.update_column(:merged_into_user_id, users.first.id)

courses = Course.order(:id).to_a
section_names = ["Section B", "section a", "Évening", "Lab 10", "Lab 2", "(online)", "Zeta"]
courses.each_with_index do |c, i|
  sections = [c.default_section]
  S.rand(0..3).times do |j|
    s = c.course_sections.create!(name: spick(section_names) + " #{j}")
    s.update!(sis_source_id: "ssis#{i}-#{j}") if schance(0.4)
    s.update_column(:integration_id, "sint#{i}-#{j}") if schance(0.3)
    if schance(0.2)
      s.update!(start_at: Time.zone.now - 10.days, end_at: Time.zone.now + 30.days,
                restrict_enrollments_to_section_dates: true)
    end
    sections << s
  end
  sections.last.update_column(:workflow_state, "deleted") if sections.size > 2 && schance(0.4)
  c.update_column(:integration_id, "cint#{i}") if schance(0.2)
  c.enrollments.each do |e|
    e.update_column(:course_section_id, spick(sections).id) if schance(0.5)
    if schance(0.25)
      e.update_columns(last_activity_at: Time.zone.now - S.rand(1..50).hours, total_activity_time: S.rand(0..9000),
                       last_attended_at: schance(0.5) ? Time.zone.now - 3.days : nil)
    end
    e.update_column(:limit_privileges_to_course_section, true) if schance(0.1)
    sis = e.user.pseudonyms.where.not(sis_user_id: nil).first
    e.update_column(:sis_pseudonym_id, sis.id) if sis && schance(0.5)
    next unless e.student?

    score = e.scores.where(course_score: true).first_or_initialize
    score.assign_attributes(current_score: spick([nil, 88.5, 100.0, 0.0]), final_score: spick([nil, 70.25, 91.0]),
                            unposted_current_score: spick([nil, 50.0]), unposted_final_score: spick([nil, 40.0]),
                            current_points: spick([nil, 12.0]), unposted_current_points: spick([nil, 3.5]))
    score.save!
  end
  if schance(0.4)
    g = c.groups.create!(name: "Group #{i}")
    c.students.limit(3).each { |u| g.add_user(u, "accepted") }
  end
end
Course.where(id: courses.select { schance(0.1) }.map(&:id)).update_all(grading_standard_id: 0)
EnrollmentState.force_recalculation(Enrollment.pluck(:id))
Enrollment.find_each { |e| e.enrollment_state.ensure_current_state }

tokens = {}
User.order(:id).limit(48).each do |u|
  next if u.deleted? || u.pseudonyms.active.none?

  tokens[u.id] = u.access_tokens.create!(purpose: "serializers").full_token
end
puts({ users: User.order(:id).pluck(:id), courses: Course.order(:id).pluck(:id), tokens: }.to_json)
