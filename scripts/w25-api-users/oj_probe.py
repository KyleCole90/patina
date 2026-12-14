import sys, urllib.request
URL = "http://172.18.0.10:3000/api/v1/users/self/colors/x"
def ok(body):
    req = urllib.request.Request(URL, data=body.encode(), method="PUT", headers={"Content-Type": "application/json"})
    try:
        return urllib.request.urlopen(req).status != 500
    except urllib.error.HTTPError as e:
        return e.code != 500
def maxok(gen, lo=1, hi=1500):
    while lo < hi:
        mid = (lo + hi + 1) // 2
        if ok(gen(mid)): lo = mid
        else: hi = mid - 1
    return lo
H, A = '{"a":', '['
cases = {
  "hash leaf 1": lambda n: H*n + '1' + '}'*n,
  "hash leaf {}": lambda n: H*n + '{}' + '}'*n,
  "hash leaf []": lambda n: H*n + '[]' + '}'*n,
  "hash leaf {b:1}": lambda n: H*n + '{"b":1}' + '}'*n,
  "arr leaf 1": lambda n: A*n + '1' + ']'*n,
  "arr leaf {}": lambda n: A*n + '{}' + ']'*n,
  "arr leaf []": lambda n: A*n + ']'*n,
  "pairs [{ leaf 1": lambda n: '[{"a":'*n + '1' + '}]'*n,
  "pairs [{ leaf {}": lambda n: '[{"a":'*n + '{}' + '}]'*n,
  "pairs [{ leaf []": lambda n: '[{"a":'*n + '[]' + '}]'*n,
  "pairs {[ leaf 1": lambda n: '{"a":['*n + '1' + ']}'*n,
  "pairs {[ leaf {}": lambda n: '{"a":['*n + '{}' + ']}'*n,
  "obj root then arrays leaf 1": lambda n: '{"a":' + A*n + '1' + ']'*n + '}',
  "obj root then arrays leaf {}": lambda n: '{"a":' + A*n + '{}' + ']'*n + '}',
  "hash wide leaf {}": lambda n: H*n + '{}' + ',"z":1}' * n,
}
for name in (sys.argv[1:] or cases):
    print(name, maxok(cases[name]), flush=True)
