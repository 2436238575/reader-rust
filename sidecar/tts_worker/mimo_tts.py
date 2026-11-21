#!/usr/bin/env python3
"""MiMo TTS 合成：按归属结果逐段合成，保存 WAV 并记录每次请求耗时。

密钥默认从本目录的 .env 读取，不打印、不写日志、不进命令行参数。
出站请求只允许 https + 公网地址，不跟随重定向。
"""

from __future__ import annotations

import argparse
import base64
import ipaddress
import json
import math
import os
import re
import socket
import sys
import threading
import time
from datetime import datetime, timezone
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import dataclass
from pathlib import Path
from urllib import error, parse, request

DEFAULT_ENV = Path(__file__).resolve().parent / ".env"
DEFAULT_HOST = "https://api.xiaomimimo.com"
DEFAULT_MODEL = "mimo-v2.5-tts"
MIMO_VOICES = ["冰糖", "茉莉", "苏打", "白桦", "mimo_default"]
MIMO_DESIGN_MODEL = "mimo-v2.5-tts-voicedesign"
MIMO_CLONE_MODEL = "mimo-v2.5-tts-voiceclone"

TEXT_ONLY_RE = re.compile(r"[^\w\u4e00-\u9fff]+")


class NoRedirect(request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


_ROLLOUT_LOCK = threading.Lock()
_ROLLOUT_SEQUENCE = 0


def record_model_io(channel: str, model: str, body: dict, response=None, error_text: str = "", endpoint: str = "") -> None:
    """默认关闭的完整模型 I/O 留档；只记 JSON 业务体，不记认证头。"""
    if os.environ.get("TTS_ROLLOUT_ENABLED", "").strip().lower() not in ("1", "true", "yes", "on"):
        return
    global _ROLLOUT_SEQUENCE
    with _ROLLOUT_LOCK:
        _ROLLOUT_SEQUENCE += 1
        sequence = _ROLLOUT_SEQUENCE
    directory = Path(os.environ.get("TTS_ROLLOUT_DIR", "storage/rollout"))
    timestamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
    safe_channel = TEXT_ONLY_RE.sub("_", channel).strip("_") or "model"
    path = directory / f"{timestamp}-{os.getpid()}-{sequence:04d}-{safe_channel}.json"
    record = {
        "createdAt": datetime.now(timezone.utc).isoformat(),
        "channel": channel,
        "model": model,
        "endpoint": endpoint,
        "request": body,
        "response": response,
        "error": error_text or None,
        "success": not error_text,
    }
    try:
        directory.mkdir(parents=True, exist_ok=True)
        with path.open("x", encoding="utf-8") as handle:
            json.dump(record, handle, ensure_ascii=False, indent=2)
    except OSError as exc:
        print(f"模型 I/O 留档写入失败：{exc}", file=sys.stderr)


def load_env(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines() if path.is_file() else []
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        values[key.strip()] = value
    for key in (
        "OLLAMA_BASE_URL",
        "TTS_TEXT_ACTIVE_BASE_URL",
        "TTS_TEXT_ACTIVE_API_KEY",
        "AI_SPEECH_BASE_URL",
        "AI_SPEECH_API_KEY",
        "AI_SPEECH_MODEL",
    ):
        if key in os.environ:
            values[key] = os.environ[key]
    return values


def use_text_profile(values: dict[str, str], kind: str) -> dict[str, str]:
    """直接运行脚本时选择 simple/complex；worker 已激活的 active 配置优先。"""
    result = dict(values)
    prefix = f"TTS_TEXT_{kind.upper()}_"
    for suffix, active in (("BASE_URL", "TTS_TEXT_ACTIVE_BASE_URL"), ("API_KEY", "TTS_TEXT_ACTIVE_API_KEY")):
        if active not in result and result.get(prefix + suffix):
            result[active] = result[prefix + suffix]
    return result


def validate_endpoint(raw: str) -> str:
    parts = parse.urlsplit(raw)
    if parts.scheme != "https":
        raise SystemExit("MiMo 端点必须是 https")
    if parts.username or parts.password:
        raise SystemExit("端点里不要带用户名或密码")
    if parts.path not in ("", "/") or parts.query or parts.fragment:
        raise SystemExit("端点只写到 scheme://host")
    host = parts.hostname
    if not host:
        raise SystemExit("端点缺少主机名")
    port = parts.port or 443
    try:
        infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except socket.gaierror as exc:
        raise SystemExit(f"无法解析主机 {host}: {exc}") from exc
    for info in infos:
        address = info[4][0].split("%", 1)[0]
        try:
            ip = ipaddress.ip_address(address)
        except ValueError:
            raise SystemExit(f"解析结果不是合法 IP: {address}")
        if not ip.is_global or ip.is_loopback or ip.is_link_local or ip.is_reserved or ip.is_unspecified:
            raise SystemExit(f"拒绝非公网地址: {address}")
    return f"https://{parts.netloc}"


def wav_info(data: bytes) -> dict | None:
    if len(data) < 44 or data[:4] != b"RIFF" or data[8:12] != b"WAVE":
        return None
    pos = 12
    fmt = None
    while pos + 8 <= len(data):
        chunk_id = data[pos : pos + 4]
        size = int.from_bytes(data[pos + 4 : pos + 8], "little")
        if chunk_id == b"fmt " and size >= 16:
            fmt = data[pos + 8 : pos + 8 + size]
        elif chunk_id == b"data" and fmt is not None:
            channels = int.from_bytes(fmt[2:4], "little")
            rate = int.from_bytes(fmt[4:8], "little")
            bits = int.from_bytes(fmt[14:16], "little")
            if rate and channels and bits:
                duration = size / (rate * channels * bits / 8)
                return {
                    "channels": channels,
                    "rate": rate,
                    "bits": bits,
                    "duration": round(duration, 2),
                }
        pos += 8 + size + (size & 1)
    return None


@dataclass
class TtsClient:
    base_url: str
    api_key: str
    model: str
    timeout: int = 120
    attempts: int = 3
    opener: request.OpenerDirector = None

    def __post_init__(self) -> None:
        self.opener = request.build_opener(NoRedirect)

    def synthesize(self, text: str, voice: str, style: str = "") -> dict:
        message_list = []
        if style.strip():
            message_list.append({"role": "user", "content": style.strip()})
        message_list.append({"role": "assistant", "content": text})
        body = {
            "model": self.model,
            "messages": message_list,
            "audio": {"format": "wav", "voice": voice},
            "stream": False,
        }
        payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
        url = self.base_url + "/v1/chat/completions"
        last_error = ""
        for attempt in range(1, self.attempts + 1):
            started = time.perf_counter()
            try:
                req = request.Request(
                    url,
                    data=payload,
                    headers={"Content-Type": "application/json", "api-key": self.api_key},
                    method="POST",
                )
                with self.opener.open(req, timeout=self.timeout) as resp:
                    raw = resp.read()
                elapsed = time.perf_counter() - started
                parsed = json.loads(raw.decode("utf-8"))
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=raw.decode("utf-8", "replace"), endpoint=url)
                audio_b64 = (
                    parsed.get("choices", [{}])[0]
                    .get("message", {})
                    .get("audio", {})
                    .get("data")
                )
                if not audio_b64:
                    snippet = raw.decode("utf-8", "replace")[:300]
                    raise RuntimeError(f"响应里没有音频: {snippet}")
                audio = base64.b64decode(audio_b64)
                return {"audio": audio, "elapsed": elapsed, "attempt": attempt}
            except error.HTTPError as exc:
                elapsed = time.perf_counter() - started
                full_detail = exc.read().decode("utf-8", "replace")
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=full_detail, error_text=f"HTTP {exc.code}", endpoint=url)
                detail = full_detail[:300]
                last_error = f"HTTP {exc.code}: {detail}"
                if exc.code in (401, 403, 400):
                    break
                retry_after = exc.headers.get("Retry-After") if exc.headers else None
                wait = float(retry_after) if retry_after and retry_after.isdigit() else 2 ** attempt
                time.sleep(min(wait, 20))
            except (error.URLError, TimeoutError, json.JSONDecodeError, RuntimeError) as exc:
                elapsed = time.perf_counter() - started
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, error_text=f"{type(exc).__name__}: {exc}", endpoint=url)
                last_error = f"{type(exc).__name__}: {exc}"
                if attempt < self.attempts:
                    time.sleep(2 ** attempt)
            finally:
                del started
        raise RuntimeError(last_error or "合成失败")

    def synthesize_design(self, text: str, description: str, style: str = "") -> dict:
        description = description.strip()
        if not description:
            raise RuntimeError("voicedesign 缺少音色描述")
        instruction = description
        if style.strip():
            instruction += (
                "\n\n本次朗读的表演要求：" + style.strip()
                + "\n只调整本次表演，保持上述基准音色。"
            )
        body = {
            "model": MIMO_DESIGN_MODEL,
            "messages": [
                {"role": "user", "content": instruction},
                {"role": "assistant", "content": text},
            ],
            "audio": {"format": "wav"},
            "stream": False,
        }
        payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
        url = self.base_url + "/v1/chat/completions"
        last_error = ""
        for attempt in range(1, self.attempts + 1):
            started = time.perf_counter()
            try:
                req = request.Request(
                    url,
                    data=payload,
                    headers={"Content-Type": "application/json", "api-key": self.api_key},
                    method="POST",
                )
                with self.opener.open(req, timeout=self.timeout) as resp:
                    raw = resp.read()
                elapsed = time.perf_counter() - started
                parsed = json.loads(raw.decode("utf-8"))
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=raw.decode("utf-8", "replace"), endpoint=url)
                audio_b64 = (
                    parsed.get("choices", [{}])[0]
                    .get("message", {})
                    .get("audio", {})
                    .get("data")
                )
                if not audio_b64:
                    snippet = raw.decode("utf-8", "replace")[:300]
                    raise RuntimeError(f"响应里没有音频: {snippet}")
                audio = base64.b64decode(audio_b64)
                return {"audio": audio, "elapsed": elapsed, "attempt": attempt}
            except error.HTTPError as exc:
                full_detail = exc.read().decode("utf-8", "replace")
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=full_detail, error_text=f"HTTP {exc.code}", endpoint=url)
                detail = full_detail[:300]
                last_error = f"HTTP {exc.code}: {detail}"
                if exc.code in (401, 403, 400):
                    break
                retry_after = exc.headers.get("Retry-After") if exc.headers else None
                wait = float(retry_after) if retry_after and retry_after.isdigit() else 2 ** attempt
                time.sleep(min(wait, 20))
            except (error.URLError, TimeoutError, json.JSONDecodeError, RuntimeError) as exc:
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, error_text=f"{type(exc).__name__}: {exc}", endpoint=url)
                last_error = f"{type(exc).__name__}: {exc}"
                if attempt < self.attempts:
                    time.sleep(2 ** attempt)
            finally:
                del started
        raise RuntimeError(last_error or "voicedesign 合成失败")

    def synthesize_clone(self, text: str, sample_uri: str, style: str = "") -> dict:
        if not sample_uri.startswith("data:audio/"):
            raise RuntimeError("voiceclone 需要 data:audio/...;base64 样本")
        message_list = []
        if style.strip():
            message_list.append({"role": "user", "content": style.strip()})
        message_list.append({"role": "assistant", "content": text})
        body = {
            "model": MIMO_CLONE_MODEL,
            "messages": message_list,
            "audio": {"format": "wav", "voice": sample_uri},
            "stream": False,
        }
        payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
        url = self.base_url + "/v1/chat/completions"
        last_error = ""
        for attempt in range(1, max(self.attempts, 5) + 1):
            started = time.perf_counter()
            try:
                req = request.Request(
                    url,
                    data=payload,
                    headers={"Content-Type": "application/json", "api-key": self.api_key},
                    method="POST",
                )
                with self.opener.open(req, timeout=self.timeout) as resp:
                    raw = resp.read()
                elapsed = time.perf_counter() - started
                parsed = json.loads(raw.decode("utf-8"))
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=raw.decode("utf-8", "replace"), endpoint=url)
                audio_b64 = (
                    parsed.get("choices", [{}])[0]
                    .get("message", {})
                    .get("audio", {})
                    .get("data")
                )
                if not audio_b64:
                    snippet = raw.decode("utf-8", "replace")[:300]
                    raise RuntimeError(f"响应里没有音频: {snippet}")
                audio = base64.b64decode(audio_b64)
                return {"audio": audio, "elapsed": elapsed, "attempt": attempt}
            except error.HTTPError as exc:
                full_detail = exc.read().decode("utf-8", "replace")
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, response=full_detail, error_text=f"HTTP {exc.code}", endpoint=url)
                detail = full_detail[:300]
                last_error = f"HTTP {exc.code}: {detail}"
                if exc.code in (401, 403, 400):
                    break
                retry_after = exc.headers.get("Retry-After") if exc.headers else None
                base = 5 if exc.code == 429 else 2 ** attempt
                wait = float(retry_after) if retry_after and retry_after.isdigit() else base * attempt
                time.sleep(min(wait, 30))
            except (error.URLError, TimeoutError, json.JSONDecodeError, RuntimeError) as exc:
                record_model_io("mimo-tts", str(body.get("model") or self.model), body, error_text=f"{type(exc).__name__}: {exc}", endpoint=url)
                last_error = f"{type(exc).__name__}: {exc}"
                if attempt < self.attempts:
                    time.sleep(2 ** attempt)
            finally:
                del started
        raise RuntimeError(last_error or "voiceclone 合成失败")


