"""audit-b account admin: mutation log, grading statuses, internal settings, jobs settings."""
exec(open(__file__.replace("b_admin.py", "b_common.py")).read())
CASES = []
R = str(S["root"])
gs = UI("AccountGradingStatusQuery", "apollo")
CASES += sweep("grading-status", gs, {"accountId": R})
CASES += bad_ids("grading-status", gs, {"accountId": R}, "accountId", "Account", AD)
up_s, up_c, del_c = (UI(n, "apollo") for n in ("UpsertStandardGradingStatusMutation", "UpsertCustomGradingStatusMutation", "DeleteCustomGradingStatusMutation"))
CS, SS = str(S["custom_status"]), str(S["standard_status"])
for w, pid in [("admin", AD), ("teacher", T), ("anon", None)]:
    CASES += [(f"upsert-custom-new-{w}", up_c, {"color": "#112233", "name": "new one"}, pid, "w"),
              (f"upsert-custom-edit-{w}", up_c, {"id": CS, "color": "#445566", "name": "renamed"}, pid, "w"),
              (f"upsert-standard-edit-{w}", up_s, {"id": SS, "color": "#778899", "name": "late"}, pid, "w"),
              (f"delete-custom-{w}", del_c, {"id": CS}, pid, "w")]
CASES += [("upsert-standard-new", up_s, {"color": "#778899", "name": "missing"}, AD, "w"),
          ("upsert-standard-badname", up_s, {"color": "#778899", "name": "nope"}, AD, "w"),
          ("upsert-custom-badcolor", up_c, {"color": "blue", "name": "x"}, AD, "w"),
          ("upsert-custom-longname", up_c, {"color": "#112233", "name": "x" * 20}, AD, "w"),
          ("upsert-custom-missing", up_c, {"id": "999999", "color": "#112233", "name": "x"}, AD, "w"),
          ("delete-custom-missing", del_c, {"id": "999999"}, AD, "w"),
          ("delete-custom-garbage", del_c, {"id": "x!"}, AD, "w")]
ml = UI("searchMutationLog", "plain")
for w, pid in [("admin", AD), ("teacher", T), ("anon", None)]:
    CASES.append((f"mutation-log-{w}", ml, {"assetString": f"user_{S['teacher_id']}", "first": 10}, pid))
CASES += [("mutation-log-badasset", ml, {"assetString": "nope_1", "first": 10}, AD),
          ("mutation-log-dates", ml, {"assetString": f"course_{S['course']}", "first": 10, "startDate": "2026-01-01T00:00:00Z", "endDate": "2026-12-31T00:00:00Z"}, AD),
          ("mutation-log-baddate", ml, {"assetString": f"course_{S['course']}", "first": 10, "startDate": "yesterday"}, AD),
          ("mutation-log-first0", ml, {"assetString": f"course_{S['course']}", "first": 0}, AD),
          ("mutation-log-first-big", ml, {"assetString": f"course_{S['course']}", "first": 500}, AD)]
gi = UI("GetInternalSettings", "apollo")
CASES += sweep("internal-settings", gi, {}, [("admin", AD), ("teacher", T), ("anon", None)])
ci, ui_, di = (UI(n, "apollo") for n in ("CreateInternalSetting", "UpdateInternalSetting", "DeleteInternalSetting"))
for w, pid in [("admin", AD), ("teacher", T)]:
    CASES += [(f"create-setting-{w}", ci, {"name": "w31_setting", "value": "1"}, pid, "w"),
              (f"update-setting-{w}", ui_, {"internalSettingId": "999999", "value": "2"}, pid, "w"),
              (f"delete-setting-{w}", di, {"internalSettingId": "999999"}, pid, "w")]
CASES += [("update-setting-existing", ui_, {"internalSettingId": "w31", "value": "2"}, AD, "w",
           "INSERT INTO settings (name, value, created_at, updated_at) VALUES ('w31_x','1',now(),now());")]
gset, sset = UI("GetSetting", "apollo"), UI("SetSetting", "apollo")
for w, pid in [("admin", AD), ("teacher", T), ("anon", None)]:
    CASES += [(f"get-setting-{w}", gset, {"name": "jobs_v2_test"}, pid),
              (f"set-setting-{w}", sset, {"id": "1", "value": "3"}, pid, "w")]
CASES += empties(["AccountGradingStatusQuery", "searchMutationLog", "GetSetting", "SetSetting", "DeleteCustomGradingStatusMutation"])
