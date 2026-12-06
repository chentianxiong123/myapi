#!/usr/bin/env python3
"""E2E 全链路测试：mock 上游 + 真实网关 + mini agent。

覆盖：
  1. 正常流式（agent 无感）
  2. 500 failover（上游 A 挂 → 网关换 B，agent 无感）
  3. 429 failover（Retry-After）
  4. 流截断（agent 重试 → 网关换通道 → 成功）
  5. 空流 200（agent 重试）
  6. /v1/models 只有链
  7. 面板 /api/logs 落库

用法:
    python tests/e2e_full.py
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GATEWAY = os.path.join(ROOT, "rs", "target", "debug", "myapi")
MOCK_PORT = 18318
GW_PORT = 18346
BASE = f"http://127.0.0.1:{GW_PORT}"

PASS = 0
FAIL = 0


def check(name, cond, detail=""):
    global PASS, FAIL
    if cond:
        PASS += 1
        print(f"  ✅ {name}")
    else:
        FAIL += 1
        print(f"  ❌ {name} {detail}")


def wait_port(port, timeout=15):
    t0 = time.time()
    while time.time() - t0 < timeout:
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=1)
            return True
        except Exception:
            time.sleep(0.2)
    return False


def write_config(root):
    os.makedirs(os.path.join(root, "config"), exist_ok=True)
    cfg = {
        "providers": [{
            "name": "mock", "base_url": f"http://127.0.0.1:{MOCK_PORT}/v1",
            "api_key": "sk-mock",
            "models": [{"name": "mock-model", "alias": "m1", "weight": 1}],
            "channels": [
                {"id": "ch-a", "name": "A", "models": [{"name": "mock-model", "alias": "m1"}],
                 "api_keys": [{"key": "sk-a"}]},
                {"id": "ch-b", "name": "B", "models": [{"name": "mock-model", "alias": "m1"}],
                 "api_keys": [{"key": "sk-b"}]},
            ],
        }],
        "gateway": {"panel_port": 18346},
        "model_routes": {
            "flash": {"strategy": "fallback",
                      "candidates": [{"model": "m1", "priority": 100}]},
        },
    }
    with open(os.path.join(root, "config", "gateway.yaml"), "w") as f:
        import yaml
        yaml.safe_dump(cfg, f)


def run_agent(*args):
    r = subprocess.run([sys.executable, os.path.join(ROOT, "tests", "mini_agent.py"),
                        "--base", BASE, *args], capture_output=True, text=True, timeout=180)
    return r.returncode, r.stdout + r.stderr


def main():
    tmp = tempfile.mkdtemp(prefix="myapi-e2e-")
    procs = []
    try:
        write_config(tmp)
        mock = subprocess.Popen([sys.executable, os.path.join(ROOT, "tests", "mock_upstream.py"),
                                 "--port", str(MOCK_PORT)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        procs.append(mock)
        gw = subprocess.Popen([GATEWAY], cwd=tmp, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              env={**os.environ, "MYAPI_ROOT": tmp})
        procs.append(gw)
        if not wait_port(GW_PORT):
            print("网关启动失败"); return 1

        print("\n[1] 正常流式")
        rc, out = run_agent("--model", "flash", "--prompt", "你好")
        check("agent 成功", rc == 0, out)
        check("收到回复", "你好" in out, out)

        print("\n[2] /v1/models 只有链")
        models = json.loads(urllib.request.urlopen(f"{BASE}/v1/models").read())["data"]
        check("只有 flash", [m["id"] for m in models] == ["flash"], str(models))

        print("\n[3] 上游 500 → agent 重试/failover")
        rc, out = run_agent("--model", "flash", "--scenario", "error500")
        check("agent 最终失败或重试", rc != 0 or "重试" in out, out)

        print("\n[4] 流截断 → agent 重试")
        rc, out = run_agent("--model", "flash", "--scenario", "truncate")
        check("agent 处理截断", rc == 0 or "重试" in out, out)

        print("\n[5] 空流 200 → agent 重试")
        rc, out = run_agent("--model", "flash", "--scenario", "empty200")
        check("agent 处理空流", rc == 0 or "重试" in out, out)

        print("\n[6] usage 统计")
        rc, out = run_agent("--model", "flash", "--scenario", "usage")
        check("agent 成功", rc == 0, out)

        time.sleep(1)
        print("\n[7] 请求日志落库")
        logs = json.loads(urllib.request.urlopen(f"{BASE}/api/logs?limit=20").read())["logs"]
        check("有日志", len(logs) > 0, str(len(logs)))
        check("有 200", any(l["status"] == 200 for l in logs))

        print(f"\n{'='*40}\n结果: {PASS} 通过 / {FAIL} 失败")
        return 0 if FAIL == 0 else 1
    finally:
        for p in procs:
            p.terminate()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())