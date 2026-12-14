"""Rust 工作区依赖方向与基础边界检查（G-01 / ADR-0026 / ADR-0029 / T-118）。

直接用 Python 标准库 `tomllib` 解析 `Cargo.toml`（含 `[workspace.dependencies]` 继承与跨 crate 特性传播）
与 `Cargo.lock`，零子进程、零编译开销，替代原编译进 `src-tauri` 宿主二进制的数千行手写解析器测试。
"""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass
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
        "tool-fs", "tool-terminal", "runtime-dto", "runtime-config", "agent-runtime", "prompt-kit",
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
        "runtime-dto", "runtime-config", "agent-runtime", "approval-policy", "prompt-kit", "storage-sqlite",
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
        "runtime-config", "agent-runtime", "approval-policy", "prompt-kit", "command-guard", "workspace-sandbox",
        "terminal-pty", "provider-common", "provider-anthropic", "provider-openai-chat",
        "provider-openai-responses", "tool-fs", "tool-terminal", "context-manager", "url", "ts-rs",
    }),
    "runtime-config": _SYNC_NO_IO | frozenset({
        "agent-runtime", "approval-policy", "prompt-kit", "terminal-pty", "provider-common", "provider-anthropic",
        "provider-openai-chat", "provider-openai-responses", "tool-fs", "tool-terminal", "context-manager",
    }),
    "prompt-kit": _SYNC_NO_IO | frozenset({
        "runtime-dto", "runtime-config", "agent-runtime", "approval-policy",
        "context-manager", "provider-common", "provider-anthropic",
        "provider-openai-chat", "provider-openai-responses",
        "tool-fs", "tool-terminal", "terminal-pty",
    }),
}

_REQUIRED_OPTIONAL_INACTIVE: dict[str, tuple[str, ...]] = {
    "runtime-dto": ("ts-rs",),
    "zach-agent": ("tauri-plugin-wdio-webdriver", "reqwest", "serde-json"),
}
_NO_DEFAULT_TS_RS_PKGS = ("runtime-dto", "runtime-config", "agent-runtime", "zach-agent")
_FORBID_UNSAFE_CRATES = ("prompt-kit", "runtime-dto", "runtime-config", "terminal-pty", "tool-fs", "tool-terminal")


@dataclass(frozen=True)
class DepSpec:
    dep_key: str
    pkg_name: str
    optional: bool
    default_features: bool
    features: tuple[str, ...]


@dataclass(frozen=True)
class CrateManifest:
    name: str
    rel_path: str
    deps: tuple[DepSpec, ...]
    features: dict[str, tuple[str, ...]]


def _norm(name: str) -> str:
    return name.strip().lower().replace("_", "-")


def _parse_workspace_deps(root_data: dict) -> dict[str, dict]:
    ws_deps = (root_data.get("workspace") or {}).get("dependencies")
    if not isinstance(ws_deps, dict):
        return {}
    out: dict[str, dict] = {}
    for k, v in ws_deps.items():
        if isinstance(v, dict):
            out[_norm(k)] = v
        elif isinstance(v, str):
            out[_norm(k)] = {"version": v}
    return out


def _parse_crate_manifest(rel_path: str, data: dict, ws_deps: dict[str, dict]) -> CrateManifest | None:
    pkg = data.get("package") or {}
    if not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
        return None
    name = _norm(pkg["name"])

    raw_features = data.get("features") or {}
    features: dict[str, tuple[str, ...]] = {}
    if isinstance(raw_features, dict):
        for fname, items in raw_features.items():
            if isinstance(items, list):
                features[str(fname).strip()] = tuple(str(x).strip() for x in items if isinstance(x, str) and x.strip())

    tables: list[dict] = []
    if isinstance(data.get("dependencies"), dict):
        tables.append(data["dependencies"])
    target = data.get("target")
    if isinstance(target, dict):
        for cfg in target.values():
            if isinstance(cfg, dict) and isinstance(cfg.get("dependencies"), dict):
                tables.append(cfg["dependencies"])

    deps: list[DepSpec] = []
    for tbl in tables:
        for raw_key, spec in tbl.items():
            dep_key = _norm(raw_key)
            if isinstance(spec, dict) and spec.get("workspace") is True:
                base = ws_deps.get(dep_key, {})
                pkg_name = _norm(spec.get("package") or base.get("package") or raw_key)
                is_opt = bool(spec.get("optional", False))
                base_def = bool(base.get("default-features", True))
                default_features = bool(spec.get("default-features", base_def))
                merged_feats: list[str] = []
                for src in (base.get("features"), spec.get("features")):
                    if isinstance(src, list):
                        merged_feats.extend(str(x).strip() for x in src if isinstance(x, str) and x.strip())
                deps.append(DepSpec(dep_key, pkg_name, is_opt, default_features, tuple(dict.fromkeys(merged_feats))))
            elif isinstance(spec, dict):
                pkg_name = _norm(spec.get("package") or raw_key)
                is_opt = bool(spec.get("optional", False))
                default_features = bool(spec.get("default-features", True))
                feats = tuple(
                    str(x).strip()
                    for x in (spec.get("features") or [])
                    if isinstance(x, str) and x.strip()
                )
                deps.append(DepSpec(dep_key, pkg_name, is_opt, default_features, feats))
            else:
                deps.append(DepSpec(dep_key, dep_key, False, True, ()))
    return CrateManifest(name=name, rel_path=rel_path, deps=tuple(deps), features=features)


