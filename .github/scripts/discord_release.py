"""Posts the newest section of RELEASE_NOTES.md to Discord.

Usage: discord_release.py VERSION RELEASE_URL
Needs DISCORD_WEBHOOK_URL in the environment; does nothing without it.
"""
import json
import os
import sys
import urllib.request

version, release_url = sys.argv[1], sys.argv[2]
hook = os.environ.get("DISCORD_WEBHOOK_URL", "").strip()
if not hook:
    print("No DISCORD_WEBHOOK_URL secret, skipping the Discord post.")
    sys.exit(0)

with open("RELEASE_NOTES.md", encoding="utf-8") as f:
    lines = f.read().splitlines()

# The newest section is the first "# " heading up to the next one.
start = next(i for i, l in enumerate(lines) if l.startswith("# "))
end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("# ")), len(lines))
title = lines[start][2:].strip()
body = lines[start + 1:end]

# The notes are wrapped at ~75 columns; Discord keeps every line break,
# so join wrapped lines back into one line per paragraph or bullet.
out = []
for line in body:
    s = line.strip()
    if not s:
        if out and out[-1] != "":
            out.append("")
        continue
    starts_item = s.startswith(("* ", "- ", "#", ">")) or s[:3].rstrip(".").isdigit()
    if out and out[-1] != "" and not starts_item:
        out[-1] += " " + s
    else:
        out.append(line.rstrip() if starts_item and line.startswith(" ") else s)
text = "\n".join(out).strip()
text += f"\n\n**[Download {version}]({release_url})** or [play in the browser](https://crspytopgn.github.io/openmcm2/play/)"
if len(text) > 4000:
    text = text[:3990].rsplit("\n", 1)[0] + f"\n\n[Read the rest]({release_url})"

payload = {
    "username": "OpenMCM2",
    "embeds": [{
        "title": title,
        "url": release_url,
        "description": text,
        "color": 0x9DB84A,
    }],
    "allowed_mentions": {"parse": []},
}
req = urllib.request.Request(
    hook,
    data=json.dumps(payload).encode(),
    headers={"Content-Type": "application/json", "User-Agent": "OpenMCM2-release"},
)
with urllib.request.urlopen(req) as r:
    print("Posted to Discord:", r.status)
