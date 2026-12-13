"""测试体量棘轮、假后端自测禁令与 Rust 重复清单测试守卫（由 `hx check tests` 调用）。"""
from __future__ import annotations

import re
from pathlib import Path

from . import core
from .rust_lines import rust_cfg_test_code, strip_rust_comments

_TAURI_MOCK_TEST_RE = re.compile(r"(^|/)[^/]*tauri-mock[^/]*\.(?:test|spec)\.[^/]+$")
_JS_TEST_OR_SPEC_RE = re.compile(r"\.(?:test|spec)\.[^/]+$")
_RUST_MANIFEST_TEST_ALLOWLIST = frozenset({
    "crates/agent-core/tests/manifest.rs",
    "crates/agent-core/tests/layering.rs",
    "crates/agent-core/tests/common/mod.rs",
})
_CARGO_DIRECT_REF_RE = re.compile(
    r"(?:\.\s*join|Path::new|PathBuf::from|read_to_string|fs::read|File::open|include_str!|include_bytes!)"
    r"\s*\(\s*[^)]*[\"'][^\"']*Cargo\.toml"
)
_FORBID_UNSAFE_TEST_RE = re.compile(r"forbid\s*\(\s*unsafe_code\s*\)")


def _line_count(path: Path) -> int:
    try:
        return len(path.read_text(encoding="utf-8", errors="replace").splitlines())
    except OSError:
        return 0


def _is_standalone_rust_test(path: str) -> bool:
    parts = path.split("/")
    return (
        len(parts) >= 3
        and parts[0] == "crates"
        and path.endswith(".rs")
        and (parts[2] == "tests" or parts[-1] == "tests.rs" or "tests" in parts[2:-1])
    )


def _extract_crates_test_code(path: str, text: str) -> str:
    if _is_standalone_rust_test(path):
        return strip_rust_comments(text)
    if path.startswith("crates/") and "/src/" in path and path.endswith(".rs"):
        return rust_cfg_test_code(text)
    return ""


def _check_tsx_and_app_budgets(
    existing: list[str], existing_set: set[str], budgets: dict,
) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    warns: list[str] = []
    tsx_max = budgets.get("tsx_test_max_lines")
    allowlist_raw = budgets.get("tsx_test_allowlist") or {}
    allowlist = {str(k): int(v) for k, v in allowlist_raw.items()}

    for p, limit in sorted(allowlist.items()):
        if p not in existing_set:
            errors.append(f"harness/policy.json: tests.budgets.tsx_test_allowlist[{p}] 文件不存在，请清理失效白名单。")
            continue
        lines = _line_count(core.ROOT / p)
        if lines > limit:
            errors.append(f"{p}: 组件测试 {lines} 行超出白名单棘轮上限 {limit}（非白名单上限 {tsx_max}），请拆分纯单测或共享夹具。")
        elif tsx_max is not None and lines <= int(tsx_max):
            warns.append(f"{p}: 组件测试已降至 {lines} 行（≤ {tsx_max}），建议从 tests.budgets.tsx_test_allowlist 移除。")

    if tsx_max is not None:
        tsx_limit = int(tsx_max)
        for p in existing:
            if p.startswith("src/") and p.endswith(".test.tsx") and p not in allowlist:
                lines = _line_count(core.ROOT / p)
                if lines > tsx_limit:
                    errors.append(f"{p}: 组件测试 {lines} 行超出上限 {tsx_limit}，请下沉纯函数逻辑或拆分为聚焦单测。")

    app_tests = [
        p for p in existing
        if p.startswith("src/app/") and p.rsplit("/", 1)[-1].startswith("App") and p.endswith(".test.tsx")
    ]
    app_max_files = budgets.get("app_test_max_files")
    if app_max_files is not None and len(app_tests) > int(app_max_files):
        errors.append(
            f"src/app/App*.test.tsx 文件数 {len(app_tests)} 超出上限 {int(app_max_files)}，禁止新增整页 <App /> 重复集成测试。"
        )
    app_max_lines = budgets.get("app_test_max_lines")
    if app_max_lines is not None:
        limit = int(app_max_lines)
        for p in app_tests:
            lines = _line_count(core.ROOT / p)
            if lines > limit:
                errors.append(f"{p}: 顶层 App 集成测试 {lines} 行超出上限 {limit}。")
    return errors, warns


