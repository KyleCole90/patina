# Group A: accounts, admins, sis_jobs, auth, session, users, chrome.
# Exec'd by cases.py with Case, SETS, HTML, odd_forms and cases in scope.

XHR = {"X-Requested-With": "XMLHttpRequest"}
ACCOUNT_USERS = lambda s: "SELECT id, account_id, user_id, role_id, workflow_state FROM account_users ORDER BY id"
ACCOUNTS = lambda s: "SELECT id, name, parent_account_id, workflow_state, course_template_id FROM accounts ORDER BY id"
UAA = lambda s: "SELECT user_id, account_id FROM user_account_associations ORDER BY user_id, account_id"
POLICIES = lambda s: "SELECT communication_channel_id, notification_id, frequency FROM notification_policies ORDER BY id"


def group_a(s):
    root, sub, c = s["root"], s["sub"], s["course"]
    s1, outsider, ap = s["s1_id"], s["outsider_id"], s["auth_provider"]
    acct = odd_forms(root) + ["self"]
    # forms that never resolve to a row a write could touch
    dead = [f"0~{outsider}", f"1~{outsider}", str(10**13 + outsider), "abc", "-1", "sis_course_id:x"]
    out = []

    # accounts.rs resolve_account (api_find(Account.active))
    out += cases("acct admins", "/api/v1/accounts/{X}/admins", acct, ["admin", "teacher", None])
    # admins#index user_id[] (api_find_all(User))
    out += cases("admins user_id", f"/api/v1/accounts/{root}/admins?user_id[]={{X}}", odd_forms(s["admin_id"]) + ["self"], ["admin"])
    # admins#destroy (api_find(User))
    out += cases("admins destroy", f"/api/v1/accounts/{root}/admins/{{X}}", dead, ["admin", "teacher"],
                 method="DELETE", write=True, rows=ACCOUNT_USERS)
    # accounts#remove_account_user (account_users.find)
    for w in ["admin", "teacher"]:
        for f in odd_forms(999999):
            out.append(Case(f"remove_account_user {f} {w} html", f"/accounts/{root}/account_users/{f}", w, "DELETE",
                            accept=HTML, write=True, rows=ACCOUNT_USERS))
            out.append(Case(f"remove_account_user {f} {w} xhr", f"/accounts/{root}/account_users/{f}", w, "DELETE",
                            headers=XHR, write=True, rows=ACCOUNT_USERS))
    # alerts on a course (api_find(Course.active))
    out += cases("course alerts", "/courses/{X}/alerts", odd_forms(c), ["teacher", "s1"], method="POST",
                 form={"alert[criteria][][criterion_type]": "Interaction", "alert[criteria][][threshold]": "7",
                       "alert[recipients][]": ":teachers"},
                 write=True, rows=lambda s: "SELECT context_type, context_id FROM alerts ORDER BY id")
    # Lti::RegistrationsController#index (require_account_context)
    out += cases("apps", "/accounts/{X}/apps", acct, ["admin", "teacher", None], accept=HTML)
    # accounts#courses_api by_teachers / by_subaccounts / enrollment_term_id
    teachers = odd_forms(s["teacher_id"]) + [f"{s['teacher_id']}"]
    out += cases("by_teachers", f"/api/v1/accounts/{root}/courses?by_teachers[]={{X}}", teachers, ["admin"])
    out += cases("by_subaccounts", f"/api/v1/accounts/{root}/courses?by_subaccounts[]={{X}}", odd_forms(root), ["admin"])
    terms = odd_forms(1) + ["default", "current", "999999"]
    out += cases("term_id", f"/api/v1/accounts/{root}/courses?enrollment_term_id={{X}}", terms, ["admin"])
    out += cases("term_ids", f"/api/v1/accounts/{root}/courses?enrollment_term_id[]={{X}}", terms, ["admin"])
    # accounts#sis_import as JSON
    out += cases("sis_import json", "/accounts/{X}/sis_import", acct, ["admin", "teacher"])
    out += cases("sis_import xhr", "/accounts/{X}/sis_import", ["abc", f"0~{root}"], ["admin"], headers=XHR)
    # rate_limiting_settings#index HTML
    out += cases("rate_limiting", "/accounts/{X}/rate_limiting", acct, ["admin", "teacher", None], accept=HTML)
    # accounts#remove_user (api_find(User))
    out += cases("remove_user", f"/accounts/{root}/users/{{X}}", dead, ["admin"], method="DELETE",
                 write=True, rows=UAA)
    out += cases("remove_user xhr", f"/accounts/{root}/users/{{X}}", dead, ["admin"], method="DELETE",
                 headers=XHR, write=True, rows=UAA)
    # set_course_template: `param.to_i` short-circuit, then api_find
    ct_forms = ["abc", "12abc", f"0~{c}", f"1~{c}", str(10**13 + c), "-1", "0abc", "sis_course_id:x"]
    for f in ct_forms:
        form = {"account[course_template_id]": f}
        out.append(Case(f"api update template {f}", f"/api/v1/accounts/{root}", "admin", "PUT", form=form,
                        write=True, rows=ACCOUNTS))
        out.append(Case(f"web update template {f}", f"/accounts/{root}", "admin", "PUT", form=form,
                        headers=XHR, write=True, rows=ACCOUNTS))
    # sub_accounts#create: parent_account_id.to_i
    for f in [f"{sub}abc", "abc", f"0~{sub}", "-1", str(10**13 + sub), f"%20{sub}", "99999999999999999999"]:
        out.append(Case(f"sub_account parent {f}", f"/api/v1/accounts/{root}/sub_accounts", "admin", "POST",
                        form={"account[name]": "W17", "account[parent_account_id]": f.replace("%20", " ")},
                        write=True, rows=ACCOUNTS))
    # auth.rs resolve_user_id and resolve_account
    out += cases("user ccs", "/api/v1/users/{X}/communication_channels", odd_forms(s1) + ["self"], ["admin", "s1", None])
    out += cases("acct auth providers", "/api/v1/accounts/{X}/authentication_providers", acct, ["admin", "teacher", None])
    # authentication_providers.active.find(id) for debugging
    for f in odd_forms(ap) + ["999999"]:
        p = f"/accounts/{root}/authentication_providers/{f}/debugging"
        out.append(Case(f"debugging {f} html", p, "admin", accept=HTML))
        out.append(Case(f"debugging {f} xhr", p, "admin", headers=XHR))
    # content_shares#unread_count: get_user_param before any login check
    out += cases("shares unread", "/api/v1/users/{X}/content_shares/unread_count", odd_forms(s1) + ["self", "999999"],
                 ["s1", "outsider", None])
    # horizon#validate_course (require_context)
    out += cases("horizon", "/courses/{X}/canvas_career_validation", odd_forms(c), ["teacher", "s1"])
    out += cases("horizon html", "/courses/{X}/canvas_career_validation", ["abc", "999999"], ["teacher"], accept=HTML)
    # release_notes#manage: get_context before the login and permission checks
    out += cases("release_notes", "/accounts/{X}/release_notes", acct + ["999999"], ["sa", "admin", None], accept=HTML)
    # Model.find ids in sis_jobs
    out += cases("progress", "/api/v1/progress/{X}", odd_forms(999999), ["s1", None])
    out += cases("sis_imports show", f"/api/v1/accounts/{root}/sis_imports/{{X}}", odd_forms(999999), ["admin"])
    out += cases("sis_import errors", f"/api/v1/accounts/{root}/sis_imports/{{X}}/errors", odd_forms(999999), ["admin"])
    out += cases("jobs show", "/api/v1/jobs/{X}", odd_forms(999999), ["sa"])
    out += cases("jobs2 lookup", "/api/v1/jobs2/{X}", odd_forms(999999) + ["0"], ["sa"])
    out += cases("jobs2 requeue", "/api/v1/jobs2/{X}/requeue", odd_forms(999999), ["sa"], method="POST",
                 write=True, rows=lambda s: "SELECT count(*) FROM delayed_jobs")
    for f in ["abc", "12abc", "-1", "1~5"]:
        out.append(Case(f"jobs batch_update {f}", "/api/v1/jobs/batch_update", "sa", "POST",
                        form={"update_action": "hold", "job_ids[]": f}, write=True,
                        rows=lambda s: "SELECT id, locked_by FROM delayed_jobs ORDER BY id"))
    # sis_api (api_find(Course))
    out += cases("sis_api course", "/api/sis/courses/{X}/assignments", odd_forms(c), ["admin", "teacher"])
    # sis_imports_api#create batch_mode_term_id (api_find(enrollment_terms.active))
    for f in ["abc", "12abc", "0~1", "999999", "default"]:
        out.append(Case(f"sis_import term {f}", f"/api/v1/accounts/{root}/sis_imports", "admin", "POST",
                        form={"import_type": "instructure_csv", "batch_mode": "1", "batch_mode_term_id": f},
                        write=True, rows=lambda s: "SELECT count(*) FROM sis_batches"))
    # profile#show (/about/:id): api_find(User) before require_user
    out += cases("about", "/about/{X}", odd_forms(s1) + ["self"], ["s1", "outsider", None], accept=HTML)
    # profile#update default_email_id (where(id:)) and password_id (pseudonyms.find)
    for f in ["abc", "12abc", f"0~{s['admin_p']}", "-1"]:
        out.append(Case(f"profile update email {f}", "/profile", "admin", "PUT", headers=XHR,
                        form={"user[short_name]": "Admin", "default_email_id": f}, write=True,
                        rows=lambda s: f"SELECT id, position FROM communication_channels WHERE user_id = {s['admin_id']} ORDER BY id"))
        out.append(Case(f"profile update password {f}", "/profile", "admin", "PUT", headers=XHR,
                        form={"pseudonym[password_id]": f, "pseudonym[change_password]": "1",
                              "pseudonym[old_password]": "password123", "pseudonym[password]": "newpassword1",
                              "pseudonym[password_confirmation]": "newpassword1"},
                        write=True, rows=lambda s: "SELECT id, crypted_password FROM pseudonyms ORDER BY id"))
    # users#show in an account (get_context)
    out += cases("account user show", f"/accounts/{{X}}/users/{s1}", acct, ["admin"], accept=HTML)
    # users#close_notification, users#delete_user_service, profile#communication_update
    for f in odd_forms(999999):
        out.append(Case(f"close_notification {f}", f"/dashboard/account_notifications/{f}", "s1", "DELETE",
                        headers=XHR, write=True, rows=lambda s: "SELECT count(*) FROM user_account_associations"))
        out.append(Case(f"delete_user_service {f}", f"/profile/user_services/{f}", "admin", "DELETE",
                        headers=XHR, write=True, rows=lambda s: "SELECT id FROM user_services ORDER BY id"))
        out.append(Case(f"communication_update {f}", "/profile/communication_update", "admin", "PUT", headers=XHR,
                        form={"channel_id": f.replace("%20", " "), "category": "announcement", "frequency": "daily"},
                        write=True, rows=POLICIES))
    # users#new in an account (require_self_registration's get_context)
    out += cases("account users new", "/accounts/{X}/users/new", acct, [None, "admin"], accept=HTML)
    return out


SETS["A"] = group_a
