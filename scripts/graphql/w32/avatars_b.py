"""w32 graphql-tail: the avatars service on (`+avatars`, a hard list, the
setting disabled) for Gradebook__GetUsers. Seed: w31/seed.rb."""
CASES = []
CLUSTER = ["enrollments", "submissions"]
C, R, t = str(S["course"]), S["root"], S["teacher_pid"]
PIC = (f"UPDATE users SET avatar_image_url = 'http://example.com/a.png', avatar_image_source = 'external' WHERE id = {S['student_id']};"
       f"UPDATE users SET avatar_image_source = 'no_pic' WHERE id = {S['teacher_id']};")
ON = {"plus": f"UPDATE accounts SET allowed_services = '+avatars' WHERE id = {R};",
      "list": f"UPDATE accounts SET allowed_services = 'avatars' WHERE id = {R};",
      "minus": f"UPDATE accounts SET allowed_services = '+avatars,-avatars' WHERE id = {R};",
      "disabled": f"UPDATE accounts SET allowed_services = '+avatars', settings = E'---\\n:avatars: disabled\\n' WHERE id = {R};"}
US = UI("Gradebook__GetUsers")
for k, sql in ON.items():
    CASES.append((f"us-avatars-{k}", US, {"courseId": C, "first": 50}, t, "w", sql + PIC))
CASES.append(("us-avatars-plus-nopic", US, {"courseId": C, "first": 50}, t, "w", ON["plus"]))
