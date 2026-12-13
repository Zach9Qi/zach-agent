"""Rust 工作区依赖方向与基础边界检查（G-01 / ADR-0026 / ADR-0029 / T-118）。

直接用 Python 标准库 `tomllib` 解析 `Cargo.toml` 与 `Cargo.lock`，零子进程、零编译开销，
替代原编译进 `src-tauri` 宿主二进制的数千行手写 TOML 解析器与源码词法器测试。
"""
from __future__ import annotations

from collections import deque
from pathlib import Path
import tomllib

_SYNC_NO_IO = frozenset({
    "zach-agent", "tauri", "wry", "tao",
    "tokio", "async-std", "smol", "async-io", "mio",
    "reqwest", "hyper", "ureq", "surf", "isahc", "awc", "h2", "rustls", "native-tls",
    "storage-sqlite", "rusqlite", "libsqlite3-sys", "sqlx", "diesel", "sea-orm", "sled", "rocksdb",
    "keyring",
})

_FORBIDDEN_CLOSURES: dict[str, frozenset[str]] = {
    "security-redact": frozenset({
        "agent-core", "runtime-dto", "runtime-config", "agent-runtime", "approval-policy",
        "storage-sqlite", "zach-agent", "tauri", "wry", "tao", "tokio", "async-std", "smol",
        "reqwest", "hyper", "rusqlite", "libsqlite3-sys", "keyring",
    }),
    "workspace-sandbox": frozenset({
        "agent-core", "runtime-dto", "runtime-config", "agent-runtime", "approval-policy",
        "storage-sqlite", "zach-agent", "tauri", "wry", "tao", "tokio", "async-std", "smol",
        "reqwest", "hyper", "rusqlite", "libsqlite3-sys", "keyring",
    }),
    "command-guard": frozenset({
        "agent-core", "runtime-dto", "runtime-config", "agent-runtime", "approval-policy",
        "storage-sqlite", "zach-agent", "tauri", "wry", "tao", "tokio", "async-std", "smol",
        "reqwest", "hyper", "rusqlite", "libsqlite3-sys", "keyring",
    }),
    "agent-runtime": frozenset({
        "zach-agent", "tauri", "wry", "tao", "keyring", "storage-sqlite", "rusqlite", "libsqlite3-sys",
    }),
    "approval-policy": frozenset({
        "tool-fs", "tool-terminal", "runtime-dto", "runtime-config", "agent-runtime",
        "zach-agent", "tauri", "wry", "tao", "keyring", "storage-sqlite", "rusqlite", "libsqlite3-sys",
    }),
    "tool-fs": frozenset({"approval-policy"}),
    "tool-terminal": frozenset({"approval-policy"}),
    "provider-common": frozenset({
        "runtime-dto", "runtime-config", "agent-runtime", "provider-anthropic",
        "provider-openai-chat", "provider-openai-responses", "storage-sqlite", "approval-policy",
        "tool-fs", "tool-terminal", "context-manager", "workspace-sandbox", "command-guard",
        "zach-agent", "tauri", "wry", "tao", "rusqlite", "libsqlite3-sys", "keyring",
    }),
    "context-manager": frozenset({
        "runtime-dto", "runtime-config", "agent-runtime", "approval-policy", "storage-sqlite",
        "provider-anthropic", "provider-openai-chat", "provider-openai-responses", "provider-common",
        "tool-fs", "tool-terminal", "zach-agent", "tauri", "wry", "tao", "tokio", "async-std",
        "smol", "reqwest", "hyper", "rusqlite", "libsqlite3-sys", "keyring",
    }),
    "terminal-pty": frozenset({
        "approval-policy", "tool-fs", "tool-terminal", "tauri", "wry", "tao", "zach-agent",
        "storage-sqlite", "rusqlite", "libsqlite3-sys", "keyring", "runtime-dto", "runtime-config",
        "agent-runtime", "reqwest", "hyper",
    }),
    "runtime-dto": _SYNC_NO_IO | frozenset({
        "runtime-config", "agent-runtime", "approval-policy", "command-guard", "workspace-sandbox",
        "terminal-pty", "provider-common", "provider-anthropic", "provider-openai-chat",
        "provider-openai-responses", "tool-fs", "tool-terminal", "context-manager", "url", "ts-rs",
    }),
    "runtime-config": _SYNC_NO_IO | frozenset({
        "agent-runtime", "approval-policy", "terminal-pty", "provider-common", "provider-anthropic",
        "provider-openai-chat", "provider-openai-responses", "tool-fs", "tool-terminal", "context-manager",
    }),
}

