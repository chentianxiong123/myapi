#!/usr/bin/env python3
"""mock 上游网关：模拟 new-api/OpenAI 兼容上游，支持全场景。

场景（按请求 body 的 model 或 header X-Mock-Scenario 选择）：
  - normal       正常 SSE 流式（默认）
  - error500     500（可 failover）
  - error429     429 + Retry-After（可 failover）
  - truncate     流式吐一半断流（L3 场景）
  - empty200     200 空流
  - slow         首字慢 2s（TTFT 测试）
  - usage        流末尾带 usage

用法:
    python tests/mock_upstream.py [--port 18318]
"""
import argparse
import json
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def sse_chunk(content: str = "", reasoning: str = "", done: bool = False) -> bytes:
    delta = {}
    if content:
        delta["content"] = content
    if reasoning:
        delta["reasoning_content"] = reasoning
    obj = {"id": "chatcmpl-mock", "object": "chat.completion.chunk",
           "created": int(time.time()), "model": "mock-model",
           "choices": [{"index": 0, "delta": delta, "finish_reason": None}]}
    if done:
        return b"data: [DONE]\n\n"
    return f"data: {json.dumps(obj)}\n\n".encode()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def _scenario(self) -> str:
        s = self.headers.get("X-Mock-Scenario", "")
        if s:
            return s
        try:
            n = int(self.headers.get("Content-Length", 0))
            body = json.loads(self.rfile.read(n) or b"{}")
            return body.get("model", "normal")
        except Exception:
            return "normal"

    def _send_json(self, code, obj):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/v1/models"):
            self._send_json(200, {"object": "list", "data": [
                {"id": "mock-model", "object": "model", "owned_by": "mock"},
            ]})
        else:
            self._send_json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        scen = self._scenario()
        if scen == "error500":
            self._send_json(500, {"error": {"message": "mock internal error"}})
            return
        if scen == "error429":
            self.send_response(429)
            self.send_header("Retry-After", "1")
            body = json.dumps({"error": {"message": "rate limited"}}).encode()
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if scen == "empty200":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        # SSE 流
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        try:
            if scen == "slow":
                time.sleep(2)
            if scen == "truncate":
                self._chunk(sse_chunk(content="你好，我来"))
                self.wfile.flush()
                # 直接断（不发 [DONE]）
                self.close_connection = True
                return
            self._chunk(sse_chunk(reasoning="思考中"))
            self._chunk(sse_chunk(content="你好"))
            self._chunk(sse_chunk(content="，世界"))
            if scen == "usage":
                usage = json.dumps({"choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 5}})
                self._chunk(f"data: {usage}\n\n".encode())
            self._chunk(sse_chunk(done=True))
            # 终止 chunked 编码（否则客户端等超时）
            self.wfile.write(b"0\r\n\r\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def _chunk(self, data: bytes):
        self.wfile.write(f"{len(data):X}\r\n".encode() + data + b"\r\n")
        self.wfile.flush()

    def log_message(self, *args):
        pass


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=18318)
    a = ap.parse_args()
    print(f"mock upstream → http://127.0.0.1:{a.port} (scenarios: normal/error500/error429/truncate/empty200/slow/usage)", flush=True)
    ThreadingHTTPServer(("127.0.0.1", a.port), Handler).serve_forever()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())