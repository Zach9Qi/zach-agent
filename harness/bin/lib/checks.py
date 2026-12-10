"""机械检查：文档预算与链接、架构行数棘轮、AI 腔与占位代码、测试完整性、提交信息格式。"""
from __future__ import annotations

import os
import re
from datetime import datetime, timedelta
from pathlib import Path

from . import core
from .arch import check_arch, rust_line_stats, rust_prod_code, rust_prod_lines  # noqa: F401
from .css_guard import check_css_gradients, scan_css_gradients  # noqa: F401

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
COMMIT_TYPES = "feat|fix|refactor|perf|test|docs|build|ci|chore|revert"
COMMIT_RE = re.compile(rf"^({COMMIT_TYPES})(\([a-z0-9._/-]+\))?!?: (.+)$")
_TASK_ROW_RE = re.compile(
    r"^\|\s*(T-\d{3})\s*\|\s*\[[^\]]+\]\(([^)\s]+)\)\s*\|\s*([a-z]+)?",
    re.IGNORECASE,
)
_TASK_ID_RE = re.compile(r"(?<![A-Za-z0-9])(T-\d{3})(?![A-Za-z0-9])")
_BRANCH_TASK_RE = re.compile(r"^task/(T-\d{3})(?:-|$)", re.IGNORECASE)
_SPI_CONTRACT_RE = re.compile(r"\b(?:AgentEvent|Storage)\b")
_MIN_WAIVER_REASON_LEN = 10


# ---------- 文档 ----------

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


def _active_branch_name() -> str:
    """获取当前任务分支名：PR CI 下优先读 GITHUB_HEAD_REF（checkout 默认 detached HEAD），其余读 git。"""
    head_ref = (os.environ.get("GITHUB_HEAD_REF") or "").strip()
    if head_ref:
        return head_ref
    r = core.git("branch", "--show-current")
    return r.stdout.strip() if r.returncode == 0 else ""


def _spec_registry(root: Path) -> tuple[set[str], dict[str, tuple[str, str]]]:
    """返回 (所有已登记任务号集合, 活跃任务表 {task_id: (spec_rel_path, risk)})。"""
    specs_dir = root / "docs" / "specs"
    if not specs_dir.is_dir():
        return set(), {}
    registered: set[str] = set()
    active: dict[str, tuple[str, str]] = {}
    index_files = [specs_dir / "README.md", *sorted(specs_dir.glob("archive-M*.md"))]
    for idx_file in index_files:
        if not idx_file.is_file():
            continue
        is_active = idx_file.name == "README.md"
        for line in idx_file.read_text(encoding="utf-8").splitlines():
            m = _TASK_ROW_RE.match(line.strip())
            if not m:
                continue
            tid = m.group(1).upper()
            registered.add(tid)
            if is_active:
                rel_spec = f"docs/specs/{m.group(2).lstrip('./')}"
                risk = (m.group(3) or "").strip().lower()
                active[tid] = (rel_spec, risk)
    return registered, active


def _check_spec_hygiene(root: Path) -> tuple[list[str], list[str]]:
    """H-042 与 H-048：校验活跃/变更 spec 的任务号引用、任务分支状态与高风险 SPI 改动提醒。"""
    errors: list[str] = []
    warns: list[str] = []
    registered, active = _spec_registry(root)
    if not registered:
        return errors, warns

    changed_paths = set(core.changes().keys()) if core.head() else set()
    active_paths = {spec_path for spec_path, _ in active.values()}
    targets = sorted(
        p for p in (active_paths | changed_paths)
        if p.startswith("docs/specs/T-") and p.endswith(".md") and (root / p).is_file()
    )

    active_risk_by_path = {spec_path: risk for spec_path, risk in active.values()}
    for p in targets:
        text = (root / p).read_text(encoding="utf-8")
        missing = sorted({m.group(1) for m in _TASK_ID_RE.finditer(text)} - registered)
        if missing:
            errors.append(
                f"{p}: 引用了未在 docs/specs/README.md 或 archive-M*.md 登记的任务号：{', '.join(missing)}。"
            )
        meta = frontmatter(text) or {}
        is_high = active_risk_by_path.get(p) == "high" or str(meta.get("risk", "")).lower() == "high"
        if is_high and p in changed_paths and _SPI_CONTRACT_RE.search(text):
            warns.append(
                f"{p}: high 风险 spec 涉及 AgentEvent/Storage，请核对全仓穷举 match 与 trait 实现 crate（如 crates/approval-policy、crates/storage-sqlite）。"
            )

    branch = _active_branch_name()
    bm = _BRANCH_TASK_RE.match(branch)
    if bm:
        tid = bm.group(1).upper()
        spec_rel = active[tid][0] if tid in active else None
        if spec_rel is None:
            matches = sorted((root / "docs" / "specs").glob(f"{tid}-*.md"))
            if len(matches) == 1:
                spec_rel = matches[0].relative_to(root).as_posix()
        if spec_rel and (root / spec_rel).is_file():
            meta = frontmatter((root / spec_rel).read_text(encoding="utf-8")) or {}
            status = str(meta.get("status", "")).lower()
            if status != "done":
                msg = f"{spec_rel}: 任务分支 {branch} 对应 spec 状态仍为 {status or '缺失'}，合并前请将 frontmatter status 改为 done。"
                if os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
                    errors.append(msg)
                else:
                    warns.append(msg)
    return errors, warns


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
                warns.append(f"{p}: 超过 {policy['stale_days']} 天未更新，请核对是否仍准确。")
        except ValueError:
            errors.append(f"{p}: updated 必须是 YYYY-MM-DD")

    spec_errs, spec_warns = _check_spec_hygiene(root)
    errors += spec_errs
    warns += spec_warns
    return errors, warns


