"""架构体量与复杂度棘轮检查（G-04 / G-05 / G-09 / H-049）：生产行数、内联测试行数、too_many_lines 与 CSS 渐变。"""
from __future__ import annotations

from . import core, css_guard, rust_deps
from .rust_lines import (  # noqa: F401
    _scan_too_many_lines_allows,
    _split_lf,
    _strip_rust_code,
    rust_arch_metrics,
    rust_line_stats,
    rust_prod_code,
    rust_prod_lines,
)

_COMPONENT_DEFAULTS = {"useState": 8, "useRef": 8, "props": 15}


def _validate_extra_baselines(raw: dict, baseline_rel: str, seen: set[str]) -> list[str]:
    """校验 arch-baseline.json 中前端复杂度（G-06）与死代码/死 Token（H-045）基线的格式与路径有效性。"""
    errors: list[str] = []
    comp = raw.get("component_complexity", {})
    if not isinstance(comp, dict):
        errors.append(f"{baseline_rel}: component_complexity 必须是对象。")
    else:
        for key, limits in comp.items():
            file_part, sep, sym = str(key).partition("#")
            if not sep or not sym or file_part not in seen:
                errors.append(f"{baseline_rel}: component_complexity[{key}] 路径无效或文件不存在。")
                continue
            if not isinstance(limits, dict) or not limits:
                errors.append(f"{baseline_rel}: component_complexity[{key}] 必须是非空对象。")
                continue
            for metric, val in limits.items():
                default_max = _COMPONENT_DEFAULTS.get(metric)
                if default_max is None:
                    errors.append(f"{baseline_rel}: component_complexity[{key}] 含未知指标 {metric!r}。")
                elif not isinstance(val, int) or isinstance(val, bool) or val <= default_max:
                    errors.append(
                        f"{baseline_rel}: component_complexity[{key}].{metric}={val!r} 须为大于 {default_max} 的整数。"
                    )

    dead_exports = raw.get("dead_exports", [])
    if not isinstance(dead_exports, list):
        errors.append(f"{baseline_rel}: dead_exports 必须是数组。")
    else:
        for entry in dead_exports:
            file_part, sep, sym = str(entry).partition("#") if isinstance(entry, str) else ("", "", "")
            if not sep or not sym or file_part not in seen:
                errors.append(f"{baseline_rel}: dead_exports 条目 {entry!r} 格式无效或目标文件不存在。")

    dead_reexports = raw.get("dead_reexports", {})
    if not isinstance(dead_reexports, dict):
        errors.append(f"{baseline_rel}: dead_reexports 必须是对象。")
    else:
        for p, val in dead_reexports.items():
            if p not in seen:
                errors.append(f"{baseline_rel}: dead_reexports[{p}] 文件不存在或不在扫描范围内。")
            elif not isinstance(val, int) or isinstance(val, bool) or val <= 0:
                errors.append(f"{baseline_rel}: dead_reexports[{p}] 必须是正整数。")

    unused_tokens = raw.get("unused_css_tokens", [])
    if not isinstance(unused_tokens, list) or any(
        not isinstance(t, str) or not t.startswith("--") for t in unused_tokens
    ):
        errors.append(f"{baseline_rel}: unused_css_tokens 必须是 `--` 开头的 CSS Token 字符串数组。")

    control_rhythm = raw.get("control_rhythm", {})
    if not isinstance(control_rhythm, dict):
        errors.append(f"{baseline_rel}: control_rhythm 必须是对象。")
    else:
        for p, val in control_rhythm.items():
            if p not in seen:
                errors.append(f"{baseline_rel}: control_rhythm[{p}] 文件不存在或不在扫描范围内。")
            elif not isinstance(val, int) or isinstance(val, bool) or val <= 0:
                errors.append(f"{baseline_rel}: control_rhythm[{p}] 必须是正整数。")
    return errors


