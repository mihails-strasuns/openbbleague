#!/usr/bin/env python3
"""Check every requirement and user story, and write a Markdown report.

Meant to run before a branch lands (scripts/check.sh runs it). See docs/requirements/README.md
and docs/stories/README.md for the rules this script enforces.

Requirements
------------
A requirement lives in one of two places:

1. A test (preferred). A Rust test named `req_<component>_<nnn>[_anything]` is requirement
   COMPONENT-NNN, and its `///` doc comment states it, starting with `COMPONENT-NNN:`. Several tests can
   share an ID; one of them carries the statement.
     - HOLDS:      every test with the ID passed.
     - FAILS:      a test failed, the build failed, or no test with the ID states it.
2. docs/requirements/<component>.md, only while no test checks it:
     - FAILS:      a test with its ID exists. The requirement then belongs to the test alone;
                   delete the entry.
     - UNVERIFIED: otherwise, unless --agent asks `claude -p` to judge it. Agent verdicts are
                   labelled as judgment, not proof.

User stories
------------
Each docs/stories/*.md (but README.md) with `Status: template` is skipped. Tests named
`story_<stem>_*` exercise a story; a failing one fails it. With --agent, `claude -p` judges the
whole story. Otherwise it is UNVERIFIED. A failing draft story is reported but never fails the
gate.

Exit code: 1 if the gate fails (anything FAILS; with --strict, anything UNVERIFIED). Otherwise 0.

Usage:
    scripts/verify-requirements.py [--out report.md] [--agent] [--strict] [--repo PATH]
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

REQ_LINE = re.compile(r"^- \*\*(?P<id>[A-Z]+-\d{3})\*\*(?P<rest>.*)$")
TEST_FN = re.compile(r"^\s*(?:pub\s+)?fn\s+(?P<name>(?P<kind>req|story)_\w+)\s*\(")
REQ_NAME = re.compile(r"^req_([a-z]+)_(\d{3})")
TEST_RESULT = re.compile(r"^test (?P<name>\S+) \.\.\. (?P<res>ok|FAILED|ignored)\b")
FAIL_HEADER = re.compile(r"^---- (?P<name>\S+) stdout ----$")
STATUS_LINE = re.compile(r"^Status:\s*(?P<s>\w+)\s*$", re.IGNORECASE)

HOLDS, FAILS, UNVERIFIED, DRAFT, TEMPLATE = "HOLDS", "FAILS", "UNVERIFIED", "DRAFT", "TEMPLATE"
ICON = {HOLDS: "✅", FAILS: "❌", UNVERIFIED: "⚪", DRAFT: "✏️", TEMPLATE: "➖"}


@dataclass
class Item:
    """A requirement or a story, as the report shows it."""
    id: str
    text: str
    section: str
    source: str  # "test", "doc" or "story"
    status: str = UNVERIFIED
    comment: str = ""
    method: str = ""  # "tests", "agent" or ""
    tests: list[str] = field(default_factory=list)
    path: str = ""  # a story's file, relative to the repo


@dataclass
class TestFn:
    name: str
    path: Path
    doc: str


# Parsing

def parse_doc_requirements(folder: Path) -> list[Item]:
    reqs: list[Item] = []
    if not folder.is_dir():
        return reqs
    for path in sorted(folder.glob("*.md")):
        if path.name.lower() == "readme.md":
            continue
        section, current = path.stem.upper(), None
        for line in path.read_text(encoding="utf-8").splitlines():
            if line.startswith("# "):
                section = line[2:].strip()
                continue
            m = REQ_LINE.match(line)
            if m:
                current = Item(m.group("id"), m.group("rest").lstrip(":").strip(), section, "doc")
                reqs.append(current)
            elif current and line.startswith("  ") and line.strip():
                current.text += " " + line.strip()
            else:
                current = None
    ids = [r.id for r in reqs]
    dupes = {i for i in ids if ids.count(i) > 1}
    if dupes:
        sys.exit(f"duplicate requirement ids in docs/requirements: {', '.join(sorted(dupes))}")
    return reqs


def discover_tests(repo: Path) -> list[TestFn]:
    found: list[TestFn] = []
    for rs in sorted(repo.rglob("*.rs")):
        if "target" in rs.parts or ".git" in rs.parts:
            continue
        lines = rs.read_text(encoding="utf-8", errors="replace").splitlines()
        for i, line in enumerate(lines):
            m = TEST_FN.match(line)
            if not m:
                continue
            doc: list[str] = []
            j = i - 1
            while j >= 0 and lines[j].strip().startswith(("///", "#[")):
                s = lines[j].strip()
                if s.startswith("///"):
                    doc.insert(0, s[3:].strip())
                j -= 1
            found.append(TestFn(m.group("name"), rs.relative_to(repo), " ".join(d for d in doc)))
    return found


def test_requirements(tests: list[TestFn], sections: dict[str, str]) -> dict[str, Item]:
    """Requirements carried by tests, keyed by ID, with the statement from a doc comment."""
    out: dict[str, Item] = {}
    for t in tests:
        m = REQ_NAME.match(t.name)
        if not m:
            continue
        rid = f"{m.group(1).upper()}-{m.group(2)}"
        item = out.setdefault(rid, Item(rid, "", sections.get(m.group(1).upper(),
                                                              m.group(1).upper()), "test"))
        item.tests.append(t.name)
        stated = re.match(rf"^{re.escape(rid)}:\s*(.*)$", t.doc)
        if stated and not item.text:
            # The statement is the doc comment's first paragraph: a blank `///` line ends it.
            item.text = stated.group(1).split("  ")[0].strip()
    return out


def parse_stories(folder: Path, repo: Path) -> list[Item]:
    stories: list[Item] = []
    if not folder.is_dir():
        return stories
    for path in sorted(folder.glob("*.md")):
        if path.name.lower() == "readme.md":
            continue
        lines = path.read_text(encoding="utf-8").splitlines()
        title = next((l[2:].strip() for l in lines if l.startswith("# ")), path.stem)
        status = next((m.group("s").lower() for l in lines if (m := STATUS_LINE.match(l))), "")
        item = Item(path.stem, title, "User stories", "story", path=str(path.relative_to(repo)))
        item.comment = status  # resolved in apply_story_results
        stories.append(item)
    return stories


# Running tests

@dataclass
class TestRun:
    ran: bool
    results: dict[str, str] = field(default_factory=dict)   # short fn name -> ok/FAILED/ignored
    failures: dict[str, str] = field(default_factory=dict)  # short fn name -> captured output
    error: str = ""                                          # why the run did not happen or broke


def run_cargo_tests(repo: Path) -> TestRun:
    if not (repo / "Cargo.toml").exists():
        return TestRun(False, error="no Cargo.toml at the repo root")
    if not shutil.which("cargo"):
        return TestRun(False, error="cargo is not installed")
    proc = subprocess.run(
        ["cargo", "test", "--workspace", "--no-fail-fast", "--",
         "req_", "story_", "--test-threads=1"],
        cwd=repo, capture_output=True, text=True,
    )
    out = proc.stdout + "\n" + proc.stderr
    run = TestRun(True)
    current_fail: str | None = None
    buf: list[str] = []
    for line in out.splitlines():
        m = TEST_RESULT.match(line)
        if m:
            run.results[m.group("name").split("::")[-1]] = m.group("res")
        h = FAIL_HEADER.match(line)
        if h:
            if current_fail:
                run.failures[current_fail] = "\n".join(buf)
            current_fail, buf = h.group("name").split("::")[-1], []
            continue
        if current_fail is not None:
            if line.startswith("---- ") or line.strip() == "failures:":
                run.failures[current_fail] = "\n".join(buf)
                current_fail, buf = None, []
            else:
                buf.append(line)
    if current_fail:
        run.failures[current_fail] = "\n".join(buf)
    if proc.returncode != 0 and not run.results:
        # Nothing ran at all, so this is a build failure, not a test failure.
        errs = [l for l in out.splitlines() if l.startswith("error")]
        run.error = "build failed: " + ("; ".join(errs[:3]) or out.strip()[-300:])
    return run


def panic_summary(output: str) -> str:
    """Extract the useful line(s) of a test failure: the panic message or the assert values."""
    lines = [l.strip() for l in output.splitlines() if l.strip()]
    for i, l in enumerate(lines):
        if "panicked at" in l:
            return " ".join(lines[i + 1:i + 4]) or l
    return " ".join(lines[:3])


def judge_tests(item: Item, run: TestRun) -> None:
    """Set HOLDS or FAILS (or UNVERIFIED if they could not run) from the item's tests."""
    item.method = "tests"
    if not run.ran:
        item.status, item.comment = UNVERIFIED, f"tests not run: {run.error}"
        return
    if run.error:
        item.status, item.comment = FAILS, run.error
        return
    failed = [t for t in item.tests if run.results.get(t) == "FAILED"]
    missing = [t for t in item.tests if t not in run.results]
    ignored = [t for t in item.tests if run.results.get(t) == "ignored"]
    if failed:
        item.status = FAILS
        item.comment = "; ".join(f"`{t}`: {panic_summary(run.failures.get(t, ''))}"
                                 for t in failed)
    elif len(missing) == len(item.tests):
        item.status, item.comment = UNVERIFIED, "tests did not run (cfg-gated or filtered?)"
    else:
        item.status = HOLDS
        notes = []
        if ignored:
            notes.append(f"ignored: {', '.join(ignored)}")
        if missing:
            notes.append(f"did not run: {', '.join(missing)}")
        item.comment = "; ".join(notes)


