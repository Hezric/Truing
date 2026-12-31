# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Run from the product root. Successful --release writes only the publishable body."""

import os
import re
import struct
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit


def require(ok, rule, detail):
    if not ok:
        raise SystemExit(f"{rule}: {detail}")


def github(path):
    import json
    import subprocess

    return json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]
    ))


def verified_update(title, sha, pr, login):
    if not sha:
        return False
    if re.fullmatch(r"chore\(deps(?:-dev)?\): bump .+", title):
        bot = "dependabot[bot]"
    else:
        return False
    if pr and login != bot:
        return False

    commit = github(f"commits/{sha}")
    if not (commit["sha"] == sha and commit["commit"]["verification"]["verified"]
            and (commit["author"] or {}).get("login") == bot
            and (commit["committer"] or {}).get("login") == "web-flow"):
        return False
    if pr:
        return True
    match = re.search(r" \(#(\d+)\)$", title)
    if match:
        pull = github(f"pulls/{match[1]}")
        return pull["user"]["login"] == bot and pull["merge_commit_sha"] == sha and pull["merged"]
    return any(p["user"]["login"] == bot and p["head"]["sha"] == sha
               for p in github(f"commits/{sha}/pulls"))


def message(text, pr=False, sha=None, login=None):
    title, _, body = text.partition("\n")
    if len(title) > 72 and verified_update(title, sha, pr, login):
        return
    pattern = r"(?:feat|fix|perf|refactor|docs|style|test|build|ci|chore|revert)\([a-z0-9][a-z0-9.-]*\)!?: [a-z].*"
    require(
        len(title) <= 72 and re.fullmatch(pattern, title), "commit-header-length", title
    )
    if len(title) > 50:
        print(f"warning: {len(title)} character header", file=sys.stderr)
    if pr or re.search(r" \(#\d+\)$", title):
        body = re.sub(r"<!--.*?-->", "", body, flags=re.S)
        residue = re.sub(
            r"(?i)\b(?:pull request|pr|version|release)\b|v?\d+\.\d+\.\d+(?:[-+][\w.-]+)?|#\d+",
            "",
            body,
        )
        require(re.search(r"\w", residue) or verified_update(title, sha, pr, login),
                "commit-pr-body-nonempty", title)


def dependabot(path):
    if not path.exists():
        return
    # The template uses block mappings with one commit policy per update.
    text = re.sub(r"(?m)[ \t]*#.*$", "", path.read_text(encoding="utf8"))
    starts = re.search(r"(?m)^updates:\s*\n([ \t]*)- ", text)
    items = re.split(r"(?m)^" + starts[1] + r"- +", text)[1:] if starts else []
    rule = "dependabot-commit-format"
    require(items, rule, path)
    for item in items:
        policy = re.search(
            r"(?m)^([ \t]+)commit-message:[ \t]*\n((?:\1[ \t]+.*\n?|\n)+)", item
        )
        fields = (
            dict(
                re.findall(
                    r"(?m)^\s*(prefix|include):\s*['\"]?([\w-]+)['\"]?[ \t]*$",
                    policy[2],
                )
            )
            if policy
            else {}
        )
        require(
            fields == {"prefix": "chore", "include": "scope"},
            rule,
            item.splitlines()[0],
        )


class Links(HTMLParser):
    def __init__(self, text):
        super().__init__()
        self.refs = []
        self.anchors = set()
        self.feed(text)
        for image, alt, url in re.findall(
            r'(!?)\[([^\]\n]*)\]\(([^)\s]+)(?:\s+"[^"]*")?\)', text
        ):
            self.refs.append((bool(image), alt, url))
        for heading in re.findall(r"(?m)^#{1,6} +(.+)", text):
            slug = re.sub(r"[^\w -]", "", heading.lower().strip()).replace(" ", "-")
            name = slug
            i = 0
            while name in self.anchors:
                i += 1
                name = f"{slug}-{i}"
            self.anchors.add(name)

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "img":
            self.refs.append((True, a.get("alt") or "", a.get("src") or ""))
        if tag == "a" and a.get("href"):
            self.refs.append((False, "", a["href"]))
        self.anchors.update(filter(None, (a.get("name"), a.get("id"))))


def parse(path):
    text = path.read_text(encoding="utf8")
    text = re.sub(r"(?m)^(#{1,6} .+)$", lambda m: m[0].replace("`", ""), text)
    visible = re.sub(
        r"(?ms)^```.*?^```[^\n]*|^~~~.*?^~~~[^\n]*|<!--.*?-->|`[^`\n]+`", "", text
    )
    return text, Links(visible)


