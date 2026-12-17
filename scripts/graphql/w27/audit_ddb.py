"""Slot-local DynamoDB Query fake. Pass student and teacher fixture IDs."""
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

class Query(BaseHTTPRequestHandler):
    def do_POST(self):
        body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        target=self.headers['X-Amz-Target']
        assert target in ('DynamoDB_20120810.Query','DynamoDB_20120810.PutItem')
        assert self.headers['Authorization'].startswith('AWS4-HMAC-SHA256 ')
        print(json.dumps(body,sort_keys=True),flush=True)
        if target.endswith('.PutItem'):
            self.reply(200, {})
            return
        partition=body['ExpressionAttributeValues'][':id']
        asset=partition['S'].split('-',1)[1]
        status=200
        if asset=='failure':
            status=400
            result={'__type':'com.amazonaws.dynamodb.v20120810#ResourceNotFoundException','message':'fixture table is absent'}
        elif asset=='empty':
            result={'Items':[],'Count':0}
        else:
            item={'object_id':partition,'mutation_id':{'S':'1770000000-abc-0'},'mutation_name':{'S':'Edit'},
                  'timestamp':{'S':'2026-01-01T12:00:00-05:00'},'current_user_id':{'S':sys.argv[1]},
                  'real_current_user_id':{'S':sys.argv[2]},
                  'params':{'M':{'value':{'N':'8'},'enabled':{'BOOL':True},'array':{'L':[{'S':'example'}]}}}}
            if body.get('ExclusiveStartKey'):
                item.pop('real_current_user_id')
                item['timestamp']={'S':'bad'}
                item['mutation_id']={'S':'1760000000-def-1'}
                result={'Items':[item],'Count':1}
            else:
                result={'Items':[item],'Count':1,'LastEvaluatedKey':{'object_id':partition,'mutation_id':item['mutation_id']}}
        self.reply(status,result)

    def reply(self,status,result):
        raw=json.dumps(result).encode()
        self.send_response(status)
        self.send_header('Content-Type','application/x-amz-json-1.0')
        self.send_header('Content-Length',str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
HTTPServer(('0.0.0.0',8011),Query).serve_forever()
