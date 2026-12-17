"""Moderation selection changes, including reselection of the current grade."""
from base64 import b64encode

CASES = []
compare_reports = True
aid, sid, teacher, uid = S['assignment'], S['submission'], S['teacher_id'], S['student_id']
gid = 951018
doc = '''mutation SelectProvisionalGrade($input:SelectProvisionalGradeInput!){
  selected:selectProvisionalGrade(input:$input) {
    __typename errors {attribute message}
    provisionalGrade {__typename _id grade score final selected scorerAnonymousId}
  }
}'''
seed = f"""UPDATE assignments SET moderated_grading=true,grader_count=2,final_grader_id={teacher} WHERE id={aid};
INSERT INTO moderated_grading_provisional_grades(id,scorer_id,submission_id,grade,score,final,created_at,updated_at)
VALUES({gid},{teacher},{sid},'5',5,false,'2026-01-01','2026-01-01');"""
grader = f"""INSERT INTO moderation_graders (assignment_id,user_id,anonymous_id,created_at,updated_at)
VALUES ({aid},{teacher},'abcd1','2026-01-01','2026-01-01');"""
selection = f"""INSERT INTO moderated_grading_selections(assignment_id,student_id,selected_provisional_grade_id,created_at,updated_at)
VALUES({aid},{uid},{gid},'2026-01-01','2026-01-01');"""

def relay(kind, key):
    return b64encode(f'{kind}-{key}'.encode()).decode()

for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label, assignment, grade, sql in [
        ('first',aid,gid,''), ('scorer',aid,gid,grader),
        ('same',aid,gid,selection), ('change',aid,gid,selection.replace(str(gid),'NULL')),
        ('final',aid,gid,f'UPDATE moderated_grading_provisional_grades SET final=true WHERE id={gid}'),
        ('other',aid,gid,f'UPDATE assignments SET final_grader_id=NULL WHERE id={aid}'),
        ('deleted',aid,gid,f"UPDATE assignments SET workflow_state='deleted' WHERE id={aid}"),
        ('relay',relay('Assignment',aid),relay('ModeratedGrading::ProvisionalGrade',gid),''),
        ('bad',aid,'!',''), ('wrong',aid,relay('ProvisionalGrade',gid),''),
        ('absent',aid,gid+1,''), ('unknown',951021,gid,''),
    ]:
        args = dict(assignmentId=assignment,provisionalGradeId=grade)
        CASES.append(('provisional-'+label+'-'+role,None,doc,dict(input=args),S.get(role),'w',seed+sql))
