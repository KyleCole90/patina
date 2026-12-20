"""Replay with w31a/seed.rb, which includes two conversations."""
import base64
CASES=[]
for role in ("teacher","student","student2","outsider","admin"):
    for key in ("conversation","conversation2"):
        relay=base64.b64encode(f'Conversation-{S[key]}'.encode()).decode()
        query='''{ node(id:"%s") { ... on Conversation {
          _id id subject contextId contextType contextAssetString contextName updatedAt isPrivate canReply
          conversationMessagesCount
          conversationParticipantsConnection(first:2) { nodes { _id userId workflowState label subscribed updatedAt } }
          conversationMessagesConnection(first:2) {
            edges { cursor node { id _id body conversationId createdAt author { _id name } recipients { _id name } attachments { _id } } }
            pageInfo { hasNextPage endCursor }
          }
        } } }''' % relay
        CASES.append((role+"-"+key,query,{},S[role+"_pid"]))
