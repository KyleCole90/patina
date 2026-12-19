"""w32 graphql-tail: the avatars service on for getCoursePeopleQuery and the
inbox mutations' participants. Seed: w31a/seed.rb."""
CASES = []
exec(open(__file__.replace("w32/avatars_d.py", "w31a/roles.py")).read())
C, U, U2 = str(S["course"]), str(S["student_id"]), str(S["teacher_id"])
PIC = (f"UPDATE accounts SET allowed_services = '+avatars' WHERE id = 1;"
       f"UPDATE users SET avatar_image_url = 'http://example.com/a.png', avatar_image_source = 'external' WHERE id = {U};"
       f"UPDATE users SET avatar_image_source = 'no_pic' WHERE id = {U2};")
d = UI("getCoursePeopleQuery", "plain")
base = {"courseId": C, "sortField": "name", "sortDirection": "asc", "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc"}
CASES += [("people-avatars-teacher", d, base, TP, "w", PIC), ("people-avatars-student", d, base, SP, "w", PIC)]
d = UI("CreateConversation", "apollo")
CASES.append(("cc-avatars", d, {"body": "w32 new", "recipients": [U], "subject": "w32", "contextCode": f"course_{C}"}, TP, "w", PIC))
d = UI("AddConversationMessage", "apollo")
CASES.append(("acm-avatars", d, {"body": "w32 add", "conversationId": str(S["conversation"]), "recipients": [U2]}, SP, "w", PIC))