def _is_test_code(path: str, policy: dict) -> bool:
    test_globs = (policy.get("tests") or {}).get("globs") or []
    return (
        core.match_any(path, test_globs)
        or path.startswith(("src/test/", "e2e/", "harness/tests/"))
        or "/tests/" in path
        or path.endswith("/tests.rs")
    )


def check_pr_size(policy: dict) -> list[str]:
    """软门禁：统计非文档/非锁文件的生产改动行数、总代码行数与文件数，超限时提醒拆分。"""
    cfg = policy.get("pr_size") or {}
    max_prod_lines = int(cfg.get("max_prod_lines", 800))
    max_lines = int(cfg.get("max_code_lines", 2000))
    max_files = int(cfg.get("max_files", 30))
    code_files = 0
    code_lines = 0
    prod_lines = 0
    for p, ch in core.changes().items():
        if p.startswith("docs/") or p.endswith((".md", ".lock")) or p.endswith("package-lock.json"):
            continue
        code_files += 1
        delta = len(ch["added"]) + len(ch["removed"])
        code_lines += delta
        if not _is_test_code(p, policy):
            prod_lines += delta
    warns: list[str] = []
    if prod_lines > max_prod_lines:
        warns.append(
            f"PR 生产代码变更偏大：{prod_lines} 行（建议上限 {max_prod_lines} 行）。"
            "涉后端/IPC 与纯 UI 改动请分 PR 交付，避免单会话上下文冲破 500k。"
        )
    if code_lines > max_lines or code_files > max_files:
        warns.append(
            f"PR 代码变更偏大：{code_lines} 行 / {code_files} 个文件（建议上限 {max_lines} 行 / {max_files} 个文件）。"
            "大 PR 会显著拉高主会话与 reviewer 上下文成本，请评估能否按纵切拆分为更小任务。"
        )
    return warns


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

def _load_waivers(policy: dict) -> tuple[dict[str, str], list[str]]:
    cfg = policy["tests"]
    wpath = core.ROOT / cfg["waivers"]
    if not wpath.exists():
        return {}, []
    raw = core.read_json(wpath, None)
    if not isinstance(raw, dict):
        return {}, [f"{cfg['waivers']}: 格式错误，必须是 JSON 对象（路径 -> 删文件豁免理由）。"]
    waivers: dict[str, str] = {}
    errors: list[str] = []
    for p, reason in raw.items():
        if not isinstance(reason, str) or len(reason.strip()) < _MIN_WAIVER_REASON_LEN:
            errors.append(
                f"{cfg['waivers']}: {p} 的豁免理由无效（须至少 {_MIN_WAIVER_REASON_LEN} 字符，列明被删测试函数与替代覆盖）。"
            )
            continue
        waivers[p] = reason.strip()
    return waivers, errors


def test_issues(path: str, ch: dict, policy: dict, *, waivers: dict[str, str] | None = None) -> tuple[list[str], list[str]]:
    """检查单个变更文件的测试完整性：test-waivers.json 仅豁免整文件删除，绝不豁免跳过/独占测试。"""
    cfg = policy["tests"]
    if waivers is None:
        waivers, _ = _load_waivers(policy)
    errors: list[str] = []
    warns: list[str] = []
    banned = re.compile(cfg["banned_pattern"])
    if core.match_any(path, cfg["banned_globs"]):
        for line in ch["added"]:
            if banned.search(line):
                errors.append(f"{path}: 新增了跳过/独占测试 “{line.strip()[:80]}”。不允许关掉测试，修实现。")
                break
    if core.match_any(path, cfg["globs"]):
        if ch["status"] == "D":
            if path not in waivers:
                errors.append(f"{path}: 删除了测试文件。需要人类在 {cfg['waivers']} 登记豁免。")
        else:
            asserts = re.compile(cfg["assert_pattern"])
            removed = sum(1 for l in ch["removed"] if asserts.search(l))
            added = sum(1 for l in ch["added"] if asserts.search(l))
            if removed > added:
                warns.append(f"{path}: 断言净减少 {removed - added} 条（需求变更或精简冗余测试时可接受，请确认未误删核心约束）。")
    return errors, warns


def check_tests(policy: dict) -> tuple[list[str], list[str]]:
    cfg = policy["tests"]
    waivers, errors = _load_waivers(policy)
    warns: list[str] = []
    changed = core.changes()
    deleted_in_diff = {p for p, ch in changed.items() if ch.get("status") == "D"}
    for p in sorted(waivers):
        if (core.ROOT / p).exists():
            errors.append(
                f"{cfg['waivers']}: {p} 仍存在于仓库中，禁止登记在删除豁免清单里，请移除该无效条目。"
            )
        elif p not in deleted_in_diff:
            warns.append(
                f"{cfg['waivers']}: {p} 为历史已删除豁免记录，可在维护 PR 中清理。"
            )
    for p, ch in changed.items():
        e, w = test_issues(p, ch, policy, waivers=waivers)
        errors += e
        warns += w
    return errors, warns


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