def apply_requirement_results(docs: list[Item], by_test: dict[str, Item], run: TestRun) -> None:
    for r in docs:
        if r.id in by_test:
            r.status, r.method = FAILS, "tests"
            r.tests = by_test[r.id].tests
            r.comment = ("duplicated: tests carry this requirement; move the statement into "
                         "their doc comment and delete the entry")
            continue
        r.status, r.comment = UNVERIFIED, "no test; needs a test or --agent"
    doc_ids = {r.id for r in docs}
    for rid, r in by_test.items():
        if rid in doc_ids:
            continue
        judge_tests(r, run)
        if not r.text:
            r.status = FAILS
            r.text = "(no statement)"
            r.comment = (f"no test states it: give one of {', '.join(r.tests)} a doc comment "
                         f"starting `{rid}:`")


def apply_story_results(stories: list[Item], tests: list[TestFn], run: TestRun) -> None:
    for s in stories:
        status, s.comment = s.comment, ""
        prefix = "story_" + s.id.replace("-", "_")
        s.tests = [t.name for t in tests if t.name == prefix or t.name.startswith(prefix + "_")]
        if status == "template":
            s.status, s.comment = TEMPLATE, ""
            continue
        if status not in ("draft", "active"):
            s.status, s.comment = FAILS, f"`Status:` must be draft, active or template, not '{status}'"
            continue
        if s.tests:
            judge_tests(s, run)
            if s.status == HOLDS:
                s.status, s.comment = UNVERIFIED, "its tests pass; the whole story needs --agent"
        else:
            s.status, s.comment = UNVERIFIED, "needs --agent"
        if status == "draft" and s.status != FAILS:
            s.status = DRAFT
        elif status == "draft":
            s.comment = "draft: " + s.comment


