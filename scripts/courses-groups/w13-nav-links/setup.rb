# frozen_string_literal: true
# Gate 1 fixtures for the course tabs API with nav menu links.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("Nav Teacher"); s = mk.("Nav Student")
sub = Account.create!(name: "Nav Sub", parent_account: root)
mkc = lambda do |name|
  c = Course.create!(name:, account: sub); c.offer!
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
  c
end
c1 = mkc.("Nav Absolute")
l1 = NavMenuLink.create!(context: c1, course_nav: true, label: "Test Link", url: "https://example.com")
c1.update!(tab_configuration: [{ "id" => "nav_menu_link_#{l1.id}" }])
c2 = mkc.("Nav Relative")
NavMenuLink.create!(context: c2, course_nav: true, label: "Internal Link", url: "/courses/#{c2.id}/assignments")
c3 = mkc.("Nav Hidden")
l3 = NavMenuLink.create!(context: c3, course_nav: true, label: "Hidden Link", url: "https://hidden.example.com")
c3.update!(tab_configuration: [{ "id" => 6 }, { "id" => "nav_menu_link_#{l3.id}", "hidden" => true }])
NavMenuLink.create!(context: sub, course_nav: true, label: "Account Link", url: "https://acct.example.com")
puts JSON.generate(c1: c1.id, c2: c2.id, c3: c3.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id)
