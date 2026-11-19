"""Write a scrubbed JSON fixture from stdin. No network or raw capture file is needed."""
import hashlib
import json
import re
import sys
from pathlib import Path


def digest(value):
    return hashlib.sha256(str(value).casefold().encode()).hexdigest()


def fake_name(value):
    if not value or value.startswith("Fixture_"):
        return value
    return "Fixture_" + digest(value)[:10]


def fake_id(value):
    if not str(value).isdigit() or int(value) <= 0 or 8100000000000 <= int(value) < 8200000000000:
        return value
    number = 8100000000000 + int(digest(value)[:12], 16) % 100000000000
    return str(number) if isinstance(value, str) else number


def fake_code(value):
    if not value or value.startswith(("<", "facefeed")):
        return value
    if value.isdigit():
        if value.startswith("990099"):
            return value
        return ("990099" + str(int(digest(value), 16)))[:len(value)]
    if re.fullmatch(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", value):
        return "facefeed-0000-4000-8000-" + digest(value)[:12]
    if len(value) < 8:
        return value  # Explicit short synthetic and malformed parser cases.
    return ("facefeed" + digest(value))[:len(value)]


def scrub_text(text):
    text = re.sub(r"""(?i)(data-machine-id\s*=\s*)(["'])([^"']+)\2""",
                  lambda m: m[1] + m[2] + machine_id(m[3]) + m[2], text)
    text = re.sub(r"(?i)(<!--\s*MachineID:\s*)([0-9a-f-]{36})", lambda m: m[1] + machine_id(m[2]), text)
    # Redirects often contain the same link several times, including URL-encoded copies.
    text = re.sub(r"(?i)((?:privateServerLinkCode|linkCode|accessCode|[?&]code|%3fcode|%26code)(?:=|%3d))([\w-]+)",
                  lambda m: m[1] + fake_code(m[2]), text)
    text = re.sub(r"(?i)((?:/users/|(?:userId|followUserId)(?:=|%3d)))(\d+)", lambda m: m[1] + fake_id(m[2]), text)
    text = re.sub(r"(?i)(userIds=)([\d,]+)", lambda m: m[1] + ",".join(fake_id(x) for x in m[2].split(",")), text)
    # Preserve tag structure, including whether the metadata uses content or data-token.
    def meta(match):
        tag = match[0]
        if re.search(r"(?i)csrf|data-token\s*=", tag):
            tag = re.sub(r"""(?i)((?:content|data-token)\s*=\s*)(["'])(.*?)\2""",
                         lambda m: m[1] + m[2] + csrf(m[3]) + m[2], tag)
        return tag
    return re.sub(r"(?is)<meta\b[^>]*>", meta, text)


def csrf(value):
    if value.startswith("<"):
        return "<synthetic-csrf>"
    if not value or value.startswith("FakeCsrf"):
        return value
    return "FakeCsrf" + digest(value)[:4]


def machine_id(value):
    return value if value.startswith("facefeed-") else "facefeed-0000-4000-8000-" + digest(value)[:12]


HEADERS = {"authorization", "cookie", "set-cookie", "x-csrf-token", "roblox-machine-id"}


def scrub(value, key="", user=False, headshot=False):
    field = key.lower().replace("_", "")
    if isinstance(value, list):
        if len(value) == 2 and isinstance(value[0], str) and value[0].lower() in HEADERS:
            return [value[0], scrub(value[1], value[0])]
        return [scrub(item, key, user, headshot) for item in value]
    if isinstance(value, dict):
        label = str(value.get("name", "")).lower()
        if label in HEADERS and "value" in value:
            value = {**value, "value": scrub(value["value"], label)}
        if "csrf" in label and "content" in value:
            value = {**value, "content": csrf(value["content"])}
        if isinstance(value.get("login"), str):
            # Recorded GitHub user objects repeat the login in their API links and avatar URLs.
            login = value["login"]
            for k, v in list(value.items()):
                if isinstance(v, str) and k.endswith("url"):
                    value[k] = v.replace("/" + login, "/" + fake_name(login))
            if isinstance(value.get("avatar_url"), str):
                value["avatar_url"] = "/fixture-avatar/{size}.png"
            if "node_id" in value:
                value["node_id"] = fake_name(str(value["node_id"]))
        person = any(k in value for k in ("login", "username", "displayName", "display_username", "requestedUsername"))
        person |= str(value.get("type") or value.get("typeName")).lower() == "user"
        return {k: scrub(v, k, person or (user and field in ("creator", "owner")), headshot) for k, v in value.items()}
    if field in ("userid", "userids", "posterid", "lastposterid", "followuserid") or (field == "id" and user) or (field == "targetid" and headshot):
        return fake_id(value)
    if not isinstance(value, str):
        return value
    if field in ("login", "username", "usernames", "displayname", "displayusername", "requestedusername", "combinedname", "lastposterusername") or (field == "name" and user):
        return fake_name(value)
    if field in ("x-csrf-token", "data-token", "csrf-token"):
        return csrf(value)
    if field == "roblox-machine-id":
        return machine_id(value)
    if field in ("privateserverlinkcode", "linkcode", "accesscode", "sharecode", "code") and len(value) >= 10:
        return fake_code(value)
    if field in ("cookie", "authorization"):
        return "<redacted>"
    if field == "set-cookie":
        return re.sub(r"^([^=;]+)=[^;]*", r"\1=<redacted>", value)
    if field in ("cooked", "blurb", "excerpt") and value:
        return "<p>Fixture post</p>" if field == "cooked" else "Fixture text"
    if field == "avatartemplate" and value:
        return "/fixture-avatar/{size}.png"
    if field == "body" and value.lstrip().startswith(("{", "[")):
        try:
            nested = json.loads(value)
        except ValueError:
            pass
        else:
            cleaned = scrub(nested, headshot=headshot)
            if cleaned != nested:
                return json.dumps(cleaned, ensure_ascii=False)
    return scrub_text(value)


def record(text, path):
    data = scrub(json.loads(text), headshot="thumbnail" in path.name or "headshot" in path.name)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    record(sys.stdin.read(), Path(sys.argv[1]))

