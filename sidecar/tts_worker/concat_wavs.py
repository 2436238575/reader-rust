#!/usr/bin/env python3
"""把逐请求 WAV 按段号拼成一个章节音频，便于试听。"""

from __future__ import annotations

import argparse
import json
import wave
from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", required=True, help="含 timing.jsonl 与 wav 的目录")
    parser.add_argument("--out", help="输出 WAV，默认 <dir>/full.wav")
    parser.add_argument("--gap", type=float, default=0.25, help="段间静音秒数")
    parser.add_argument("--label-gap", type=float, default=0.6, help="说话人标签后的静音秒数")
    parser.add_argument("--limit", type=int, default=0, help="只拼前 N 段，用于试听")
    parser.add_argument("--allow-partial", action="store_true", help="明确允许缺失或失败片段；默认拒绝生成完整音频")
    args = parser.parse_args()

    source = Path(args.dir)
    records = [
        json.loads(line)
        for line in (source / "timing.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    records.sort(key=lambda item: item["index"])
    if args.limit:
        records = records[: args.limit]
    target = Path(args.out) if args.out else source / "full.wav"
    span_text: dict = {}
    spans_path = source / "spans.json"
    if spans_path.is_file():
        data = json.loads(spans_path.read_text(encoding="utf-8"))
        span_text = {item.get("span"): item.get("text", "") for item in data.get("spans", [])}

    if spans_path.is_file() and not args.limit:
        expected = set(span_text)
        actual = {int(item.get("index", -1)) for item in records}
        missing = sorted(expected - actual)
        duplicates = sorted({index for index in actual if sum(int(item.get("index", -1)) == index for item in records) > 1})
        if missing or duplicates:
            print(f"拼接门禁失败：缺少记录 {missing}，重复记录 {duplicates}")
            if not args.allow_partial:
                return 1

    params = None
    frames: list[bytes] = []
    manifest: list[str] = []
    errors: list[str] = []
    used = 0
    previous: dict | None = None
    for record in records:
        if record.get("status") != "ok" or not record.get("file"):
            manifest.append(f"跳过 #{record['index']} {record['speaker']} {record.get('status')}")
            errors.append(f"记录失败 #{record['index']}")
            continue
        path = source / record["file"]
        if not path.is_file():
            manifest.append(f"缺失 #{record['index']} {record['file']}")
            errors.append(f"文件缺失 #{record['index']}")
            continue
        with wave.open(str(path), "rb") as handle:
            current = (
                handle.getnchannels(),
                handle.getsampwidth(),
                handle.getframerate(),
            )
            if params is None:
                params = current
            if current != params:
                manifest.append(f"格式不一致，跳过 #{record['index']} {current}")
                errors.append(f"格式不一致 #{record['index']}")
                continue
            if frames and previous is not None:
                gap = previous.get("gap_after")
                if gap is None:
                    previous_text = previous.get("text") or span_text.get(previous.get("index"), "")
                    gap = (
                        args.label_gap
                        if previous_text.rstrip().endswith(("：", ":"))
                        else args.gap
                    )
                if gap > 0:
                    silence_frames = int(params[2] * gap)
                    frames.append(b"\x00" * silence_frames * params[0] * params[1])
            frames.append(handle.readframes(handle.getnframes()))
            previous = record
            used += 1
            manifest.append(
                f"#{record['index']:04d} {record['speaker']} / {record['voice']} "
                f"{record['audio_duration']}s {record['file']}"
            )

    if errors and not args.allow_partial:
        print("拼接门禁失败：" + "；".join(errors[:20]))
        return 1
    if params is None:
        print("没有可拼接的音频")
        return 2
    with wave.open(str(target), "wb") as output:
        output.setnchannels(params[0])
        output.setsampwidth(params[1])
        output.setframerate(params[2])
        output.writeframes(b"".join(frames))
    (source / "manifest.txt").write_text("\n".join(manifest) + "\n", encoding="utf-8")
    print(f"拼接 {used} 段 -> {target}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