_REQUIRED_OPTIONAL_INACTIVE: dict[str, tuple[str, ...]] = {
    "runtime-dto": ("ts-rs",),
    "zach-agent": ("tauri-plugin-wdio-webdriver", "reqwest", "serde-json"),
}
_NO_DEFAULT_TS_RS_PKGS = ("runtime-dto", "runtime-config", "agent-runtime", "zach-agent")
_FORBID_UNSAFE_CRATES = ("runtime-dto", "runtime-config", "terminal-pty")


def _norm(name: str) -> str:
    return name.strip().lower().replace("_", "-")


def _default_enabled_optional_deps(data: dict) -> set[str]:
    """展开 `[features].default` 传递启用的可选依赖名集合。"""
    features = data.get("features") or {}
    if not isinstance(features, dict):
        return set()
    enabled_deps: set[str] = set()
    visited: set[str] = set()
    queue: deque[str] = deque(["default"])
    while queue:
        feat = queue.popleft()
        if feat in visited:
            continue
        visited.add(feat)
        items = features.get(feat)
        if not isinstance(items, list):
            continue
        for raw in items:
            if not isinstance(raw, str):
                continue
            token = raw.strip()
            if token.startswith("dep:"):
                enabled_deps.add(_norm(token[4:]))
            elif "/" in token:
                head = token.split("/", 1)[0].rstrip("?")
                enabled_deps.add(_norm(head))
            elif token in features:
                queue.append(token)
            else:
                enabled_deps.add(_norm(token))
    return enabled_deps


def _collect_manifest_deps(data: dict) -> tuple[set[str], set[str]]:
    """返回 `(默认激活生产依赖集合, 默认未激活可选依赖集合)`（含 target 依赖，不含 dev/build）。"""
    enabled_opt = _default_enabled_optional_deps(data)
    active: set[str] = set()
    inactive_opt: set[str] = set()
    tables: list[dict] = []
    if isinstance(data.get("dependencies"), dict):
        tables.append(data["dependencies"])
    target = data.get("target")
    if isinstance(target, dict):
        for cfg in target.values():
            if isinstance(cfg, dict) and isinstance(cfg.get("dependencies"), dict):
                tables.append(cfg["dependencies"])
    for tbl in tables:
        for dep_key, spec in tbl.items():
            pkg_name = _norm(spec.get("package", dep_key) if isinstance(spec, dict) else dep_key)
            is_opt = isinstance(spec, dict) and bool(spec.get("optional", False))
            if is_opt and _norm(dep_key) not in enabled_opt and pkg_name not in enabled_opt:
                inactive_opt.add(pkg_name)
            else:
                active.add(pkg_name)
    return active, inactive_opt


def _load_lock_deps(root: Path) -> dict[str, set[str]]:
    lock_path = root / "Cargo.lock"
    if not lock_path.is_file():
        return {}
    try:
        parsed = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return {}
    graph: dict[str, set[str]] = {}
    for pkg in parsed.get("package") or []:
        if not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
            continue
        name = _norm(pkg["name"])
        deps = graph.setdefault(name, set())
        for raw_dep in pkg.get("dependencies") or []:
            if isinstance(raw_dep, str) and raw_dep.strip():
                deps.add(_norm(raw_dep.split()[0]))
    return graph


def _closure_hits(graph: dict[str, set[str]], start: str, forbidden: frozenset[str] | set[str]) -> list[str]:
    hits: list[str] = []
    seen: set[str] = {start}
    queue: deque[tuple[str, list[str]]] = deque([(start, [start])])
    while queue:
        node, path = queue.popleft()
        for nxt in sorted(graph.get(node, ())):
            if nxt in forbidden:
                hits.append(" -> ".join([*path, nxt]))
            if nxt not in seen:
                seen.add(nxt)
                queue.append((nxt, [*path, nxt]))
    return hits


