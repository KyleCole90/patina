susp, susp_p = make_user(root, "Susp User")
susp_p.update_column(:workflow_state, "suspended")
blank, blank_p = make_user(root, "Blank User")
blank_p.update_column(:persistence_token, "")
gone, gone_p = make_user(root, "Gone User")
gone_p.update_column(:workflow_state, "deleted")
key = DeveloperKey.create!(name: "Seed Key", redirect_uri: "https://tool.example/cb", account: nil)
trusted = DeveloperKey.create!(name: "Trusted Key", redirect_uri: "https://tool.example/cb", account: nil, trusted: true)
extra = SessionToken.new(user_p.id)
extra.created_at = NOW
extra_json = extra.as_json.merge(extra: 1)
ids.merge!(
  key: key.global_id, trusted: trusted.global_id,
  t_plain: token(user_p.id),
  t_other: token(other_p.id),
  t_remember: token(user_p.id, used_remember_me_token: true),
  t_consent: token(user_p.id, consent_from_mobile: true),
  t_noconsent: token(user_p.id, consent_from_mobile: false),
  t_become: token(admin_p.id, current_user_id: user.id),
  t_become_refused: token(user_p.id, current_user_id: admin.id),
  t_become_missing: token(admin_p.id, current_user_id: 999_999),
  t_susp: token(susp_p.id),
  t_blank: token(blank_p.id),
  t_gone: token(gone_p.id),
  t_gone_consent: token(gone_p.id, consent_from_mobile: true),
  t_missing: token(999_999),
  t_extra: JSONToken.encode(extra_json),
)