def check_arch(policy: dict) -> tuple[list[str], list[str]]:
    """G-04/G-05/G-09/H-049 架构棘轮与 CSS 渐变门禁。"""
    cfg = policy.get("arch") or {}
    if not cfg:
        return [], []
    max_lines = int(cfg.get("max_prod_lines", 650))
    warn_lines_raw = cfg.get("warn_prod_lines")
    warn_lines = int(warn_lines_raw) if warn_lines_raw is not None else None
    max_inline_tests_raw = cfg.get("max_inline_test_lines")
    max_inline_tests = int(max_inline_tests_raw) if max_inline_tests_raw is not None else None
    globs = cfg.get("globs") or []
    css_globs = cfg.get("css_globs") or []
    line_globs = [*globs, *css_globs]
    exclude = cfg.get("exclude") or []
    baseline_rel = cfg.get("baseline")

    errors: list[str] = []
    warns: list[str] = []
    raw_baseline: dict | None = None
    baseline: dict[str, int] = {}
    allow_baseline: dict[str, int] = {}
    inline_test_baseline: dict[str, int] = {}
    if baseline_rel:
        bpath = core.ROOT / baseline_rel
        if bpath.exists():
            raw = core.read_json(bpath)
            if not isinstance(raw, dict) or not isinstance(raw.get("max_prod_lines"), dict):
                return [f"{baseline_rel}: 格式错误，须包含 max_prod_lines 对象。"], []
            raw_baseline = raw
            for p, v in raw["max_prod_lines"].items():
                if not isinstance(v, int) or isinstance(v, bool):
                    errors.append(f"{baseline_rel}: max_prod_lines[{p}] 必须是整数。")
                elif v <= max_lines:
                    errors.append(f"{baseline_rel}: {p} 基线上限 {v} 不大于默认上限 {max_lines}，无需登记请移除。")
                else:
                    baseline[p] = v
            raw_allows = raw.get("allow_too_many_lines", {})
            if not isinstance(raw_allows, dict):
                return [f"{baseline_rel}: allow_too_many_lines 必须是对象。"], []
            for p, v in raw_allows.items():
                if not isinstance(v, int) or isinstance(v, bool):
                    errors.append(f"{baseline_rel}: allow_too_many_lines[{p}] 必须是整数。")
                elif v <= 0:
                    errors.append(f"{baseline_rel}: {p} 的 allow_too_many_lines 基线 {v} ≤ 0，无需登记请移除。")
                else:
                    allow_baseline[p] = v
            raw_inline = raw.get("max_inline_test_lines", {})
            if not isinstance(raw_inline, dict):
                return [f"{baseline_rel}: max_inline_test_lines 必须是对象。"], []
            if max_inline_tests is not None:
                for p, v in raw_inline.items():
                    if not isinstance(v, int) or isinstance(v, bool):
                        errors.append(f"{baseline_rel}: max_inline_test_lines[{p}] 必须是整数。")
                    elif v <= max_inline_tests:
                        errors.append(
                            f"{baseline_rel}: {p} 的 max_inline_test_lines 基线 {v} 不大于默认上限 {max_inline_tests}，无需登记请移除。"
                        )
                    else:
                        inline_test_baseline[p] = v

    all_repo_files = core.all_files()
    changed_paths: set[str] | None = None
    seen: set[str] = set()
    seen_rs: set[str] = set()
    for p in all_repo_files:
        if not core.match_any(p, line_globs) or core.match_any(p, exclude):
            continue
        f = core.ROOT / p
        if not f.is_file():
            continue
        seen.add(p)
        try:
            text = f.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if p.endswith(".rs"):
            seen_rs.add(p)
            lines, inline_test_lines, outer_allows, inner_allows = rust_arch_metrics(text)
            if inner_allows > 0:
                errors.append(
                    f"{p}: 禁止使用文件/模块级 `#![allow(...)]` 绕过 clippy::too_many_lines 门禁。"
                )
            allow_limit = allow_baseline.get(p, 0)
            if outer_allows > allow_limit:
                errors.append(
                    f"{p}: 生产代码存在 {outer_allows} 处 clippy::too_many_lines 豁免"
                    f"（基线上限 {allow_limit}）。请拆小函数，禁止新增 allow 绕过门禁。"
                )
            elif p in allow_baseline and outer_allows == 0:
                warns.append(
                    f"{p}: clippy::too_many_lines 豁免已清零，请从 {baseline_rel} 的 allow_too_many_lines 移除该条目。"
                )
            elif p in allow_baseline and outer_allows < allow_limit:
                warns.append(
                    f"{p}: clippy::too_many_lines 豁免已降至 {outer_allows} 处（低于基线 {allow_limit}），"
                    f"建议同步收紧 {baseline_rel}。"
                )
            if max_inline_tests is not None:
                if p in inline_test_baseline:
                    tlimit = inline_test_baseline[p]
                    if inline_test_lines > tlimit:
                        errors.append(
                            f"{p}: 内联 #[cfg(test)] 行数 {inline_test_lines} 超出基线棘轮上限 {tlimit}"
                            f"（默认上限 {max_inline_tests}，H-049）。请迁出至 tests.rs 或 tests/。"
                        )
                    elif inline_test_lines <= max_inline_tests:
                        warns.append(
                            f"{p}: 内联测试已降至 {inline_test_lines} 行（≤ {max_inline_tests}），"
                            f"请从 {baseline_rel} 的 max_inline_test_lines 移除该条目。"
                        )
                    elif inline_test_lines < tlimit:
                        warns.append(
                            f"{p}: 内联测试已降至 {inline_test_lines} 行（低于基线 {tlimit}），建议同步收紧 {baseline_rel}。"
                        )
                elif inline_test_lines > max_inline_tests:
                    errors.append(
                        f"{p}: 生产源文件内联 #[cfg(test)] 达 {inline_test_lines} 行（上限 {max_inline_tests}，H-049）。"
                        "请迁出至同级 tests.rs 或 tests/ 目录。"
                    )
        else:
            lines = len(_split_lf(text.replace("\r\n", "\n").replace("\r", "\n")))
        if p in baseline:
            limit = baseline[p]
            if lines > limit:
                errors.append(
                    f"{p}: 生产有效行数 {lines} 超出基线棘轮上限 {limit}（新文件默认上限 {max_lines}）。请拆分模块，禁止反弹。"
                )
            elif lines <= max_lines:
                warns.append(f"{p}: 已降至 {lines} 行（≤ 默认上限 {max_lines}），请从 {baseline_rel} 移除该基线条目。")
            elif lines < limit:
                warns.append(f"{p}: 已降至 {lines} 行（低于基线 {limit}），建议同步收紧 {baseline_rel} 棘轮上限。")
        elif lines > max_lines:
            errors.append(f"{p}: 生产有效行数 {lines} 超出上限 {max_lines}。请拆分为更小模块。")
        elif warn_lines is not None and lines > warn_lines:
            if changed_paths is None:
                changed_paths = core.changed_paths()
            if p in changed_paths:
                warns.append(f"{p}: 生产有效行数 {lines}（超过软告警阈值 {warn_lines}，上限 {max_lines}），建议评估拆分。")

    for p in sorted(baseline):
        if p not in seen:
            errors.append(f"{baseline_rel}: max_prod_lines 中 {p} 已不存在或不在扫描范围内，请删除失效基线条目。")
    for p in sorted(allow_baseline):
        if p not in seen_rs:
            errors.append(f"{baseline_rel}: allow_too_many_lines 中 {p} 已不存在或不在扫描范围内，请删除失效基线条目。")
    for p in sorted(inline_test_baseline):
        if p not in seen_rs:
            errors.append(
                f"{baseline_rel}: max_inline_test_lines 中 {p} 已不存在或不在扫描范围内，请删除失效基线条目。"
            )
    if raw_baseline is not None and baseline_rel:
        errors.extend(_validate_extra_baselines(raw_baseline, baseline_rel, seen))

    errors.extend(css_guard.check_css_gradients(policy, all_files=all_repo_files))
    errors.extend(rust_deps.check_rust_deps(core.ROOT))
    return errors, warns