def _resolve_active_workspace_graph(
    root_pkg: str, manifests: dict[str, CrateManifest]
) -> tuple[dict[str, set[str]], set[str]]:
    """从 root_pkg 默认构建出发执行跨 crate 特性传播不动点，返回 (可达工作区依赖边, root_pkg 未激活可选依赖)。"""
    enabled_feats: dict[str, set[str]] = {root_pkg: {"default"}}
    active_dep_keys: dict[str, set[str]] = {root_pkg: set()}
    active_edges: dict[str, set[str]] = {}
    visited_pkgs: set[str] = {root_pkg}

    changed = True
    while changed:
        changed = False
        for pkg in list(visited_pkgs):
            manifest = manifests.get(pkg)
            if manifest is None:
                continue
            pkg_feats = enabled_feats.setdefault(pkg, set())
            pkg_dep_keys = active_dep_keys.setdefault(pkg, set())
            pkg_edges = active_edges.setdefault(pkg, set())

            # 1) 非 optional 依赖无条件激活
            for dep in manifest.deps:
                if not dep.optional and dep.dep_key not in pkg_dep_keys:
                    pkg_dep_keys.add(dep.dep_key)
                    changed = True

            # 2) 展开本 crate 已激活的 features（弱依赖 dep?/subfeat 不激活 dep，仅在 dep 已激活时传递 subfeat）
            dep_by_key: dict[str, list[DepSpec]] = {}
            for dep in manifest.deps:
                dep_by_key.setdefault(dep.dep_key, []).append(dep)

            weak_subfeats: list[tuple[str, str]] = []
            strong_subfeats: list[tuple[str, str]] = []
            for feat in list(pkg_feats):
                if feat in manifest.features:
                    for token in manifest.features[feat]:
                        if token.startswith("dep:"):
                            dk = _norm(token[4:])
                            if dk not in pkg_dep_keys:
                                pkg_dep_keys.add(dk)
                                changed = True
                        elif "?/" in token:
                            dk_raw, sub = token.split("?/", 1)
                            weak_subfeats.append((_norm(dk_raw), sub.strip()))
                        elif "/" in token:
                            dk_raw, sub = token.split("/", 1)
                            dk = _norm(dk_raw)
                            if dk not in pkg_dep_keys:
                                pkg_dep_keys.add(dk)
                                changed = True
                            strong_subfeats.append((dk, sub.strip()))
                        elif token in manifest.features:
                            if token not in pkg_feats:
                                pkg_feats.add(token)
                                changed = True
                        else:
                            dk = _norm(token)
                            if dk not in pkg_dep_keys:
                                pkg_dep_keys.add(dk)
                                changed = True
                elif _norm(feat) in dep_by_key:
                    # 隐式可选依赖特性（Cargo 默认为每个 optional dep 创建同名 feature）
                    dk = _norm(feat)
                    if dk not in pkg_dep_keys:
                        pkg_dep_keys.add(dk)
                        changed = True

            # 3) 对所有已激活依赖建立边并向目标工作区 crate 传播 default / 显式 features
            for dk in list(pkg_dep_keys):
                for dep in dep_by_key.get(dk, ()):
                    if dep.pkg_name not in pkg_edges:
                        pkg_edges.add(dep.pkg_name)
                        changed = True
                    if dep.pkg_name in manifests:
                        if dep.pkg_name not in visited_pkgs:
                            visited_pkgs.add(dep.pkg_name)
                            changed = True
                        dst_feats = enabled_feats.setdefault(dep.pkg_name, set())
                        if dep.default_features and "default" not in dst_feats:
                            dst_feats.add("default")
                            changed = True
                        for sub in dep.features:
                            if sub not in dst_feats:
                                dst_feats.add(sub)
                                changed = True

            # 4) 传播强/弱 dep/subfeat 到目标工作区 crate
            for dk, sub in strong_subfeats:
                for dep in dep_by_key.get(dk, ()):
                    if dep.pkg_name in manifests:
                        dst_feats = enabled_feats.setdefault(dep.pkg_name, set())
                        if sub and sub not in dst_feats:
                            dst_feats.add(sub)
                            changed = True
            for dk, sub in weak_subfeats:
                if dk not in pkg_dep_keys:
                    continue
                for dep in dep_by_key.get(dk, ()):
                    if dep.pkg_name in manifests:
                        dst_feats = enabled_feats.setdefault(dep.pkg_name, set())
                        if sub and sub not in dst_feats:
                            dst_feats.add(sub)
                            changed = True

    root_manifest = manifests[root_pkg]
    root_active_pkgs = active_edges.get(root_pkg, set())
    root_inactive_opt = {
        dep.pkg_name for dep in root_manifest.deps if dep.optional
    } - root_active_pkgs
    return active_edges, root_inactive_opt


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


