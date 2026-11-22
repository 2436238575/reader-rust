import json
from pathlib import Path
import shutil
import sys
import time
import wave


def emit(value):
    sys.stdout.write(json.dumps(value, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def main():
    emit({"type": "ready", "protocol": 1})
    frame = json.loads(sys.stdin.readline())
    job = frame["job"]
    root = Path(job["jobDir"])
    root.mkdir(parents=True, exist_ok=True)
    cast = root / "cast"
    cast.mkdir(exist_ok=True)
    cast_file = cast / "descriptions.json"
    if job["operation"] == "cast":
        if int(job.get("top") or 0) == 99:
            emit({"type": "progress", "phase": "cast", "message": "waiting for cancel", "done": 0, "total": 1})
            time.sleep(30)
        cast_file.write_text(json.dumps({
            "model": "fake-cast",
            "castVersion": "cast_fake_1",
            "missing": [],
            "gate": {"status": "passed", "issues": []},
            "characters": [
                {
                    "id": "role_fake_a", "name": "甲", "aliases": [], "gender": "未知", "age": "青年",
                    "personality": "", "voiceDescription": "平稳声线", "performanceHints": [],
                    "evidenceConfidence": "medium", "descriptionVersion": "voice_a", "turns": 2,
                    "chapterCount": 1, "first": 1, "last": 1,
                    "sources": [{"index": 1, "quote": "甲说话"}],
                },
                {
                    "id": "role_fake_b", "name": "乙", "aliases": [], "gender": "未知", "age": "青年",
                    "personality": "", "voiceDescription": "清亮声线", "performanceHints": [],
                    "evidenceConfidence": "medium", "descriptionVersion": "voice_b", "turns": 2,
                    "chapterCount": 1, "first": 1, "last": 1,
                    "sources": [{"index": 1, "quote": "乙回答"}],
                },
            ],
        }), encoding="utf-8")
        emit({"type": "progress", "phase": "cast", "message": "fake cast", "done": 1, "total": 1})
        emit({"type": "result", "result": {"operation": "cast", "castVersion": "cast_fake_1", "characters": 2, "castFile": str(cast_file)}})
        return 0
    shutil.copyfile(job["castPath"], cast_file)
    plans = root / "plans"
    plans.mkdir(exist_ok=True)
    plan_file = plans / "chapter_001.json"
    plan_file.write_text(json.dumps({"chapter": 1, "covered": 1, "gate": {"status": "passed", "issues": []}, "segments": []}), encoding="utf-8")
    audio = root / "audio"
    audio.mkdir(exist_ok=True)
    audio_file = audio / "full.wav"
    with wave.open(str(audio_file), "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(24000)
        handle.writeframes(b"\0\0" * 2400)
    # 模拟拼接阶段产出的语音档 MP3（真实现由 concat_wavs 调 ffmpeg 生成）
    mp3_file = audio / "full.mp3"
    mp3_file.write_bytes(b"ID3 fake mp3 frames")
    emit({"type": "result", "result": {
        "operation": "chapter",
        "chapterIndex": job["chapterIndex"],
        "castVersion": "cast_fake_1",
        "castFile": str(cast_file),
        "planFile": str(plan_file),
        "audioFile": str(audio_file),
        "audioMp3File": str(mp3_file),
        "audioBytes": audio_file.stat().st_size,
        "audioDurationSecs": 0.1,
        "spans": 1,
        "audioCacheHits": 0,
        "model": "fake-tts",
    }})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