def safe_name(value: str) -> str:
    cleaned = re.sub(r'[\\/:*?"<>|\s]+', "_", value).strip("_")
    return cleaned or "unknown"


def build_voice_map(segments: list[dict], roster: list[dict], lead: str, narrator_voice: str, system_voice: str) -> dict[str, str]:
    gender = {item.get("name", ""): item.get("gender", "未知") for item in roster}
    if lead:
        gender[lead] = "女"
    # 按整份角色表固定顺序，避免同一角色在不同章节拿到不同音色
    ordered: list[str] = []
    for name in ([lead] if lead else []) + [item.get("name", "") for item in roster]:
        if name and name not in ("旁白", "系统") and name not in ordered:
            ordered.append(name)
    for segment in segments:
        name = segment["speaker"]
        if name and name not in ("旁白", "系统") and name not in ordered:
            ordered.append(name)
    females = [name for name in ordered if gender.get(name, "未知") == "女"]
    males = [name for name in ordered if gender.get(name, "未知") != "女"]
    mapping: dict[str, str] = {"旁白": narrator_voice, "系统": system_voice}
    for index, name in enumerate(females):
        mapping[name] = "冰糖" if index == 0 else "茉莉"
    for name in males:
        mapping[name] = "苏打"
    for segment in segments:
        mapping.setdefault(segment["speaker"], "苏打")
    return mapping


