#!/usr/bin/env bash
# Rebuild the checked-in canonical requests and verify their MACs with OpenSSL.
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo_root/docs/contracts/fixtures/host-sign-vectors.json" <<'PY'
import hashlib
import json
import subprocess
import sys
from urllib.parse import parse_qsl, quote

with open(sys.argv[1], encoding="utf-8") as fixture:
    vectors = json.load(fixture)

if not vectors:
    sys.exit("no host signature vectors")

for vector in vectors:
    pairs = parse_qsl(vector["query"], keep_blank_values=True, errors="strict")
    pairs.sort(key=lambda item: item[0].encode("utf-8"))
    query = "&".join(
        f"{quote(key, safe='')}={quote(value, safe='')}"
        for key, value in pairs
        if key != "sign"
    )
    body = b"" if vector["method"] == "GET" else vector["body"].encode("utf-8")
    canonical = "\n".join((
        vector["method"], vector["path"], query, vector["timestamp"],
        hashlib.sha256(body).hexdigest(),
    ))
    if canonical != vector["canonical"]:
        sys.exit(f"{vector['name']}: canonical request mismatch")
    key = bytes(vector["key_bytes"]).decode("ascii")
    output = subprocess.run(
        ["openssl", "dgst", "-sha256", "-hmac", key],
        input=canonical.encode("utf-8"), capture_output=True, check=True,
    ).stdout
    signature = output.decode("ascii").split()[-1]
    if signature != vector["signature"]:
        sys.exit(f"{vector['name']}: OpenSSL signature mismatch")
    print(f"{vector['name']} {signature}")
PY
