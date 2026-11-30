"""验证门禁：按 policy.json 依次运行，写回执。回执是 Stop 钩子、submit、done 的唯一凭据。"""
from __future__ import annotations

import os
import subprocess
import sys
import time

from . import core

LABEL = {"pass": "通过", "fail": "失败", "skip": "跳过"}


def run(mode: str, ci: bool = False) -> bool:
    policy = core.load_policy()
    scripts = core.npm_scripts()
    env = {**os.environ, "PYTHONIOENCODING": "utf-8", "HX_IN_VERIFY": "1", "CI": "1" if ci else os.environ.get("CI", "")}
    results = []
    print(f"hx verify --{mode}")
    for gate in policy["gates"]:
        if mode not in gate["modes"]:
            continue
        name = gate["name"]
        missing = [r for r in gate.get("requires", []) if not (core.ROOT / r).exists()]
        script = gate.get("npm_script")
        if missing:
            res = {"name": name, "status": "skip", "detail": f"未找到 {', '.join(missing)}"}
        elif script and script not in scripts:
            res = ({"name": name, "status": "skip", "detail": f"未定义可选脚本 {script}"} if gate.get("optional")
                   else {"name": name, "status": "fail", "detail": f"package.json 必须定义脚本 `{script}`，门禁不允许缺失。"})
        else:
            cmd = gate["cmd"].replace("{py}", f'"{sys.executable}"')
            t0 = time.time()
            try:
                r = subprocess.run(cmd, shell=True, cwd=core.ROOT, capture_output=True, text=True,
                                   encoding="utf-8", errors="replace", timeout=gate.get("timeout", 1200), env=env)
                ok, out = r.returncode == 0, (r.stdout or "") + (r.stderr or "")
            except subprocess.TimeoutExpired:
                ok, out = False, f"超时（{gate.get('timeout', 1200)} 秒）"
            res = {"name": name, "status": "pass" if ok else "fail", "seconds": round(time.time() - t0, 1),
                   "detail": "" if ok else "\n".join(out.strip().splitlines()[-40:])}
        results.append(res)
        extra = f" {res['seconds']}s" if "seconds" in res else f" · {res['detail']}" if res["status"] == "skip" else ""
        print(f"  [{LABEL[res['status']]}] {name}{extra}", flush=True)

    passed = all(r["status"] != "fail" for r in results)
    receipt = {"mode": mode, "passed": passed, "at": core.now(), "head": core.head(),
               "fingerprint": core.fingerprint(), "clean": not core.dirty_paths(), "results": results}
    core.write_json(core.RECEIPT, receipt)
    core.log_event("verify", mode=mode, passed=passed, failed=[r["name"] for r in results if r["status"] == "fail"])
    for r in results:
        if r["status"] == "fail":
            print(f"\n----- {r['name']} 失败输出（末尾） -----\n{r['detail']}")
    n = {s: sum(1 for r in results if r["status"] == s) for s in LABEL}
    print(f"\n结果：{'通过' if passed else '失败'} · 通过 {n['pass']} · 失败 {n['fail']} · 跳过 {n['skip']} · 回执已写入 harness/state/receipts/latest.json")
    return passed