def _git_tracked_files(root):
    index = root / ".git" / "index"
    if index.is_file():
        try:
            data = index.read_bytes()
            sig, ver, count = struct.unpack_from(">4sII", data, 0)
            if sig == b"DIRC" and ver in (2, 3):
                pos = 12
                paths = []
                for _ in range(count):
                    flags = struct.unpack_from(">H", data, pos + 60)[0]
                    name_start = pos + 64 if (ver >= 3 and (flags & 0x4000)) else pos + 62
                    name_len = flags & 0x0FFF
                    name_end = (
                        name_start + name_len
                        if name_len < 0x0FFF
                        else data.index(b"\x00", name_start)
                    )
                    paths.append(data[name_start:name_end].decode("utf8"))
                    pos += (name_end - pos + 8) & ~7
                # Fall back to git if split-index extension ("link") is present.
                limit = len(data) - 20
                split = False
                while pos + 8 <= limit:
                    ext = data[pos : pos + 4]
                    size = struct.unpack_from(">I", data, pos + 4)[0]
                    if ext == b"link":
                        split = True
                        break
                    pos += 8 + size
                if not split:
                    return paths
        except (OSError, ValueError, struct.error, UnicodeDecodeError):
            pass
    import subprocess

    return [
        name
        for name in subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
        .decode("utf8")
        .split("\0")
        if name
    ]


def private_patterns():
    terms = os.environ.get("PRODUCT_PRIVATE_TERMS", "").splitlines()
    if os.name == "nt" and not os.environ.get("CI"):
        terms.append(Path.home().name)
    patterns = []
    for term in filter(None, (t.strip() for t in terms)):
        parts = list(filter(None, re.split(r"[\s_-]+", term)))
        if parts:
            variants = re.escape(term) + "|" + r"[\s_-]*".join(map(re.escape, parts))
            boundary = r"[A-Za-z0-9_]"
            pattern = r"(?:" + variants + ")"
            if term.isascii():
                pattern = "(?<!" + boundary + ")" + pattern + "(?!" + boundary + ")"
            patterns.append(re.compile(pattern, re.I))
    return patterns


def documents(root, package, private, library=False):
    root = root.resolve()
    pair = "readme-bilingual-pair"
    offline = "offline-package-and-anchors"
    screen = "readme-locale-screenshots"
    privacy = "readme-hygiene-and-privacy"
    readmes = [root / "README.md", root / "README.zh-CN.md"]
    require(all(p.is_file() for p in readmes), offline if package else pair, root)
    tracked_files = None
    if not package:
        dependabot(root / ".github/dependabot.yml")
        patterns = private_patterns() if not private else []
        for entry in root.iterdir():
            require(entry.name.casefold() not in {".agent-state", ".local-state"}, privacy, entry)
        for path in ("AppData/Local", ".local/share/repos", "E:/Temp/git-worktrees"):
            current = root
            for part in path.split("/"):
                if not current.is_dir() or current.is_symlink():
                    break
                current = next((p for p in current.iterdir() if p.name.casefold() == part.casefold()), None)
                if current is None:
                    break
            else:
                require(False, privacy, current)
        tracked_files = _git_tracked_files(root)
        if not private:
            tracked = tracked_files
            require(
                not any(Path(name).name == "verdicts.json" for name in tracked if name),
                privacy, "verdicts.json",
            )
            for name in tracked if patterns else []:
                path = root / name
                if not name or not path.is_file() or path.is_symlink():
                    continue
                data = path.read_bytes()
                if b"\0" in data:
                    continue
                try:
                    text = data.decode("utf8")
                except UnicodeDecodeError:
                    continue
                require(not any(pattern.search(text) for pattern in patterns), privacy, path)
        if not private:
            for name in tracked_files:
                require(
                    not {".local-state", ".agent-state"}.intersection(name.lower().split("/")),
                    privacy,
                    name,
                )
    docs = {p: parse(p) for p in readmes}
    for i, p in enumerate(readmes):
        text, links = docs[p]
        if not library:
            maintainer = (
                r"(?im)\bRELEASE_KEYSTORE_\w*|^\s*#{1,6}\s*"
                r"(?:release signing\b|\u53d1\u5e03\u7b7e\u540d|\u7b7e\u540d\u5bc6\u94a5)"
                r"|\bapksigner\s+sign\b|\bkeytool\s+-gen(?:key|keypair)\b"
                r"|\bsdkmanager\s+(?:['\"\w]|--install)"
            )
            require(not re.search(maintainer, text), "readme-no-maintainer-internals",
                    f"{p}: move maintainer setup to CONTRIBUTING.md")
        other = readmes[1 - i]
        require(
            any(
                not img
                and urlsplit(u).path in (other.name, "./" + other.name)
                and not urlsplit(u).scheme
                and not urlsplit(u).netloc
                for img, _, u in links.refs
            ),
            pair,
            p,
        )
        last = re.sub(
            r"\[([^]]+)\]\([^)]+\)|<[^>]+>", r"\1", text.strip().splitlines()[-1]
        )
        require(
            not re.fullmatch(
                r"(?i)\s*(releases?|发布|下载)\s*[·|•]\s*(contributing|贡献指南|参与贡献)\s*[·|•]\s*(mit|license|许可协议)\s*",
                last,
            ),
            "readme-no-redundant-footer",
            p,
        )
        if not private:
            leak = re.search(
                r"(?i)(?:\b[a-z]:[\\/]|\\\\[\w.-]+\\|/(?:Users|home)/[^/\s]+/|file:///|https?://(?:localhost|127\.0\.0\.1|10\.\d+\.\d+\.\d+|192\.168\.\d+\.\d+|172\.(?:1[6-9]|2\d|3[01])\.\d+\.\d+|[\w.-]+\.(?:lan|internal|local))(?=[:/\s)]|$))",
                text,
            )
            leak = leak or re.search(
                r"(?i)(?:\.config[/\\]truing\b|\b127\.0\.0\.1:\d+\b)", text
            )
            denied = os.environ.get("PRODUCT_PRIVATE_TERMS", "").splitlines()
            if os.name == "nt" and not os.environ.get("CI"):
                denied.append(Path.home().name)
            require(
                not leak
                and not any(
                    t.strip()
                    and re.search(
                        r"(?<!\w)" + re.escape(t.strip()) + r"(?!\w)", text, re.I
                    )
                    for t in denied
                ),
                privacy,
                p,
            )
    paths = list(readmes)
    if not package:
        tracked = [name for name in tracked_files if name.endswith(".md")]
        paths += [root / name for name in tracked if root / name not in docs]
        if (root / "AGENTS.md").exists() and root / "AGENTS.md" not in paths:
            paths.append(root / "AGENTS.md")
    screenshots = {p: set() for p in readmes}
    for p in paths:
        if not p.is_file():
            continue
        links = docs[p][1] if p in docs else parse(p)[1]
        for image, alt, url in links.refs:
            u = urlsplit(url)
            if image and p in readmes:
                require(alt.strip() and url, screen, p)
            if u.scheme or u.netloc:
                if image and p in readmes:
                    require(
                        u.hostname in {"img.shields.io", "shields.io"}
                        or u.path.endswith("/badge.svg"),
                        screen,
                        url,
                    )
                continue
            target = (p.parent / unquote(u.path)).resolve() if u.path else p
            if p not in readmes and target not in readmes:
                continue
            require(
                target.is_relative_to(root) and target.exists(),
                screen if image and not package else offline,
                url,
            )
            if image and p in readmes:
                locale = "en" if p == readmes[0] else "zh-CN"
                require(
                    target.is_file()
                    and (
                        target.stem in {"icon", "logo", "badge"}
                        or target.stem.endswith("." + locale)
                    ),
                    screen,
                    url,
                )
                if target.stem.endswith("." + locale):
                    screenshots[p].add(target.stem.removesuffix("." + locale))
            if u.fragment and target.suffix.lower() == ".md":
                anchors = (docs[target] if target in docs else parse(target))[1].anchors
                require(unquote(u.fragment) in anchors, offline, url)

    require(
        screenshots[readmes[0]] == screenshots[readmes[1]],
        screen,
        "unpaired screenshots",
    )


