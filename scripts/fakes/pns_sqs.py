"""Slot-local SQS JSON endpoint for LTI platform notification tests."""
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class Queue(BaseHTTPRequestHandler):
    def do_POST(self):
        op = self.headers["X-Amz-Target"]
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not self.headers.get("Authorization", "").startswith("AWS4-HMAC-SHA256 "):
            return self.send_error(403)
        if op == "AmazonSQS.GetQueueUrl":
            data = {"QueueUrl": f"http://{self.headers['Host']}/123456789012/{body['QueueName']}"}
        elif op == "AmazonSQS.SendMessage":
            import hashlib
            message = body["MessageBody"]
            print(json.dumps(json.loads(message)), flush=True)
            data = {"MessageId": "pns", "MD5OfMessageBody": hashlib.md5(message.encode()).hexdigest()}
        else:
            return self.send_error(400)
        payload = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/x-amz-json-1.0")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


HTTPServer(("0.0.0.0", 8080), Queue).serve_forever()
