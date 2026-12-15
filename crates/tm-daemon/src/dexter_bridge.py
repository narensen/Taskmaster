#!/usr/bin/env python3
"""Resident MessagePack WebSocket bridge for Steelman Labs Dexter-1 (`dexter-server`).

Communicates with `tm-daemon` (`crates/tm-daemon/src/dexter.rs`) via newline-delimited
JSON on stdin/stdout so the WebSocket session stays connected and warmed up across
`computer_act(action="dexter", ...)` calls.
"""

from __future__ import annotations

import argparse
import io
import json
import sys
import time
from typing import Any

from PIL import Image
from websockets.sync.client import connect

from vla_protocol import messages as msg


def to_ws_url(raw: str) -> str:
    url = raw.strip().rstrip("/")
    if url.startswith("http://"):
        url = "ws://" + url[len("http://") :]
    elif url.startswith("https://"):
        url = "wss://" + url[len("https://") :]
    elif not url.startswith(("ws://", "wss://")):
        url = "ws://" + url
    if not url.endswith("/ws"):
        url = url + "/ws"
    return url


def encode_jpeg(frame_path: str, target_w: int, target_h: int) -> bytes:
    with Image.open(frame_path) as im:
        rgb = im.convert("RGB")
        if target_w > 0 and target_h > 0 and rgb.size != (target_w, target_h):
            rgb = rgb.resize((target_w, target_h), Image.Resampling.BILINEAR)
        buf = io.BytesIO()
        rgb.save(buf, format="JPEG", quality=82)
        return buf.getvalue()


def blank_jpeg(w: int, h: int) -> bytes:
    im = Image.new("RGB", (max(1, w), max(1, h)), (18, 18, 18))
    buf = io.BytesIO()
    im.save(buf, format="JPEG", quality=75)
    return buf.getvalue()


