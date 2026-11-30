"""机械检查：文档预算与链接、AI 腔与占位代码、测试完整性、提交信息格式。"""
from __future__ import annotations

import re
from datetime import datetime, timedelta

from . import core

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
SPEC_ROW = re.compile(
    r"^\|\s*(T-\d+)\s*\|\s*\[([^\]]+)\]\(([^)\s]+)\)\s*\|\s*([^|]+?)\s*\|\s*([^|]+?)\s*\|\s*([^|]+?)\s*\|$"
)
COMMIT_TYPES = "feat|fix|refactor|perf|test|docs|build|ci|chore|revert"
COMMIT_RE = re.compile(rf"^({COMMIT_TYPES})(\([a-z0-9._/-]+\))?!?: (.+)$")


# ---------- 文档 ----------

def parse_spec_table(text: str) -> list[dict]:
    """解析 docs/specs/README.md 任务表，返回 [{id, title, spec, status, risk, deps}]。"""
    rows: list[dict] = []
    for line in text.splitlines():
        m = SPEC_ROW.match(line.strip())
        if m:
            rows.append({
                "id": m.group(1),
                "title": m.group(2).strip(),
                "spec": m.group(3).strip(),
                "status": m.group(4).strip(),
                "risk": m.group(5).strip(),
                "deps": m.group(6).strip(),
            })
    return rows


def frontmatter(text: str) -> dict | None:
    if not text.startswith("---"):
        return None
    end = text.find("\n---", 3)
    if end == -1:
        return None
    meta = {}
    for line in text[3:end].splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            meta[k.strip()] = v.strip()
    return meta


def check_docs(policy: dict) -> tuple[list[str], list[str]]:
    errors, warns = [], []
    root = core.ROOT
    for b in policy["doc_budgets"]:
        for f in root.glob(b["glob"]):
            text = f.read_text(encoding="utf-8")
            n = len(text.splitlines())
            if n > b["max_lines"]:
                errors.append(f"{f.relative_to(root).as_posix()}: {n} 行，超出预算 {b['max_lines']} 行。"
                              "把细节拆到子文档并在索引里链接。")
            max_chars = b.get("max_chars")
            if max_chars is not None and len(text) > max_chars:
                errors.append(f"{f.relative_to(root).as_posix()}: {len(text)} 字符，超出预算 {max_chars} 字符。"
                              "把已完成条目移到 completed/，或把细节拆到子文档并在索引里链接。")

    md_files = [p for p in core.all_files() if p.endswith(".md") and not p.startswith("node_modules/")]
    linked: set[str] = set()
    for p in md_files:
        f = root / p
        if not f.is_file():
            continue
        text = f.read_text(encoding="utf-8")
        for m in LINK.finditer(text):
            target = m.group(1).split("#", 1)[0]
            if not target or re.match(r"^[a-z]+:", target):
                continue
            dest = (f.parent / target).resolve()
            r = core.rel(dest)
            if r is None or not dest.exists():
                errors.append(f"{p}: 链接失效 -> {m.group(1)}")
            else:
                linked.add(r)

    cutoff = datetime.now() - timedelta(days=policy["stale_days"])
    for p in md_files:
        if not p.startswith("docs/"):
            continue
        name = p.rsplit("/", 1)[-1]
        if name != "README.md" and p not in linked:
            errors.append(f"{p}: 孤立文档，没有被任何索引链接。在 docs/README.md 或所在目录的 README.md 里加链接。")
        meta = frontmatter((root / p).read_text(encoding="utf-8"))
        if not meta or "status" not in meta or "updated" not in meta:
            errors.append(f"{p}: 缺少 frontmatter（status / updated）。参考 harness/templates/ 下的模板。")
            continue
        try:
            if meta["status"] == "active" and datetime.strptime(meta["updated"], "%Y-%m-%d") < cutoff:
                warns.append(f"{p}: 超过 {policy['stale_days']} 天未更新，请 gardener 核对是否仍准确。")
        except ValueError:
            errors.append(f"{p}: updated 必须是 YYYY-MM-DD")

    active = [p for p in md_files if p.startswith("docs/exec-plans/active/") and not p.endswith("README.md")]
    if len(active) > policy["max_active_exec_plans"]:
        errors.append(f"进行中的执行计划有 {len(active)} 个，上限 {policy['max_active_exec_plans']}。先收尾再开新计划。")

    specs_readme = root / "docs" / "specs" / "README.md"
    if specs_readme.is_file():
        for row in parse_spec_table(specs_readme.read_text(encoding="utf-8")):
            spec_file = (specs_readme.parent / row["spec"]).resolve()
            if not spec_file.is_file():
                continue
            spec_meta = frontmatter(spec_file.read_text(encoding="utf-8")) or {}
            table_done = row["status"].lower() == "done"
            spec_done = str(spec_meta.get("status", "")).lower() == "done"
            if table_done != spec_done:
                rel_spec = core.rel(spec_file) or row["spec"]
                errors.append(
                    f"{rel_spec}: 任务表状态为 {row['status']!r}，但 spec frontmatter status 为 "
                    f"{spec_meta.get('status')!r}；done 状态必须两端同步。"
                )
    return errors, warns