def percentile(values: list[float], ratio: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    position = (len(ordered) - 1) * ratio
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    return ordered[lower] + (ordered[upper] - ordered[lower]) * (position - lower)


def summarize(records: list[dict], out_dir: Path) -> Path:
    total = len(records)
    ok = [record for record in records if record["status"] == "ok"]
    failed = [record for record in records if record["status"] != "ok"]
    latencies = [record["latency_s"] for record in ok]
    durations = [record["audio_duration"] for record in ok if record.get("audio_duration")]
    lines = [
        "# MiMo TTS 合成记录",
        "",
        f"- 请求 {total}，成功 {len(ok)}，失败 {len(failed)}",
        f"- 总合成耗时 {sum(latencies):.1f}s，平均 {sum(latencies)/len(latencies):.2f}s" if latencies else "- 无成功请求",
        f"- 延迟 p50 {percentile(latencies, 0.5):.2f}s，p95 {percentile(latencies, 0.95):.2f}s，最大 {max(latencies) if latencies else 0:.2f}s",
        f"- 音频总时长 {sum(durations):.1f}s，总字节 {sum(record['audio_bytes'] for record in ok)}",
        "",
        "| 章 | 请求 | 成功 | 平均延迟 | p95 | 音频时长 |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    chapters: dict[str, list[dict]] = {}
    for record in records:
        chapters.setdefault(record["chapter"], []).append(record)
    for chapter, items in sorted(chapters.items()):
        chapter_ok = [item for item in items if item["status"] == "ok"]
        chapter_lat = [item["latency_s"] for item in chapter_ok]
        chapter_dur = [item["audio_duration"] for item in chapter_ok if item.get("audio_duration")]
        lines.append(
            f"| {chapter} | {len(items)} | {len(chapter_ok)} | "
            f"{(sum(chapter_lat)/len(chapter_lat)):.2f}s | {percentile(chapter_lat,0.95):.2f}s | "
            f"{sum(chapter_dur):.1f}s |"
            if chapter_lat
            else f"| {chapter} | {len(items)} | 0 | - | - | - |"
        )
    if failed:
        lines += ["", "## 失败请求", ""]
        for record in failed[:50]:
            lines.append(f"- {record['chapter']} #{record['index']} {record['speaker']}: {record['error'][:160]}")
    path = out_dir / "summary.md"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


def run_probe(client: TtsClient, out_dir: Path) -> int:
    out_dir.mkdir(parents=True, exist_ok=True)
    cases = [
        ("01_baihua", "白桦", "", "夜色渐深，远处的灯火一盏盏亮起，风从窗缝里挤进来，带着一点凉意。"),
        ("02_bingtang", "冰糖", "", "桃桃，我喜欢你，非常非常喜欢你。"),
        ("03_moli", "茉莉", "", "我绝对不会原谅他们！"),
        ("04_suda", "苏打", "", "你们谁都别想离开这里。"),
        ("05_style", "冰糖", "低沉沙哑，语速偏慢，带着压抑的怒意。", "你早就知道会变成这样，对吧？"),
    ]
    records = []
    for name, voice, style, text in cases:
        started = time.perf_counter()
        try:
            result = client.synthesize(text, voice, style)
            elapsed = time.perf_counter() - started
            info = wav_info(result["audio"])
            target = out_dir / f"{name}.wav"
            target.write_bytes(result["audio"])
            records.append(
                {
                    "case": name,
                    "voice": voice,
                    "style": style,
                    "chars": len(text),
                    "latency_s": round(elapsed, 2),
                    "http_attempt": result["attempt"],
                    "audio_bytes": len(result["audio"]),
                    "audio_duration": info["duration"] if info else None,
                    "rate": info["rate"] if info else None,
                    "format": "wav" if info else "non-wav",
                }
            )
            print(
                f"{name}: voice={voice} {elapsed:.2f}s {len(result['audio'])} bytes "
                f"{info['duration'] if info else '?'}s"
            )
        except Exception as exc:
            records.append({"case": name, "voice": voice, "status": "error", "error": str(exc)[:300]})
            print(f"{name}: 失败 {str(exc)[:200]}", file=sys.stderr)
    (out_dir / "timing.json").write_text(json.dumps(records, ensure_ascii=False, indent=2), encoding="utf-8")
    return 0 if all(record.get("latency_s") for record in records) else 1


def run_plan(client: TtsClient, plan_path: Path, book: Path, out_dir: Path, args: argparse.Namespace) -> int:
    sys.path.insert(0, str(Path(__file__).parent))
    from tts_eval import load_chapters

    chapters = load_chapters(book)
    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    number = int(plan["chapter"])
    chapter = chapters.get(number)
    if chapter is None:
        print(f"书里没有第 {number} 章", file=sys.stderr)
        return 2
    segments = [segment for segment in plan["segments"] if segment.get("i") < len(chapter.paragraphs)]
    if args.limit:
        segments = segments[: args.limit]
    voice_map = build_voice_map(segments, plan.get("roster", []), args.lead, args.narrator_voice, args.system_voice)
    if args.voice_map:
        custom = json.loads(Path(args.voice_map).read_text(encoding="utf-8"))
        voice_map.update({str(key): str(value) for key, value in custom.items()})
    invalid = {name: voice for name, voice in voice_map.items() if voice not in MIMO_VOICES}
    if invalid:
        print(f"警告：这些音色不在 MiMo 预置列表里：{invalid}", file=sys.stderr)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "voices.json").write_text(
        json.dumps(voice_map, ensure_ascii=False, indent=2), encoding="utf-8"
    )

    jobs = []
    skipped = 0
    for segment in segments:
        text = chapter.paragraphs[segment["i"]].strip()
        if not TEXT_ONLY_RE.sub("", text):
            skipped += 1
            continue
        jobs.append(
            {
                "chapter": f"ch{number}",
                "index": segment["i"],
                "speaker": segment["speaker"],
                "kind": segment.get("kind", ""),
                "voice": voice_map.get(segment["speaker"], "苏打"),
                "text": text,
            }
        )
    print(f"第{number}章：{len(jobs)} 个请求，{skipped} 段跳过，{args.workers} 并发")

    records: list[dict] = []
    lock = threading.Lock()
    done = 0
    started_all = time.perf_counter()

    def work(job: dict) -> dict:
        started = time.perf_counter()
        try:
            result = client.synthesize(job["text"], job["voice"], args.style if args.style else "")
            elapsed = time.perf_counter() - started
            info = wav_info(result["audio"])
            name = f"{job['index']:04d}_{safe_name(job['speaker'])}_{safe_name(job['voice'])}.wav"
            (out_dir / name).write_bytes(result["audio"])
            return {
                **{k: job[k] for k in ("chapter", "index", "speaker", "kind", "voice")},
                "chars": len(job["text"]),
                "status": "ok",
                "latency_s": round(elapsed, 2),
                "http_attempt": result["attempt"],
                "audio_bytes": len(result["audio"]),
                "audio_duration": info["duration"] if info else None,
                "rate": info["rate"] if info else None,
                "file": name,
            }
        except Exception as exc:
            return {
                **{k: job[k] for k in ("chapter", "index", "speaker", "kind", "voice")},
                "chars": len(job["text"]),
                "status": "error",
                "latency_s": round(time.perf_counter() - started, 2),
                "error": str(exc)[:300],
                "file": "",
            }

    with ThreadPoolExecutor(max_workers=max(1, args.workers)) as pool:
        futures = {pool.submit(work, job): job for job in jobs}
        for future in as_completed(futures):
            record = future.result()
            with lock:
                records.append(record)
                done += 1
                if done % 20 == 0 or done == len(jobs):
                    ok = sum(1 for item in records if item["status"] == "ok")
                    print(f"  {done}/{len(jobs)}，成功 {ok}，已用 {time.perf_counter()-started_all:.0f}s")

    records.sort(key=lambda item: item["index"])
    (out_dir / "timing.jsonl").write_text(
        "\n".join(json.dumps(record, ensure_ascii=False) for record in records) + "\n",
        encoding="utf-8",
    )
    summary = summarize(records, out_dir)
    ok = sum(1 for record in records if record["status"] == "ok")
    print(f"完成：{ok}/{len(records)}，摘要 {summary}")
    return 0 if ok == len(records) else 1


def main() -> int:
    parser = argparse.ArgumentParser(description="MiMo TTS 合成")
    parser.add_argument("--env", default=str(DEFAULT_ENV))
    parser.add_argument("--probe", action="store_true", help="跑 5 个固定样例")
    parser.add_argument("--plan", help="归属结果 JSON")
    parser.add_argument("--book", help="小说 txt，配合 --plan")
    parser.add_argument("--out", default=str(Path(__file__).parent / "tts-out"))
    parser.add_argument("--limit", type=int, default=0, help="每章最多合成前 N 段")
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--lead", default="", help="主角名，优先分配冰糖")
    parser.add_argument("--narrator-voice", default="白桦")
    parser.add_argument("--system-voice", default="苏打")
    parser.add_argument("--style", default="", help="整批统一风格指令，留空不下发")
    parser.add_argument("--voice-map", help="JSON：说话人 -> 音色，覆盖自动映射")
    args = parser.parse_args()

    env = load_env(Path(args.env))
    api_key = env.get("AI_SPEECH_API_KEY", "").strip()
    if not api_key:
        print("AI_SPEECH_API_KEY 为空", file=sys.stderr)
        return 2
    base_url = validate_endpoint(env.get("AI_SPEECH_BASE_URL", DEFAULT_HOST).strip() or DEFAULT_HOST)
    model = env.get("AI_SPEECH_MODEL", DEFAULT_MODEL).strip() or DEFAULT_MODEL
    client = TtsClient(base_url=base_url, api_key=api_key, model=model)
    print(f"endpoint={base_url} model={model} voice_pool={'/'.join(MIMO_VOICES[:4])}")

    if args.probe:
        return run_probe(client, Path(args.out))
    if args.plan:
        if not args.book:
            print("--plan 需要同时给 --book", file=sys.stderr)
            return 2
        return run_plan(client, Path(args.plan), Path(args.book), Path(args.out), args)
    print("需要 --probe 或 --plan", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
