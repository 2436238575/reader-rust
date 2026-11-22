"""stdio NDJSON worker：整本选角或单章 direct-design 合成。"""

from __future__ import annotations

import contextlib
import importlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import traceback
from typing import Any

from . import PROTOCOL_VERSION

PACKAGE_DIR = str(Path(__file__).resolve().parent)
if PACKAGE_DIR not in sys.path:
    sys.path.insert(0, PACKAGE_DIR)


def emit(frame: dict[str, Any]) -> None:
    sys.stdout.write(json.dumps(frame, ensure_ascii=False, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def progress(phase: str, message: str, done: int = 0, total: int = 1) -> None:
    emit({"type": "progress", "phase": phase, "message": message, "done": done, "total": total})


def run_cli(module_name: str, args: list[str]) -> None:
    module = importlib.import_module(module_name)
    previous = sys.argv
    sys.argv = [previous[0], *args]
    try:
        with contextlib.redirect_stdout(sys.stderr):
            code = module.main()
    except SystemExit as exc:
        code = int(exc.code or 0)
    finally:
        sys.argv = previous
    if code:
        raise RuntimeError(f"{module_name} 失败（退出码 {code}）")


def named_input(frame: dict[str, Any], job_dir: Path) -> Path:
    name = re.sub(r"[^\w\u4e00-\u9fff.-]+", "_", str(frame.get("bookName") or "book")).strip("._")
    name = (name or "book")[:100]
    target = job_dir / f"{name}.txt"
    shutil.copyfile(job_dir / "input.txt", target)
    return target


def common_args(frame: dict[str, Any]) -> list[str]:
    return ["--allow-private"] if frame.get("config", {}).get("allowPrivate") else []


def cache_mode(frame: dict[str, Any]) -> str:
    return "refresh" if frame.get("refresh") else "readwrite"


def activate_text_model(frame: dict[str, Any], kind: str) -> str:
    model = frame.get("config", {}).get("textModels", {}).get(kind) or {}
    values = {key: str(model.get(key) or "").strip() for key in ("baseUrl", "apiKey", "model")}
    if not all(values.values()):
        raise RuntimeError(f"{kind} 文本模型的 baseUrl、apiKey、model 都必须配置")
    os.environ["TTS_TEXT_ACTIVE_BASE_URL"] = values["baseUrl"]
    os.environ["TTS_TEXT_ACTIVE_API_KEY"] = values["apiKey"]
    return values["model"]


def run_cast(frame: dict[str, Any], book_path: Path, job_dir: Path) -> dict[str, Any]:
    cast_dir = job_dir / "cast"
    progress("cast", "复杂文本模型正在生成书级角色表")
    model = activate_text_model(frame, "complex")
    args = [
        "--book", str(book_path),
        "--model", model,
        "--top", str(int(frame.get("top") or 30)),
        "--min-turns", str(int(frame.get("minTurns") or 12)),
        "--out", str(cast_dir),
        "--response-cache", cache_mode(frame),
        *common_args(frame),
    ]
    run_cli("tts_worker.book_cast", args)
    result = json.loads((cast_dir / "descriptions.json").read_text(encoding="utf-8"))
    if result.get("gate", {}).get("status") != "passed":
        raise RuntimeError(f"角色表门禁失败：{result.get('gate')}")
    return {
        "operation": "cast",
        "castVersion": result.get("castVersion"),
        "characters": len(result.get("characters") or []),
        "castFile": str(cast_dir / "descriptions.json"),
    }


def run_chapter(frame: dict[str, Any], book_path: Path, job_dir: Path) -> dict[str, Any]:
    chapter_number = int(frame["chapterIndex"]) + 1
    cast_source = Path(str(frame["castPath"]))
    if not cast_source.is_file():
        raise RuntimeError("请先生成书级角色表")
    base_cast = job_dir / "base-cast.json"
    shutil.copyfile(cast_source, base_cast)
    plans = job_dir / "plans"
    cache = cache_mode(frame)
    progress("analyze", "简单文本模型正在标注发音人与表演标签", 0, 4)
    chapter_model = activate_text_model(frame, "simple")
    run_cli(
        "tts_worker.analyze_openai",
        [
            "--book", str(book_path),
            "--chapters", str(chapter_number),
            "--model", chapter_model,
            "--voice-descriptions", str(base_cast),
            "--out", str(plans),
            "--response-cache", cache,
            *common_args(frame),
        ],
    )
    plan_path = plans / f"chapter_{chapter_number:03d}.json"
    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    if plan.get("gate", {}).get("status") != "passed":
        raise RuntimeError(f"章节计划门禁失败：{plan.get('gate')}")

    progress("update-cast", "检查并补全新增角色", 1, 4)
    cast_dir = job_dir / "cast"
    cast_model = activate_text_model(frame, "complex")
    run_cli(
        "tts_worker.book_cast",
        [
            "--book", str(book_path),
            "--update-from-plans", str(plans),
            "--base-cast", str(base_cast),
            "--out", str(cast_dir),
            "--model", cast_model,
            "--response-cache", cache,
            *common_args(frame),
        ],
    )
    cast_file = cast_dir / "descriptions.json"
    cast = json.loads(cast_file.read_text(encoding="utf-8"))
    if cast.get("gate", {}).get("status") != "passed":
        raise RuntimeError(f"增量角色表门禁失败：{cast.get('gate')}")

    progress("synthesize", "MiMo 正在直接合成声音片段", 2, 4)
    activate_text_model(frame, "simple")
    audio_dir = job_dir / "audio"
    run_cli(
        "tts_worker.tts_spans",
        [
            "--plan", str(plan_path),
            "--book", str(book_path),
            "--design-voices", str(cast_file),
            "--strict-design",
            "--out", str(audio_dir),
            "--audio-cache", cache,
            "--audio-cache-dir", str(frame["config"]["audioCacheDir"]),
            "--max-span-chars", "400",
            "--workers", "2",
            *common_args(frame),
        ],
    )
    progress("concat", "拼接并检查整章音频", 3, 4)
    run_cli("tts_worker.concat_wavs", ["--dir", str(audio_dir)])
    audio_path = audio_dir / "full.wav"
    if not audio_path.is_file():
        raise RuntimeError("整章音频未生成")
    records = [
        json.loads(line)
        for line in (audio_dir / "timing.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    if not records or any(item.get("status") != "ok" for item in records):
        raise RuntimeError("声音片段清单不完整")
    return {
        "operation": "chapter",
        "chapterIndex": int(frame["chapterIndex"]),
        "castVersion": cast.get("castVersion"),
        "castFile": str(cast_file),
        "planFile": str(plan_path),
        "audioFile": str(audio_path),
        # concat 阶段有 ffmpeg 时产出的语音档 MP3 与 WAV 同目录，
        # Rust 侧按同目录探测优先返回，不需要显式传递
        "audioBytes": audio_path.stat().st_size,
        "audioDurationSecs": round(sum(float(item.get("audio_duration") or 0) for item in records), 2),
        "spans": len(records),
        "audioCacheHits": sum(bool(item.get("audio_cache_hit")) for item in records),
        "model": chapter_model,
    }


def execute(frame: dict[str, Any]) -> dict[str, Any]:
    job_dir = Path(str(frame["jobDir"])).resolve()
    job_dir.mkdir(parents=True, exist_ok=True)
    config = frame.get("config") or {}
    for key in (
        "AI_SPEECH_BASE_URL", "AI_SPEECH_API_KEY", "AI_SPEECH_MODEL",
        "TTS_TEXT_CACHE_DIR", "TTS_ROLLOUT_DIR",
    ):
        if key in config:
            os.environ[key] = str(config[key])
    os.environ["TTS_ROLLOUT_ENABLED"] = "1" if config.get("rolloutEnabled") else "0"
    book_path = named_input(frame, job_dir)
    operation = str(frame.get("operation") or "")
    if operation == "cast":
        return run_cast(frame, book_path, job_dir)
    if operation == "chapter":
        return run_chapter(frame, book_path, job_dir)
    raise RuntimeError(f"未知 operation：{operation}")


def main() -> int:
    emit({"type": "ready", "protocol": PROTOCOL_VERSION})
    line = sys.stdin.readline()
    if not line:
        return 0
    try:
        frame = json.loads(line)
        if frame.get("type") != "run" or frame.get("protocol") != PROTOCOL_VERSION:
            raise RuntimeError("worker 协议不匹配")
        result = execute(frame.get("job") or {})
        emit({"type": "result", "result": result})
        return 0
    except Exception as exc:  # noqa: BLE001 - 错误经协议返回 Rust
        traceback.print_exc(file=sys.stderr)
        emit({"type": "error", "message": str(exc)[:1200]})
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