# Agent

REQ_PROMPT = """You are verifying one requirement of the project in the current directory.
Read docs/goals.md for context, then inspect the code under crates/ (and data/ if relevant).

Requirement {id}: {text}

Decide whether the CURRENT code satisfies this requirement's premise. If the code does not
implement the feature yet, the verdict is "fails". Answer with exactly one line of JSON and
nothing else:
{{"verdict": "holds" | "fails" | "unknown", "comment": "<one or two sentences: why>"}}"""

STORY_PROMPT = """You are checking one user story against the project in the current directory.
Read docs/goals.md for context and the story in {path}, then inspect the code under crates/ (and
data/ if relevant), including its tests.

Decide whether the CURRENT system can carry a person through the whole story, from start to
end, through its library and CLI. Every step the story relies on must be supported; a missing
step means "fails". Answer with exactly one line of JSON and nothing else:
{{"verdict": "holds" | "fails" | "unknown", "comment": "<two or three sentences: why, naming any missing step>"}}"""


def ask_agent(repo: Path, item: Item, prompt: str) -> None:
    try:
        proc = subprocess.run(
            ["claude", "-p", prompt, "--allowedTools", "Read,Grep,Glob"],
            cwd=repo, capture_output=True, text=True, timeout=900,
        )
        line = next((l for l in reversed(proc.stdout.splitlines()) if l.strip().startswith("{")), "")
        verdict = json.loads(line)
    except Exception as e:  # noqa: BLE001: report every agent problem as unverified
        item.comment += f"; agent check failed: {e}"
        return
    v = str(verdict.get("verdict", "unknown")).lower()
    item.method = "agent"
    item.status = {"holds": HOLDS, "fails": FAILS}.get(v, UNVERIFIED)
    item.comment = str(verdict.get("comment", "")).strip()


def agent_verify(repo: Path, docs: list[Item], stories: list[Item]) -> None:
    todo_reqs = [r for r in docs if r.status == UNVERIFIED]
    todo_stories = [s for s in stories if s.status in (UNVERIFIED, DRAFT)]
    if not shutil.which("claude"):
        for i in todo_reqs + todo_stories:
            i.comment += "; agent check skipped: `claude` CLI not found"
        return
    for r in todo_reqs:
        ask_agent(repo, r, REQ_PROMPT.format(id=r.id, text=r.text))
    for s in todo_stories:
        draft = s.status == DRAFT
        ask_agent(repo, s, STORY_PROMPT.format(path=s.path))
        if draft and s.status != FAILS:
            s.status = DRAFT


# Report

def cell(s: str) -> str:
    return s.replace("|", "\\|").replace("\n", " ").strip()


