#!/usr/bin/env python3
"""Makes native/src/csp_hosts.rs from src/main/csp/index.ts, so both apps allow the same hosts."""
import re
from pathlib import Path

root = Path(__file__).resolve().parent.parent
text = (root / "src/main/csp/index.ts").read_text()
lists = {}

def expand(value):
    out = []
    for spread, quoted, name in re.findall(r'\.\.\.(\w+)|"([^"]+)"|(\w+)', value):
        out += [quoted] if quoted else lists[spread or name]
    return out

for name, value in re.findall(r"export const (\w+) = (\[[^\]]*\]);", text):
    lists[name] = expand(value)
body = re.search(r"CspPolicies: PolicyMap = \{(.*?)\n\};", text, re.S)[1]
rows = re.findall(r'^    "([^"]+)": (\w+|\[[^\]]*\]),', body, re.M)
expected = len(re.findall(r'^\s+"[^"]+":', body, re.M))
assert len(rows) == expected, f"read {len(rows)} of {expected} hosts"
lines = [f'    ("{host}", "{" ".join(expand(value))}"),' for host, value in rows]
(root / "native/src/csp_hosts.rs").write_text(
    "// Made from src/main/csp/index.ts (tools/native-csp.py); don't edit by hand.\n"
    "pub const HOSTS: &[(&str, &str)] = &[\n" + "\n".join(lines) + "\n];\n")
print(len(rows), "hosts")