def _check_group_and_e2e_budgets(existing: list[str], budgets: dict) -> list[str]:
    errors: list[str] = []
    mock_max = budgets.get("tauri_mock_max_lines")
    if mock_max is not None:
        mock_lines = sum(_line_count(core.ROOT / p) for p in existing if p.startswith("src/test/tauri-mock/"))
        if mock_lines > int(mock_max):
            errors.append(
                f"src/test/tauri-mock/**: 总行数 {mock_lines} 超出棘轮上限 {int(mock_max)}，禁止在 TS 假后端重造业务校验逻辑。"
            )

    tauri_max = budgets.get("src_tauri_tests_max_lines")
    if tauri_max is not None:
        tauri_lines = sum(_line_count(core.ROOT / p) for p in existing if p.startswith("src-tauri/tests/"))
        if tauri_lines > int(tauri_max):
            errors.append(
                f"src-tauri/tests/**: 总行数 {tauri_lines} 超出棘轮上限 {int(tauri_max)}，禁止非 Tauri 业务逻辑回流壳层集成测试。"
            )

    e2e_specs = [p for p in existing if p.startswith("e2e/") and p.endswith(".spec.ts")]
    e2e_max_files = budgets.get("e2e_max_files")
    if e2e_max_files is not None and len(e2e_specs) > int(e2e_max_files):
        errors.append(f"e2e/*.spec.ts 文件数 {len(e2e_specs)} 超出上限 {int(e2e_max_files)}。")
    e2e_spec_max = budgets.get("e2e_spec_max_lines")
    e2e_total_max = budgets.get("e2e_total_max_lines")
    e2e_total = 0
    for p in e2e_specs:
        lines = _line_count(core.ROOT / p)
        e2e_total += lines
        if e2e_spec_max is not None and lines > int(e2e_spec_max):
            errors.append(f"{p}: E2E 用例文件 {lines} 行超出上限 {int(e2e_spec_max)}，业务逻辑请下沉至单测。")
    if e2e_total_max is not None and e2e_total > int(e2e_total_max):
        errors.append(f"e2e/*.spec.ts: 总行数 {e2e_total} 超出棘轮上限 {int(e2e_total_max)}。")
    return errors


def _check_rust_duplicate_manifest_tests(existing: list[str]) -> list[str]:
    errors: list[str] = []
    for p in existing:
        if not p.startswith("crates/") or not p.endswith(".rs") or p in _RUST_MANIFEST_TEST_ALLOWLIST:
            continue
        if not (_is_standalone_rust_test(p) or "/src/" in p):
            continue
        try:
            text = (core.ROOT / p).read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        test_code = _extract_crates_test_code(p, text)
        if not test_code:
            continue
        has_cargo_read = (
            _CARGO_DIRECT_REF_RE.search(test_code) is not None
            or ("Cargo.toml" in test_code and ("CARGO_MANIFEST_DIR" in test_code or "toml::" in test_code))
        )
        if has_cargo_read:
            errors.append(f"{p}: 禁止在 crates/ 测试中手工读取或解析 Cargo.toml（已由 rust_deps.py 统一守护）。")
        if _FORBID_UNSAFE_TEST_RE.search(test_code):
            errors.append(f"{p}: 禁止在 crates/ 测试中手工扫描 forbid(unsafe_code)（已由 rust_deps.py 统一守护）。")
    return errors


def check_test_budgets_and_patterns(policy: dict) -> tuple[list[str], list[str]]:
    """校验测试体量棘轮上限、禁止新增假后端自测以及 Rust 重复 Cargo.toml/unsafe 检查测试。"""
    existing = sorted(p for p in core.all_files() if (core.ROOT / p).is_file())
    existing_set = set(existing)
    errors: list[str] = []
    warns: list[str] = []

    for p in existing:
        if _TAURI_MOCK_TEST_RE.search(p) or (p.startswith("src/test/tauri-mock/") and _JS_TEST_OR_SPEC_RE.search(p)):
            errors.append(f"{p}: 禁止新增 tauri-mock 自测文件（假后端只保留最薄命令 stub）。")

    budgets = (policy.get("tests") or {}).get("budgets") or {}
    if budgets:
        if not existing:
            errors.append("core.all_files() 返回空文件列表，无法执行测试体量守卫（请检查 git 索引与 ROOT 配置）。")
        b_errs, b_warns = _check_tsx_and_app_budgets(existing, existing_set, budgets)
        errors += b_errs
        warns += b_warns
        errors += _check_group_and_e2e_budgets(existing, budgets)

    errors += _check_rust_duplicate_manifest_tests(existing)
    return errors, warns
