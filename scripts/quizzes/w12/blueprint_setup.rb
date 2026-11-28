# frozen_string_literal: true
# Twin blueprint (master) and child courses with quizzes for the quiz blueprint gate.
account = Account.default
def twin(account, l)
  t = User.create!(name: "BT #{l}")
  tp = t.pseudonyms.create!(unique_id: "bt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  admin = account_admin_user(account:) rescue nil
  master = Course.create!(name: "W12 BP Master #{l}", account:, workflow_state: "available")
  child = Course.create!(name: "W12 BP Child #{l}", account:, workflow_state: "available")
  [master, child].each { |c| c.enroll_teacher(t, enrollment_state: "active") }
  tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
  tpl.child_subscriptions.create!(child_course: child)
  mq = master.quizzes.create!(title: "MQ #{l}", quiz_type: "assignment")
  mq.publish!
  locked = master.quizzes.create!(title: "LQ #{l}", quiz_type: "assignment")
  locked.publish!
  tag = tpl.content_tag_for(locked)
  tag.update!(restrictions: { content: true, points: true })
  mid = tag.migration_id
  cq = child.quizzes.create!(title: "CQ #{l}", quiz_type: "assignment", migration_id: mid)
  cq.publish!
  cfree = child.quizzes.create!(title: "CF #{l}", quiz_type: "assignment")
  cfree.publish!
  { teacher: tp.id, master: master.id, child: child.id, mq: mq.id, locked: locked.id, cq: cq.id, cfree: cfree.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