def notes(version):
    text = Path("CHANGELOG.md").read_text(encoding="utf8")
    sections = re.split(r"(?m)^## +", text)[1:]
    matches = [
        s.partition("\n")[2]
        for s in sections
        if re.fullmatch(
            rf"\[{re.escape(version)}\](?: +[-–] +\d{{4}}-\d{{2}}-\d{{2}})?",
            s.split("\n")[0].strip(),
        )
    ]
    rule = "release-notes-structure"
    require(len(matches) == 1, rule, version)
    body = matches[0].strip()
    groups = re.split(r"(?m)^### +[^\n]+\n", body)
    require(
        len(groups) > 1
        and groups[0].strip()
        and not groups[0].lstrip().startswith(("#", "-", "*"))
        and all(re.search(r"(?m)^[-*] +\S", g) for g in groups[1:])
        and not re.search(r"\n(?:[ \t]*\n){3}", matches[0]),
        rule,
        version,
    )
    require(not re.search(r"(?m)^[-*] .+ \(#\d+\)$", body), rule, version)
    print(body)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        documents(Path.cwd(), False, False)
    else:
        import argparse

        parser = argparse.ArgumentParser()
        mode = parser.add_mutually_exclusive_group()
        mode.add_argument("--message")
        mode.add_argument("--pr", action="store_true")
        mode.add_argument("--release")
        mode.add_argument("--package", type=Path)
        parser.add_argument("--private", action="store_true")
        parser.add_argument("--library", action="store_true")
        args = parser.parse_args()
        if args.message is not None:
            message(args.message)
        elif args.pr:
            message(os.environ["PR_TITLE"] + "\n\n" + os.environ["PR_BODY"], True,
                    os.getenv("PR_HEAD"), os.getenv("PR_LOGIN"))
        elif args.release:
            notes(args.release)
        else:
            documents(args.package or Path.cwd(), bool(args.package), args.private, args.library)
