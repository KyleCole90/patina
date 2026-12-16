# w22/probe.py after w27/settings.rb, with the original course fixture.
import base64
CASES = []
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(label, query, **variables):
        CASES.append((label+'-'+role,None,query,variables,S.get(role),'w'))
    add('semester','''query Term($id: ID!, $sis: String!) {
      term(id: $id) { id name startAt endAt sisId sisTermId }
      scoped:term(sisId: $sis) { name _id sisId }
      hidden:term(id: "987654321") { name }
    }''', id=S['extra']['Term'], sis='sis-EnrollmentTerm')
    add('assignment-group','''query Category($id: ID!) {
      assignmentGroup(id: $id) {
        _id name position state sisId groupWeight createdAt updatedAt
        rules { __typename min:dropLowest max:dropHighest }
      }
      again:assignmentGroup(sisId:"sis-AssignmentGroup") { id name sisId }
    }''', id=S['extra']['AssignmentGroup'])
    add('folder','''query Directory($id: ID!) {
      folder(id: $id) { id _id name fullName contextType contextId hidden lockAt locked
                        parentFolderId position unlockAt foldersCount filesCount rootFolder
                        currentlyLocked canUpload createdAt updatedAt }
    }''', id=S['folder'])
    add('tags','''query Tags($tag: ID!, $category: ID!) {
      institutionalTag(id: $tag) {
        _id name description workflowState createdAt updatedAt associationsCount
        category { id _id name description createdAt updatedAt __typename count:associationsCount }
      }
      institutionalTagCategory(id: $category) { id name description associationsCount workflowState }
    }''',tag=S['extra']['InstitutionalTag'],category=S['extra']['InstitutionalTagCategory'])
    add('relay','''query NodeObjects($folder: ID!, $term: ID!, $group: ID!) {
      node(id:$folder) { ... on Folder { name filesCount canUpload } }
      semester:legacyNode(_id:$term,type:Term) { ... on Term { name sisId sisTermId } }
      grouping:legacyNode(_id:$group,type:AssignmentGroup) { ... on AssignmentGroup { name groupWeight } }
    }''',folder=base64.b64encode(f'Folder-{S["folder"]}'.encode()).decode(),term=S['extra']['Term'],group=S['extra']['AssignmentGroup'])