def _matches_forbidden(crate_name: str, forbidden: frozenset[str] | set[str]) -> bool:
    if crate_name in forbidden:
        return True
    return any(crate_name.startswith(f"{ban}-") for ban in forbidden)


def _closure_hits(graph: dict[str, set[str]], start: str, forbidden: frozenset[str] | set[str]) -> list[str]:
    hits: list[str] = []
    seen: set[str] = {start}
    queue: deque[tuple[str, list[str]]] = deque([(start, [start])])
    while queue:
        node, path = queue.popleft()
        for nxt in sorted(graph.get(node, ())):
            if _matches_forbidden(nxt, forbidden):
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

    ws_deps = _parse_workspace_deps(root_data)
    errors: list[str] = []
    manifests: dict[str, CrateManifest] = {}

    for mp in manifest_paths:
        rel_p = mp.relative_to(root).as_posix()
        try:
            data = tomllib.loads(mp.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError) as exc:
            errors.append(f"{rel_p}: TOML 解析失败：{exc}")
            continue
        parsed = _parse_crate_manifest(rel_p, data, ws_deps)
        if parsed is None:
            continue
        lints = data.get("lints")
        if not (isinstance(lints, dict) and lints.get("workspace") is True):
            errors.append(f"{rel_p}: 必须显式配置 `[lints] workspace = true`。")
        manifests[parsed.name] = parsed

    lock_graph = _load_lock_deps(root)
    per_pkg_graph: dict[str, dict[str, set[str]]] = {}
    per_pkg_inactive: dict[str, set[str]] = {}
    for pkg_name in manifests:
        ws_edges, inactive_opt = _resolve_active_workspace_graph(pkg_name, manifests)
        # 合并外部 Cargo.lock 边与本根 crate 传播后的工作区默认活跃边
        per_pkg_graph[pkg_name] = {**lock_graph, **ws_edges}
        per_pkg_inactive[pkg_name] = inactive_opt

    if "command-guard" in manifests:
        cg_edges = per_pkg_graph["command-guard"].get("command-guard", set())
        if cg_edges:
            errors.append(
                f"crates/command-guard/Cargo.toml: command-guard 须保持零生产依赖，当前：{sorted(cg_edges)}"
            )

    for pkg_name, forbidden in _FORBIDDEN_CLOSURES.items():
        if pkg_name not in manifests:
            continue
        hits = _closure_hits(per_pkg_graph[pkg_name], pkg_name, forbidden)
        if hits:
            errors.append(
                f"{manifests[pkg_name].rel_path}: {pkg_name} 默认生产依赖闭包违禁（G-01）：{', '.join(hits[:5])}"
            )

    for pkg_name in sorted(manifests):
        if pkg_name.startswith("provider-") and pkg_name != "provider-common":
            direct = per_pkg_graph[pkg_name].get(pkg_name, set())
            if "provider-common" not in direct:
                errors.append(
                    f"{manifests[pkg_name].rel_path}: {pkg_name} 必须依赖 provider-common 复用公共 HTTP/SSE 能力（G-08）。"
                )

    for pkg_name, req_opt in _REQUIRED_OPTIONAL_INACTIVE.items():
        if pkg_name not in manifests:
            continue
        for dep in req_opt:
            if dep not in per_pkg_inactive[pkg_name]:
                errors.append(
                    f"{manifests[pkg_name].rel_path}: {dep} 必须保持默认未激活的 optional 依赖。"
                )

    for pkg_name in _NO_DEFAULT_TS_RS_PKGS:
        if pkg_name in manifests:
            hits = _closure_hits(per_pkg_graph[pkg_name], pkg_name, {"ts-rs"})
            if hits:
                errors.append(f"{manifests[pkg_name].rel_path}: 默认构建不得激活 ts-rs：{', '.join(hits[:3])}")

    if "zach-agent" in manifests:
        wdio_hits = _closure_hits(per_pkg_graph["zach-agent"], "zach-agent", {"tauri-plugin-wdio-webdriver"})
        if wdio_hits:
            errors.append(
                f"{manifests['zach-agent'].rel_path}: 默认构建不得激活 tauri-plugin-wdio-webdriver：{', '.join(wdio_hits[:3])}"
            )

    for crate_name in _FORBID_UNSAFE_CRATES:
        lib_rs = root / "crates" / crate_name / "src" / "lib.rs"
        if lib_rs.is_file():
            first_line = lib_rs.read_text(encoding="utf-8").splitlines()[0].strip() if lib_rs.stat().st_size else ""
            if first_line != "#![forbid(unsafe_code)]":
                errors.append(f"crates/{crate_name}/src/lib.rs: 首行必须声明 `#![forbid(unsafe_code)]`。")

    return errors
