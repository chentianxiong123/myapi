#!/usr/bin/env python3
"""极简 agent：模拟真实 agent（Claude Code/Codex 类）的完整使用方式。

行为对齐真实 agent：
  - GET /v1/models 拿模型列表
  - POST /v1/chat/completions stream=true 流式消费
  - 流中断 → 重试（最多 5 次，指数退避）—— 对齐主流 agent
  - 429/5xx → 重试（读 Retry-After）
  - 4xx（非 429）→ 不重试，报错

用法:
    python tests/mini_agent.py --base http://127.0.0.1:18345 --model flash --prompt "你好"
    python tests/mini_agent.py ... --scenario error500   # 验证重试
"""
import argparse
import json
import sys
import time
import urllib.request
import urllib.error

RETRY_STATUS = {408, 409, 429, 500, 502, 503, 504}
MAX_RETRIES = 5


def http(method, url, body=None, headers=None, timeout=120, stream=False):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method,
                                 headers={"Content-Type": "application/json", **(headers or {})})
    try:
        r = urllib.request.urlopen(req, timeout=timeout)
        if stream:
            return r.status, dict(r.headers), r
        with r:
            return r.status, dict(r.headers), r.read()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read()


def list_models(base):
    st, _, raw = http("GET", f"{base}/v1/models")
    if st != 200:
        raise RuntimeError(f"/v1/models {st}")
    return [m["id"] for m in json.loads(raw)["data"]]


def chat_stream(base, model, prompt, scenario=None, max_retries=MAX_RETRIES):
    """流式对话，返回 (文本, 重试次数)。对齐 agent 重试行为。"""
    headers = {"X-Mock-Scenario": scenario} if scenario else {}
    body = {"model": model, "messages": [{"role": "user", "content": prompt}], "stream": True}
    for attempt in range(max_retries + 1):
        st, hdrs, raw = http("POST", f"{base}/v1/chat/completions", body, headers, stream=True)
        if st in RETRY_STATUS:
            if attempt < max_retries:
                ra = hdrs.get("Retry-After")
                time.sleep(min(float(ra), 3) if ra else 0.5 * (2 ** attempt))
                continue
            raise RuntimeError(f"重试 {max_retries} 次仍失败: {st}")
        if st != 200:
            raise RuntimeError(f"不可重试错误 {st}: {raw[:200]}")
        # 消费 SSE 流（逐块读，防 readline 阻塞；对齐真实 agent 的流式消费）
        text = ""
        buf = b""
        while True:
            chunk = raw.read(4096)
            if not chunk:
                break
            buf += chunk
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                line = line.decode().strip()
                if not line.startswith("data: "):
                    continue
                d = line[6:]
                if d == "[DONE]":
                    return text, attempt
                try:
                    v = json.loads(d)
                    delta = v.get("choices", [{}])[0].get("delta", {})
                    text += delta.get("content", "") or ""
                except json.JSONDecodeError:
                    pass
        # 流结束但没 [DONE] → 截断，agent 重试
        if attempt < max_retries:
            continue
        return text, attempt
    raise RuntimeError("unreachable")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:18345")
    ap.add_argument("--model", default="flash")
    ap.add_argument("--prompt", default="说一个字")
    ap.add_argument("--scenario", default=None, help="透传 X-Mock-Scenario")
    a = ap.parse_args()

    models = list_models(a.base)
    print(f"agent: 可用模型 {models}")
    if a.model not in models:
        print(f"agent: 模型 {a.model} 不在列表，仍尝试请求")

    t0 = time.time()
    text, retries = chat_stream(a.base, a.model, a.prompt, a.scenario)
    dt = (time.time() - t0) * 1000
    print(f"agent: 回复 {text!r} | {dt:.0f}ms | 重试 {retries} 次")
    return 0


if __name__ == "__main__":
    sys.exit(main())