# ---------- AI 腔 / 占位代码 ----------

def _slop_rules(policy: dict):
    return [(r["id"], re.compile(r["pattern"]), r["files"], r["message"]) for r in policy["slop"]["rules"]]


def scan_lines(path: str, lines: list[str], policy: dict) -> list[str]:
    cfg = policy["slop"]
    if core.match_any(path, cfg["exclude"]) or not any(path.endswith(s) for s in cfg["text_suffixes"]):
        return []
    issues = []
    for rid, rx, files, msg in _slop_rules(policy):
        if not core.match_any(path, files):
            continue
        for line in lines:
            m = rx.search(line)
            if m:
                issues.append(f"{path}: [{rid}] “{m.group(0)}” — {msg}")
                break
    return issues


def check_slop(policy: dict, all_files: bool = False) -> list[str]:
    issues = []
    if all_files:
        for p in core.all_files():
            f = core.ROOT / p
            try:
                issues += scan_lines(p, f.read_text(encoding="utf-8").splitlines(), policy)
            except (OSError, UnicodeDecodeError):
                continue
    else:
        for p, ch in core.changes().items():
            issues += scan_lines(p, ch["added"], policy)
    return issues


# ---------- 测试完整性 ----------

def test_issues(path: str, ch: dict, policy: dict) -> list[str]:
    cfg = policy["tests"]
    waivers = core.read_json(core.ROOT / cfg["waivers"], {}) or {}
    if path in waivers:
        return []
    out = []
    banned = re.compile(cfg["banned_pattern"])
    if core.match_any(path, cfg["banned_globs"]):
        for line in ch["added"]:
            if banned.search(line):
                out.append(f"{path}: 新增了跳过/独占测试 “{line.strip()[:80]}”。不允许关掉测试，修实现。")
                break
    if core.match_any(path, cfg["globs"]):
        if ch["status"] == "D":
            out.append(f"{path}: 删除了测试文件。需要人类在 {cfg['waivers']} 登记豁免。")
        else:
            asserts = re.compile(cfg["assert_pattern"])
            removed = sum(1 for l in ch["removed"] if asserts.search(l))
            added = sum(1 for l in ch["added"] if asserts.search(l))
            if removed > added:
                out.append(f"{path}: 断言净减少 {removed - added} 条。测试只能加强；"
                           "若行为确实变了，在 spec 里写明并由 reviewer 在审查中确认。")
    return out


def check_tests(policy: dict) -> list[str]:
    issues = []
    for p, ch in core.changes().items():
        issues += test_issues(p, ch, policy)
    return issues


# ---------- 提交信息 ----------

def check_commit_msg(text: str) -> list[str]:
    lines = [l for l in text.splitlines() if not l.startswith("#")]
    subject = next((l.strip() for l in lines if l.strip()), "")
    if subject.startswith(("Merge ", "Revert \"", "fixup!", "squash!")):
        return []
    m = COMMIT_RE.match(subject)
    if not m:
        return [f"提交标题格式应为 `类型(范围): 中文描述`，类型取 {COMMIT_TYPES}。当前：{subject!r}"]
    errs = []
    if not core.CJK.search(m.group(3)):
        errs.append("提交描述必须用中文。")
    if len(subject) > 72:
        errs.append(f"提交标题 {len(subject)} 字符，上限 72。细节写进正文。")
    return errs