def git_ref(repo: Path) -> str:
    try:
        return subprocess.run(["git", "rev-parse", "--abbrev-ref", "HEAD"], cwd=repo,
                              capture_output=True, text=True).stdout.strip() + " @ " + \
               subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo,
                              capture_output=True, text=True).stdout.strip()
    except OSError:
        return "unknown"


def gate_failures(items: list[Item], stories: list[Item], strict: bool) -> int:
    bad = sum(i.status == FAILS for i in items)
    bad += sum(s.status == FAILS and not s.comment.startswith("draft:") for s in stories)
    if strict:
        bad += sum(i.status == UNVERIFIED for i in items + stories)
    return bad


def render(items: list[Item], stories: list[Item], repo: Path, strict: bool) -> str:
    count = {s: sum(r.status == s for r in items) for s in (HOLDS, FAILS, UNVERIFIED)}
    in_tests = sum(r.source == "test" for r in items)
    live = [s for s in stories if s.status != TEMPLATE]
    gate = "PASS" if gate_failures(items, stories, strict) == 0 else "FAIL"
    out = [
        "# Requirements verification report",
        "",
        f"- **Gate:** {gate}{' (strict: unverified counts as failure)' if strict else ''}",
        f"- **Revision:** {git_ref(repo)}",
        f"- **Run:** {dt.datetime.now().astimezone().strftime('%Y-%m-%d %H:%M %Z')}",
        f"- **Requirements:** {ICON[HOLDS]} {count[HOLDS]} holds · {ICON[FAILS]} {count[FAILS]} "
        f"fails · {ICON[UNVERIFIED]} {count[UNVERIFIED]} unverified · {len(items)} in all, "
        f"{in_tests} carried by tests",
        f"- **User stories:** {len(live)} checked "
        f"({', '.join(f'{sum(s.status == k for s in live)} {k.lower()}' for k in (HOLDS, FAILS, UNVERIFIED, DRAFT))}), "
        f"{len(stories) - len(live)} template",
        "",
    ]
    by_section: dict[str, list[Item]] = {}
    for r in sorted(items, key=lambda r: (r.id.split("-")[0], r.id)):
        by_section.setdefault(r.section, []).append(r)
    for section, rows in by_section.items():
        out += [f"## {section}", "", "| ID | Status | Via | Requirement | Comment |",
                "|---|---|---|---|---|"]
        for r in rows:
            out.append(f"| {r.id} | {ICON[r.status]} {r.status} | {r.method or '-'} | "
                       f"{cell(r.text)} | {cell(r.comment) or '-'} |")
        out.append("")
    if live:
        out += ["## User stories", "", "| Story | Status | Via | Title | Comment |",
                "|---|---|---|---|---|"]
        for s in live:
            out.append(f"| [{s.id}]({s.path}) | {ICON[s.status]} {s.status} | {s.method or '-'} | "
                       f"{cell(s.text)} | {cell(s.comment) or '-'} |")
        out.append("")
    return "\n".join(out)


def component_sections(folder: Path) -> dict[str, str]:
    """Component code -> section title, from the README's component table: the code and the
    scope up to its first colon (`MODEL: Data model`)."""
    sections: dict[str, str] = {}
    readme = folder / "README.md"
    if readme.exists():
        for line in readme.read_text(encoding="utf-8").splitlines():
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) >= 3 and re.fullmatch(r"[A-Z]+", cells[0]):
                sections[cells[0]] = f"{cells[0]}: {cells[1].split(':')[0]}"
    return sections


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", type=Path, default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--out", type=Path, help="write the report here (default: stdout)")
    ap.add_argument("--agent", action="store_true",
                    help="ask `claude -p` about untested requirements and about user stories")
    ap.add_argument("--strict", action="store_true", help="unverified items fail the gate")
    args = ap.parse_args()

    repo = args.repo.resolve()
    req_dir = repo / "docs" / "requirements"
    sections = component_sections(req_dir)
    docs = parse_doc_requirements(req_dir)
    for r in docs:
        r.section = sections.get(r.id.split("-")[0], r.section)
    tests = discover_tests(repo)
    by_test = test_requirements(tests, sections)
    stories = parse_stories(repo / "docs" / "stories", repo)
    run = run_cargo_tests(repo)
    apply_requirement_results(docs, by_test, run)
    apply_story_results(stories, tests, run)
    if args.agent:
        agent_verify(repo, docs, stories)

    doc_ids = {r.id for r in docs}
    items = docs + [r for rid, r in by_test.items() if rid not in doc_ids]
    report = render(items, stories, repo, args.strict)
    if args.out:
        args.out.write_text(report, encoding="utf-8")
    else:
        print(report)
    return 1 if gate_failures(items, stories, args.strict) else 0


if __name__ == "__main__":
    sys.exit(main())