class DexterClient:
    def __init__(self, ws_url: str) -> None:
        self.ws_url = ws_url
        self.ws: Any = None
        self.display_size: tuple[int, int] | None = None
        self.capture_rect: msg.Rect | None = None
        self.active_session: str | None = None
        self.frame_id: int = 0
        self.request_stride: int = 4

    def close(self) -> None:
        if self.ws is not None:
            try:
                self.ws.close()
            except Exception:
                pass
            self.ws = None
        self.display_size = None
        self.capture_rect = None
        self.active_session = None
        self.frame_id = 0

    def _send(self, m: msg.Message) -> None:
        assert self.ws is not None
        self.ws.send(msg.encode(m))

    def _recv(self, timeout: float = 15.0) -> msg.Message:
        assert self.ws is not None
        raw = self.ws.recv(timeout=timeout)
        return msg.decode(raw)

    def ensure_ready(self, width: int, height: int, warmup_frame_path: str | None) -> None:
        width = max(64, int(width))
        height = max(64, int(height))
        if (
            self.ws is not None
            and self.display_size == (width, height)
            and self.capture_rect is not None
        ):
            return

        self.close()
        self.ws = connect(self.ws_url, open_timeout=8.0, max_size=None)
        self._send(msg.ConfigMessage("0.1.0", msg.Platform.LINUX))
        cfg = self._recv(timeout=10.0)
        if isinstance(cfg, msg.ServerConfigMessage):
            self.request_stride = max(1, int(cfg.image_schedule.request_stride))

        rect = msg.Rect(0, 0, width, height)
        self._send(msg.ViewMessage(display=rect, wanted=rect))
        view_reply = self._recv(timeout=10.0)
        if not isinstance(view_reply, msg.ViewSetMessage):
            raise RuntimeError(f"Dexter refused view ({width}x{height}): {view_reply}")
        self.capture_rect = view_reply.capture
        self.display_size = (width, height)

        if warmup_frame_path:
            warmup_jpg = encode_jpeg(
                warmup_frame_path, self.capture_rect.w, self.capture_rect.h
            )
        else:
            warmup_jpg = blank_jpeg(self.capture_rect.w, self.capture_rect.h)
        self._send(msg.WarmupMessage(warmup_jpg))
        deadline = time.monotonic() + 30.0
        while True:
            rem = max(0.5, deadline - time.monotonic())
            reply = self._recv(timeout=rem)
            if (
                isinstance(reply, msg.SignalMessage)
                and reply.type == msg.MessageType.WARMUP_DONE
            ):
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("Dexter warmup timed out")

    def begin(
        self,
        session_id: str,
        instruction: str,
        width: int,
        height: int,
        frame_path: str | None,
    ) -> dict[str, Any]:
        # Reconnect cleanly if a previous session was left open.
        if self.active_session is not None:
            try:
                self.end(self.active_session)
            except Exception:
                self.close()

        self.ensure_ready(width, height, frame_path)
        self._send(msg.SessionMessage(msg.MessageType.SESSION_BEGIN, session_id))
        while True:
            reply = self._recv(timeout=10.0)
            if (
                isinstance(reply, msg.SessionMessage)
                and reply.type == msg.MessageType.SESSION_READY
            ):
                break
        self.active_session = session_id
        self.frame_id = 0
        self._send(msg.InstructionMessage(session_id, instruction, 0))
        assert self.capture_rect is not None
        return {
            "ok": True,
            "session_id": session_id,
            "request_stride": self.request_stride,
            "capture": [self.capture_rect.w, self.capture_rect.h],
        }

    def step(
        self,
        session_id: str,
        frame_path: str,
        cursor: list[float],
    ) -> dict[str, Any]:
        if self.ws is None or self.capture_rect is None:
            raise RuntimeError("Dexter bridge not initialized; call begin first")
        state = (
            float(cursor[0]) if len(cursor) > 0 else 0.5,
            float(cursor[1]) if len(cursor) > 1 else 0.5,
            float(cursor[2]) if len(cursor) > 2 else 0.0,
            float(cursor[3]) if len(cursor) > 3 else 0.0,
            float(cursor[4]) if len(cursor) > 4 else 0.0,
        )
        jpg = encode_jpeg(frame_path, self.capture_rect.w, self.capture_rect.h)
        fid = self.frame_id
        self.frame_id += 1
        self._send(
            msg.ObsMessage(
                session_id=session_id,
                jpeg=jpg,
                state=state,
                frame_id=fid,
                t=fid / 30.0,
                request=True,
            )
        )

        actions_msg: msg.ActionsMessage | None = None
        got_ack = False
        deadline = time.monotonic() + 8.0
        while True:
            rem = max(0.2, deadline - time.monotonic())
            reply = self._recv(timeout=rem)
            if isinstance(reply, msg.ObsAckMessage):
                got_ack = True
                if actions_msg is not None:
                    break
            elif isinstance(reply, msg.ActionsMessage):
                actions_msg = reply
                if got_ack:
                    break
            elif isinstance(reply, msg.SignalMessage):
                continue
            if time.monotonic() >= deadline:
                raise RuntimeError("Timed out waiting for Dexter ActionsMessage")

        status = "none"
        if actions_msg.step_status is not None:
            status = (
                actions_msg.step_status.value
                if hasattr(actions_msg.step_status, "value")
                else str(actions_msg.step_status)
            )
        rows = [[float(v) for v in row] for row in actions_msg.rows]
        return {
            "ok": True,
            "frame_id": fid,
            "rows": rows,
            "step_status": status,
            "inference_ms": float(actions_msg.inference_ms),
        }

    def end(self, session_id: str) -> dict[str, Any]:
        if self.ws is None:
            self.active_session = None
            return {"ok": True}
        self._send(msg.SessionMessage(msg.MessageType.SESSION_END, session_id))
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline:
            try:
                reply = self._recv(timeout=max(0.2, deadline - time.monotonic()))
            except Exception:
                break
            if (
                isinstance(reply, msg.SessionMessage)
                and reply.type == msg.MessageType.SESSION_ENDED
            ):
                break
        self.active_session = None
        return {"ok": True}


def emit(obj: dict[str, Any]) -> None:
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default="ws://127.0.0.1:8765/ws")
    args = parser.parse_args()
    client = DexterClient(to_ws_url(args.url))

    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            cmd = str(req.get("cmd") or "").strip().lower()
            if cmd == "ping":
                emit({"ok": True})
            elif cmd == "begin":
                res = client.begin(
                    session_id=str(req.get("session_id") or "tm1"),
                    instruction=str(req.get("instruction") or ""),
                    width=int(req.get("width") or 1920),
                    height=int(req.get("height") or 1080),
                    frame_path=req.get("frame_path"),
                )
                emit(res)
            elif cmd == "step":
                res = client.step(
                    session_id=str(req.get("session_id") or "tm1"),
                    frame_path=str(req.get("frame_path") or ""),
                    cursor=list(req.get("cursor") or [0.5, 0.5, 0.0, 0.0, 0.0]),
                )
                emit(res)
            elif cmd == "end":
                res = client.end(session_id=str(req.get("session_id") or "tm1"))
                emit(res)
            elif cmd == "quit":
                client.close()
                emit({"ok": True})
                break
            else:
                emit({"ok": False, "error": f"unknown command `{cmd}`"})
        except Exception as exc:
            # Drop stale WS on protocol/socket failure so the next call reconnects cleanly.
            client.close()
            emit({"ok": False, "error": str(exc)})

    client.close()


if __name__ == "__main__":
    main()