def check_rust_deps(root: Path) -> list[str]:
    """校验 Rust 工作区各 crate 生产依赖闭包、可选依赖隔离与基础安全头。"""
    root_toml = root / "Cargo.toml"
    if not root_toml.is_file():
        return []
    try:
        root_data = tomllib.loads(root_toml.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []
    if "workspace" not in root_data:
        return []

    manifest_paths: list[Path] = sorted((root / "crates").glob("*/Cargo.toml"))
    tauri_manifest = root / "src-tauri" / "Cargo.toml"
    if tauri_manifest.is_file():
        manifest_paths.append(tauri_manifest)
    if not manifest_paths:
        return []

    errors: list[str] = []
    active_graph: dict[str, set[str]] = {}
    inactive_map: dict[str, set[str]] = {}
    pkg_rel_paths: dict[str, str] = {}

    for mp in manifest_paths:
        rel_p = mp.relative_to(root).as_posix()
        try:
            data = tomllib.loads(mp.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError) as exc:
            errors.append(f"{rel_p}: TOML 解析失败：{exc}")
            continue
        pkg = data.get("package") or {}
        if not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
            continue
        name = _norm(pkg["name"])
        pkg_rel_paths[name] = rel_p
        lints = data.get("lints")
        if not (isinstance(lints, dict) and lints.get("workspace") is True):
            errors.append(f"{rel_p}: 必须显式配置 `[lints] workspace = true`。")
        active, inactive = _collect_manifest_deps(data)
        active_graph[name] = active
        inactive_map[name] = inactive

    # 结合 Cargo.lock 检查外部传递依赖（工作区包用默认激活边，外部包沿用 Cargo.lock 边）
    lock_graph = _load_lock_deps(root)
    full_default_graph: dict[str, set[str]] = {**lock_graph, **active_graph}

    if "command-guard" in active_graph and active_graph["command-guard"]:
        errors.append(
            f"crates/command-guard/Cargo.toml: command-guard 须保持零生产依赖，当前：{sorted(active_graph['command-guard'])}"
        )

    for pkg_name, forbidden in _FORBIDDEN_CLOSURES.items():
        if pkg_name not in active_graph:
            continue
        hits = _closure_hits(full_default_graph, pkg_name, forbidden)
        if hits:
            errors.append(
                f"{pkg_rel_paths[pkg_name]}: {pkg_name} 默认生产依赖闭包违禁（G-01）：{', '.join(hits[:5])}"
            )

    for pkg_name in sorted(active_graph):
        if pkg_name.startswith("provider-") and pkg_name != "provider-common":
            if "provider-common" not in active_graph[pkg_name]:
                errors.append(
                    f"{pkg_rel_paths[pkg_name]}: {pkg_name} 必须依赖 provider-common 复用公共 HTTP/SSE 能力（G-08）。"
                )

    for pkg_name, req_opt in _REQUIRED_OPTIONAL_INACTIVE.items():
        if pkg_name not in inactive_map:
            continue
        for dep in req_opt:
            if dep not in inactive_map[pkg_name]:
                errors.append(
                    f"{pkg_rel_paths[pkg_name]}: {dep} 必须保持默认未激活的 optional 依赖。"
                )

    for pkg_name in _NO_DEFAULT_TS_RS_PKGS:
        if pkg_name in full_default_graph:
            hits = _closure_hits(full_default_graph, pkg_name, {"ts-rs"})
            if hits:
                errors.append(f"{pkg_rel_paths[pkg_name]}: 默认构建不得激活 ts-rs：{', '.join(hits[:3])}")

    if "zach-agent" in full_default_graph:
        wdio_hits = _closure_hits(full_default_graph, "zach-agent", {"tauri-plugin-wdio-webdriver"})
        if wdio_hits:
            errors.append(
                f"{pkg_rel_paths['zach-agent']}: 默认构建不得激活 tauri-plugin-wdio-webdriver：{', '.join(wdio_hits[:3])}"
            )

    for crate_name in _FORBID_UNSAFE_CRATES:
        lib_rs = root / "crates" / crate_name / "src" / "lib.rs"
        if lib_rs.is_file():
            first_line = lib_rs.read_text(encoding="utf-8").splitlines()[0].strip() if lib_rs.stat().st_size else ""
            if first_line != "#![forbid(unsafe_code)]":
                errors.append(f"crates/{crate_name}/src/lib.rs: 首行必须声明 `#![forbid(unsafe_code)]`。")

    return errors
