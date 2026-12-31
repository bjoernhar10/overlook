#!/usr/bin/env python3
"""Anonymise an audit output directory in place.

Replaces IP addresses, MAC addresses, the hostname, user names and process
command lines. Names of interfaces, disks and DRM clients stay readable.
"""
import json
import os
import pwd
import re
import socket
import sys

out = sys.argv[1]

ipv4 = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")
mac = re.compile(r"\b(?:[0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}\b")
# IPv6: at least two colons, hex groups; avoids PCI addresses (0000:03:00.0 has a dot)
ipv6 = re.compile(r"(?<![\w:.])(?:[0-9a-fA-F]{0,4}:){2,7}[0-9a-fA-F]{0,4}(?![\w:.])")

users = set()
try:
    for u in pwd.getpwall():
        if u.pw_uid >= 1000 or u.pw_name == "root":
            users.add(u.pw_name)
except Exception:
    pass
users.add(os.environ.get("USER", ""))
users.discard("")
hosts = {socket.gethostname(), socket.getfqdn()} - {"", "localhost"}


def scrub_text(s):
    s = mac.sub("MAC_ANON", s)
    s = ipv4.sub(lambda m: m.group(0) if m.group(0).startswith(("127.", "0.0.0.0")) else "IP_ANON", s)
    def v6(m):
        t = m.group(0)
        # clock times like 23:33:05 have two colons and no hex letters
        if t.count(":") == 2 and "::" not in t and not re.search(r"[a-fA-F]", t):
            return t
        return "IP6_ANON" if len(t) >= 3 else t
    s = ipv6.sub(v6, s)
    for h in sorted(hosts, key=len, reverse=True):
        s = re.sub(r"\b" + re.escape(h) + r"\b", "HOST_ANON", s)
    return s


def scrub_users(s):
    for u in sorted(users, key=len, reverse=True):
        if len(u) >= 3:
            s = re.sub(r"(?<![\w-])" + re.escape(u) + r"(?![\w-])", "USER_ANON", s)
    return s


def scrub_json(obj):
    if isinstance(obj, dict):
        res = {}
        for k, v in obj.items():
            if k == "cmdline" and isinstance(v, str):
                res[k] = (v.split()[0] if v.split() else "") + (" ..." if len(v.split()) > 1 else "")
                res[k] = scrub_text(res[k])
            elif k in ("user",) and isinstance(v, str):
                res[k] = "USER_ANON" if not v.isdigit() else v
            elif k == "ipv4" and isinstance(v, str):
                res[k] = "IP_ANON"
            else:
                res[k] = scrub_json(v)
        return res
    if isinstance(obj, list):
        return [scrub_json(x) for x in obj]
    if isinstance(obj, str):
        return scrub_text(obj)
    return obj


for root, _dirs, files in os.walk(out):
    for name in files:
        p = os.path.join(root, name)
        if name.endswith(".json") and name.startswith("overlook"):
            try:
                with open(p, encoding="utf-8") as f:
                    data = json.load(f)
            except Exception:
                continue
            with open(p, "w", encoding="utf-8") as f:
                json.dump(scrub_json(data), f, indent=2)
            continue
        try:
            with open(p, encoding="utf-8", errors="replace") as f:
                txt = f.read()
        except OSError:
            continue
        if "\0" in txt:
            continue
        new = scrub_users(scrub_text(txt))
        if name == "top.txt" or name.startswith("iostat"):
            pass
        if new != txt:
            with open(p, "w", encoding="utf-8") as f:
                f.write(new)

# top lists user names in the USER column; replace the column values by position.
tp = os.path.join(out, "raw", "tools", "top.txt")
if os.path.exists(tp):
    lines = open(tp, encoding="utf-8", errors="replace").read().splitlines()
    idx = None
    res = []
    for l in lines:
        parts = l.split()
        if parts[:1] == ["PID"] and "USER" in parts:
            idx = parts.index("USER")
            res.append(l)
            continue
        if idx is not None and len(parts) > idx and parts[0].isdigit():
            l = re.sub(r"^(\s*\d+\s+)\S+", r"\1USER_ANON", l, count=1)
        if l.startswith("top -"):
            l = re.sub(r"(\d+ users?,)", r"\1", l)
        res.append(l)
    open(tp, "w", encoding="utf-8").write("\n".join(res) + "\n")

# process dumps contain 'uid='; uid numbers are kept (not identifying by themselves)
print("anonymised", out)
