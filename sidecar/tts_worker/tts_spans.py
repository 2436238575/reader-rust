#!/usr/bin/env python3
"""按引号切分声音片段，合并同音色相邻片段，逐片段合成。

- 引号外是叙述：第三人称用旁白，第一人称用视角人物。
- 引号内是台词：说话人取归属结果；结果写旁白时向本地模型定向复问。
- 相邻片段说话人、音色、语气都相同时合并；短于 4 字的片段并入相邻同音色片段。
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import dataclass, field, replace
from pathlib import Path
from urllib import error, request

sys.path.insert(0, str(Path(__file__).parent))

from analyze_openai import openai_chat  # noqa: E402
from mimo_tts import (  # noqa: E402
    DEFAULT_ENV,
    DEFAULT_HOST,
    DEFAULT_MODEL,
    MIMO_CLONE_MODEL,
    MIMO_DESIGN_MODEL,
    TEXT_ONLY_RE,
    TtsClient,
    load_env,
    use_text_profile,
    percentile,
    safe_name,
    validate_endpoint as validate_mimo,
    wav_info,
)
from tts_eval import (  # noqa: E402
    CHAPTER_RE,
    PRONOUNS,
    SECTION_RE,
    TONES,
    Character,
    alias_map,
    base_voice_description,
    character_voice_text,
    load_chapters,
    normalize_name,
    normalize_role,
    stable_role_id,
)
from tts_eval import validate_endpoint as validate_ollama  # noqa: E402

OPEN_QUOTES = {"“": "”", "「": "」", "『": "』"}
CLOSE_QUOTES = set(OPEN_QUOTES.values())


def quote_ranges(text: str) -> tuple[list[tuple[int, int]], bool]:
    """外层引号段（含引号）在段落中的位置与引号栈是否平衡。

    栈式配对是 book_cast 与本模块共用的原语：嵌套引号整段归外层，
    不匹配的闭引号按字面字符处理；不平衡时最后一段开区间到文本末，
    调用方自行决定降级行为（book_cast 照常返回，split_spans 整段降级为叙述）。
    """
    spans: list[tuple[int, int]] = []
    stack: list[str] = []
    start = -1
    for position, char in enumerate(text):
        if char in OPEN_QUOTES:
            if not stack:
                start = position
            stack.append(OPEN_QUOTES[char])
        elif char in CLOSE_QUOTES:
            if stack and char == stack[-1]:
                stack.pop()
                if not stack and start >= 0:
                    spans.append((start, position + 1))
                    start = -1
    if stack and start >= 0:
        spans.append((start, len(text)))
    return spans, not stack
EMPHASIS_QUOTE_CHARS = 6
LABEL_ONLY_RE = re.compile(r"^[\s\u3000]*[\w\u4e00-\u9fff·、]{1,8}[：:][\s\u3000]*$")
SPEAKER_SCHEMA = {
    "type": "object",
    "properties": {"speaker": {"type": "string"}},
    "required": ["speaker"],
}


@dataclass
class Span:
    span: int
    start: int
    end: int
    text: str
    speaker: str
    voice: str
    kind: str
    tone: str
    is_quote: bool
    style: str = ""
    quotes: list[int] = field(default_factory=list)
    speaker_id: str = ""


def split_spans(text: str) -> list[tuple[str, bool]]:
    ranges, balanced = quote_ranges(text)
    if not balanced:
        return [(text, False)]
    spans: list[tuple[str, bool]] = []
    cursor = 0
    for start, end in ranges:
        if cursor < start:
            spans.append((text[cursor:start], False))
        spans.append((text[start:end], True))
        cursor = end
    if cursor < len(text):
        spans.append((text[cursor:], False))
    return [(value, quote) for value, quote in spans if value.strip()]


def strip_outer_quotes(text: str) -> str:
    if len(text) >= 2 and text[0] in OPEN_QUOTES and text[-1] == OPEN_QUOTES[text[0]]:
        return text[1:-1]
    return text


ELLIPSIS_RE = re.compile(r"(?<!…)…(?!…)")
ASCII_DOTS_RE = re.compile(r"\.{3,}")


def normalize_tts_text(text: str) -> str:
    """统一省略号，避免单个「…」被读成连读而没有停顿。"""
    text = ASCII_DOTS_RE.sub("……", text)
    return ELLIPSIS_RE.sub("……", text)


def performance_control(span: Span) -> str:
    """台词同时下发情绪与表演要求；旁白保持默认平静。"""
    if span.kind != "台词":
        return ""
    parts = []
    tone = span.tone.strip()
    if tone and tone != "平静":
        parts.append("情绪：" + tone)
    if span.style.strip():
        parts.append(span.style.strip())
    return "；".join(parts)


def request_fingerprint(spec: dict) -> str:
    raw = json.dumps(spec, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


def write_bytes_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix="audio-", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def roster_characters(roster: list[dict], book_name: str = "") -> dict[str, Character]:
    characters: dict[str, Character] = {}
    for raw in roster:
        item = normalize_role(raw, book_name)
        name = str(item.get("name") or "").strip()
        if not name:
            continue
        characters[name] = Character(
            id=str(item.get("id") or stable_role_id(book_name, name)),
            name=name,
            aliases=[str(alias) for alias in item.get("aliases", [])],
            gender=str(item.get("gender", "未知")),
            age=str(item.get("age", "未知")),
            voice=character_voice_text(item),
            description_version=str(item.get("descriptionVersion") or ""),
            evidence_confidence=str(item.get("evidenceConfidence") or "low"),
            performance_hints=list(item.get("performanceHints") or []),
        )
    return characters


def ask_speaker(
    ollama_url: str,
    model: str,
    paragraphs: list[str],
    index: int,
    quote: str,
    roster: list[dict],
    timeout: int,
    ark: dict | None = None,
) -> dict:
    roster_lines = [
        f"- {item.get('name')}（{item.get('gender', '未知')}）" for item in roster if item.get("name")
    ]
    context_lines = []
    for offset in (-2, -1, 0, 1):
        position = index + offset
        if 0 <= position < len(paragraphs):
            marker = "本段" if offset == 0 else "前文"
            context_lines.append(f"[{position}]（{marker}）{paragraphs[position]}")
    prompt = (
        "你是中文小说的校对助手。判断下面引号里的话是谁说的。\n"
        "只能从角色表里选一个名字；无法判断写「旁白」。贺卡、短信、留言的说话人是发送者。\n"
        "只输出 JSON：{\"speaker\":\"名字\"}。\n\n"
        "【角色表】\n" + ("\n".join(roster_lines) or "（无）") + "\n\n"
        "【上下文】\n" + "\n".join(context_lines) + "\n\n"
        f"【引号】{quote}\n"
    )
    if ark is not None:
        response = openai_chat(
            ark["base_url"],
            ark["api_key"],
            ark["model"],
            [{"role": "user", "content": prompt}],
            2048,
            timeout,
            schema=SPEAKER_SCHEMA,
            allow_private=ark.get("allow_private", False),
        )
        content = response.get("content", "")
        try:
            parsed = json.loads(content)
            returned = str(parsed.get("speaker", "")).strip()
        except json.JSONDecodeError:
            returned = ""
        return {
            "speaker": returned,
            "elapsed": response.get("elapsed", 0),
            "cached_tokens": response.get("cached_tokens"),
            "response_cache_hit": response.get("response_cache_hit", False),
        }
    body = {
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "stream": False,
        "format": SPEAKER_SCHEMA,
        "keep_alive": "30m",
        "options": {"temperature": 0, "num_ctx": 8192, "num_predict": 64},
    }
    payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
    req = request.Request(
        ollama_url + "/api/chat",
        data=payload,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    started = time.perf_counter()
    try:
        with request.build_opener().open(req, timeout=timeout) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except error.HTTPError as exc:
        return {"speaker": "", "error": f"HTTP {exc.code}", "elapsed": time.perf_counter() - started}
    content = data.get("message", {}).get("content", "")
    try:
        parsed = json.loads(content)
        returned = str(parsed.get("speaker", "")).strip()
    except json.JSONDecodeError:
        returned = ""
    return {"speaker": returned, "elapsed": time.perf_counter() - started}


def resolve_returned(name: str, characters: dict[str, Character], names: dict[str, str]) -> str:
    normalized = normalize_name(name)
    if not normalized or normalized in ("旁白", "未知", "不确定"):
        return "旁白"
    if normalized in names:
        return names[normalized]
    if normalized in characters:
        return normalized
    if len(normalized) >= 2:
        candidates = [
            key for key in characters if len(key) > len(normalized) and key.endswith(normalized)
        ]
        if len(candidates) == 1:
            return candidates[0]
    return "旁白"


def build_spans(
    paragraphs: list[str],
    plan: dict,
    voice_map: dict[str, str],
    pov: str,
    ollama_url: str,
    ollama_model: str,
    allow_reask: bool,
    timeout: int,
    thoughts: str = "narrator",
    keep_labels: bool = True,
    text_reask: dict | None = None,
    book_name: str = "",
) -> tuple[list[Span], list[dict], list[dict]]:
    segments = {int(item["i"]): item for item in plan.get("segments", [])}
    roster = plan.get("roster", [])
    characters = roster_characters(roster, book_name)
    names = alias_map(characters)
    narration_voice = voice_map.get(pov, voice_map.get("旁白", "白桦")) if pov else voice_map.get("旁白", "白桦")
    spans: list[Span] = []
    reasks: list[dict] = []
    skipped_labels: list[dict] = []

    for index, paragraph in enumerate(paragraphs):
        segment = segments.get(index)
        if not segment:
            continue
        plan_speaker = segment.get("speaker", "旁白")
        plan_tone = segment.get("tone", "平静")
        plan_style = str(segment.get("style") or "")
        plan_kind = segment.get("kind", "")
        pieces = split_spans(paragraph)
        quotes = [piece for piece in pieces if piece[1]]
        quote_only = bool(quotes) and not any(
            TEXT_ONLY_RE.sub("", raw) for raw, is_quote in pieces if not is_quote
        )
        for piece_index, (raw, is_quote) in enumerate(pieces):
            text = normalize_tts_text(strip_outer_quotes(raw) if is_quote else raw)
            if not TEXT_ONLY_RE.sub("", text):
                continue
            if is_quote:
                # 心理/叙述里的短引号多半是强调词，不单独换人
                if (
                    plan_kind in ("心理", "叙述")
                    and not quote_only
                    and len(TEXT_ONLY_RE.sub("", text)) <= EMPHASIS_QUOTE_CHARS
                ):
                    spans.append(
                        Span(
                            span=len(spans),
                            start=index,
                            end=index,
                            text=text,
                            speaker=pov if pov else "旁白",
                            voice=narration_voice,
                            kind="叙述",
                            tone="平静",
                            is_quote=False,
                        )
                    )
                    continue
                speaker = plan_speaker
                previous_speaker = spans[-1].speaker if spans and spans[-1].is_quote else ""
                if (
                    speaker in ("旁白", "")
                    and quote_only
                    and previous_speaker not in ("", "旁白", "系统")
                ):
                    # 只有引号的段落是上一段台词的延续，沿用上一段说话人
                    speaker = previous_speaker
                    reasks.append(
                        {
                            "index": index,
                            "quote": raw[:120],
                            "plan": plan_speaker,
                            "returned": "",
                            "resolved": speaker,
                            "source": "inherit",
                        }
                    )
                elif (
                    speaker in ("旁白", "")
                    or len(quotes) > 1
                    or (not quote_only and plan_kind != "对话")
                ):
                    if allow_reask:
                        try:
                            answer = ask_speaker(
                                ollama_url, ollama_model, paragraphs, index, raw, roster, timeout,
                                ark=text_reask,
                            )
                            source = "ark" if text_reask is not None else "ollama"
                        except Exception as exc:  # noqa: BLE001 - 本地模型不可用时沿用归属结果
                            print(
                                f"  复问失败，沿用归属结果：{index} {type(exc).__name__}",
                                file=sys.stderr,
                            )
                            answer = {"speaker": plan_speaker or "旁白", "elapsed": 0}
                            source = "fallback"
                        resolved = resolve_returned(answer.get("speaker", ""), characters, names)
                        reasks.append(
                            {
                                "index": index,
                                "quote": raw[:120],
                                "plan": plan_speaker,
                                "returned": answer.get("speaker", ""),
                                "resolved": resolved,
                                "elapsed": round(answer.get("elapsed", 0), 2),
                                "source": source,
                                "cached_tokens": answer.get("cached_tokens"),
                                "response_cache_hit": answer.get("response_cache_hit", False),
                            }
                        )
                        speaker = resolved
                    else:
                        speaker = "旁白"
                if speaker in PRONOUNS:
                    speaker = "旁白"
                voice = voice_map.get(speaker, voice_map.get("苏打", "苏打"))
                spans.append(
                    Span(
                        span=len(spans),
                        start=index,
                        end=index,
                        text=text,
                        speaker=speaker,
                        voice=voice,
                        kind="台词",
                        tone=plan_tone,
                        is_quote=True,
                        style=plan_style,
                        quotes=[piece_index],
                    )
                )
            else:
                if not keep_labels and LABEL_ONLY_RE.match(text):
                    skipped_labels.append({"start": index, "text": text})
                    continue
                speaker = pov if pov else "旁白"
                voice = narration_voice
                if (
                    not pov
                    and thoughts == "character"
                    and not quotes
                    and plan_kind == "心理"
                    and plan_speaker not in ("旁白", "系统", "")
                ):
                    speaker = plan_speaker
                    voice = voice_map.get(speaker, voice_map.get("苏打", "苏打"))
                spans.append(
                    Span(
                        span=len(spans),
                        start=index,
                        end=index,
                        text=text,
                        speaker=speaker,
                        voice=voice,
                        kind="叙述",
                        tone="平静",
                        is_quote=False,
                    )
                )
    for span in spans:
        if span.speaker in ("旁白", "系统"):
            span.speaker_id = stable_role_id(book_name, span.speaker)
            continue
        canonical = names.get(normalize_name(span.speaker), span.speaker)
        character = characters.get(canonical)
        span.speaker_id = (
            character.id if character is not None and character.id
            else stable_role_id(book_name, span.speaker)
        )
    return spans, reasks, skipped_labels


def merge_spans(spans: list[Span]) -> list[Span]:
    if not spans:
        return spans
    merged: list[Span] = [spans[0]]
    for span in spans[1:]:
        previous = merged[-1]
        same = (
            previous.speaker == span.speaker
            and previous.voice == span.voice
            and previous.tone == span.tone
            and previous.style == span.style
        )
        if same:
            previous.text += span.text
            previous.end = span.end
            previous.quotes.extend(span.quotes)
            continue
        merged.append(span)
    for index, span in enumerate(merged):
        span.span = index
    return merged


def split_oversized_text(text: str, limit: int) -> list[str]:
    parts: list[str] = []
    remaining = text
    while len(remaining) > limit:
        cut = max(remaining.rfind(mark, 0, limit + 1) for mark in ("，", ",", "、", "：", ":", " "))
        cut = limit if cut < limit // 2 else cut + 1
        parts.append(remaining[:cut])
        remaining = remaining[cut:]
    if remaining:
        parts.append(remaining)
    return parts


def split_text_to_limit(text: str, limit: int) -> list[str]:
    if limit <= 0 or len(text) <= limit:
        return [text]
    sentences = [item for item in re.findall(r".+?(?:[。！？!?；;]+|$)", text, flags=re.S) if item]
    chunks: list[str] = []
    current = ""
    for sentence in sentences:
        if len(sentence) > limit:
            if current:
                chunks.append(current)
                current = ""
            pieces = split_oversized_text(sentence, limit)
            chunks.extend(pieces[:-1])
            current = pieces[-1]
        elif current and len(current) + len(sentence) > limit:
            chunks.append(current)
            current = sentence
        else:
            current += sentence
    if current:
        chunks.append(current)
    return chunks or [text]


def limit_span_length(spans: list[Span], limit: int) -> list[Span]:
    if limit <= 0:
        return spans
    limited: list[Span] = []
    for span in spans:
        parts = split_text_to_limit(span.text, limit)
        for position, text in enumerate(parts):
            limited.append(
                replace(
                    span,
                    span=len(limited),
                    text=text,
                    quotes=list(span.quotes) if position == 0 else [],
                )
            )
    return limited


def plan_gate_issues(plan: dict, chapter) -> list[dict]:
    issues: list[dict] = []
    if plan.get("gate", {}).get("status") == "failed":
        issues.append({"type": "planGate", "issues": plan["gate"].get("issues") or []})
    raw_segments = plan.get("segments")
    if not isinstance(raw_segments, list):
        return [{"type": "segmentsNotArray"}]
    expected = set(range(len(chapter.paragraphs)))
    seen: set[int] = set()
    duplicates: set[int] = set()
    invalid: list[int] = []
    for segment in raw_segments:
        try:
            index = int(segment.get("i"))
        except (TypeError, ValueError):
            continue
        if index in seen:
            duplicates.add(index)
        seen.add(index)
        if (
            index not in expected
            or segment.get("kind") not in ("对话", "心理", "叙述")
            or segment.get("tone") not in TONES
            or not str(segment.get("speaker") or "").strip()
            or len(str(segment.get("style") or "")) > 16
        ):
            invalid.append(index)
    missing = sorted(expected - seen)
    if missing:
        issues.append({"type": "missing", "indices": missing})
    if duplicates:
        issues.append({"type": "duplicates", "indices": sorted(duplicates)})
    if invalid:
        issues.append({"type": "invalidSegments", "indices": invalid})
    if int(plan.get("covered", len(seen))) != len(seen & expected):
        issues.append({"type": "coveredMismatch", "reported": plan.get("covered"), "actual": len(seen & expected)})
    return issues


def resolve_voice_plan(
    speaker: str,
    sample_uri: str,
    role: dict,
    description: str,
    span_voice: str,
    model: str,
) -> tuple[str, str, dict]:
    """单个声音片段的合成方式：克隆样本 > 手动指定的预设音色 > voicedesign
    音色描述；都没有时回落到片段自动映射的预设音色。
    返回 (voice_label, tts_kind, spec 附加字段)。"""
    if sample_uri:
        digest = hashlib.sha256(sample_uri.encode("ascii")).hexdigest()
        return f"clone:{speaker}", "clone", {
            "model": MIMO_CLONE_MODEL,
            "sample_sha256": digest,
        }
    preset = str(role.get("presetVoice") or "")
    if preset:
        return preset, "preset", {"model": model, "voice": preset}
    if description:
        return "voicedesign", "voicedesign", {
            "model": MIMO_DESIGN_MODEL,
            "description": description,
            "description_version": str(role.get("descriptionVersion") or ""),
        }
    return span_voice, "preset", {"model": model, "voice": span_voice}


def chapter_title_text(number: int, title: str) -> str:
    """章节名播报文本：标题本身已带「第N章」前缀（部分网文章节命名如此，
    Rust 导出还会再拼一层章号形成双前缀）就原样使用，不重复加章号。"""
    stripped = title.strip()
    if CHAPTER_RE.match(stripped) or SECTION_RE.match(stripped):
        return stripped
    return f"第{number}章 {stripped}"


def prepend_chapter_title(
    spans: list[Span], number: int, title: str, narrator_voice: str
) -> list[Span]:
    """片段清单头部插入章节名播报段（旁白音色）。

    在 merge 之后插入：与首个旁白正文段保持独立请求，标题念完有
    段间静音；`start/end` 置 0 表示不属于正文段落索引。
    """
    if not title.strip() or not spans:
        return spans
    head = Span(
        span=0,
        start=0,
        end=0,
        text=chapter_title_text(number, title),
        speaker="旁白",
        voice=narrator_voice,
        kind="叙述",
        tone="平静",
        is_quote=False,
    )
    result = [head, *spans]
    for position, item in enumerate(result):
        item.span = position
    return result


def run(args: argparse.Namespace) -> int:
    env = use_text_profile(load_env(Path(args.env)), "simple")
    api_key = env.get("AI_SPEECH_API_KEY", "").strip()
    if not api_key:
        print("AI_SPEECH_API_KEY 为空", file=sys.stderr)
        return 2
    mimo_url = validate_mimo(env.get("AI_SPEECH_BASE_URL", DEFAULT_HOST).strip() or DEFAULT_HOST)
    model = env.get("AI_SPEECH_MODEL", DEFAULT_MODEL).strip() or DEFAULT_MODEL
    ollama_url = args.ollama_host
    client = TtsClient(base_url=mimo_url, api_key=api_key, model=model)

    book_path = Path(args.book)
    chapters = load_chapters(book_path)
    plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))
    number = int(plan["chapter"])
    chapter = chapters.get(number)
    if chapter is None:
        print(f"书里没有第 {number} 章", file=sys.stderr)
        return 2
    gate_issues = plan_gate_issues(plan, chapter)
    if gate_issues:
        print("章节计划门禁失败：" + json.dumps(gate_issues, ensure_ascii=False), file=sys.stderr)
        return 2
    reask_model = args.reask_model or str(plan.get("model") or "")
    use_text = args.reask_backend == "text" or (
        args.reask_backend == "auto" and not args.ollama_host.strip()
    )
    ollama_model = args.reask_model if args.reask_model and not use_text else args.ollama_model
    text_reask: dict | None = None
    if not args.no_reask:
        if use_text:
            if not reask_model:
                print("文本模型复问需要 --reask-model 或章节计划中的 model", file=sys.stderr)
                return 2
            text_key = env.get("TTS_TEXT_ACTIVE_API_KEY", "").strip()
            text_base = env.get("TTS_TEXT_ACTIVE_BASE_URL", "").strip()
            if not text_key or not text_base:
                print("文本模型复问需要 TTS_TEXT_ACTIVE_API_KEY 与 TTS_TEXT_ACTIVE_BASE_URL", file=sys.stderr)
                return 2
            text_reask = {
                "base_url": text_base,
                "api_key": text_key,
                "model": reask_model,
                "allow_private": args.allow_private,
            }
        else:
            if not args.ollama_host.strip() or not ollama_model.strip():
                print("Ollama 复问需要显式配置 --ollama-host 与 --ollama-model", file=sys.stderr)
                return 2
            ollama_url = validate_ollama(args.ollama_host, args.allow_private)
    voice_map = json.loads(Path(args.voice_map).read_text(encoding="utf-8")) if args.voice_map else {}
    voice_map.setdefault("旁白", args.narrator_voice)
    voice_map.setdefault("系统", args.system_voice)
    design_voices: dict[str, dict] = {}
    cast_version = ""
    if args.design_voices:
        data = json.loads(Path(args.design_voices).read_text(encoding="utf-8"))
        if data.get("missing") or data.get("gate", {}).get("status") == "failed":
            print(f"角色表门禁失败：missing={data.get('missing')} gate={data.get('gate')}", file=sys.stderr)
            return 2
        cast_version = str(data.get("castVersion") or "")
        raw_roles: list[dict] = []
        if isinstance(data.get("descriptions"), dict):
            raw_roles = [
                {"name": str(key), "description": str(value)}
                for key, value in data["descriptions"].items()
            ]
        elif isinstance(data.get("characters"), list):
            raw_roles = [item for item in data["characters"] if isinstance(item, dict)]
        for raw in raw_roles:
            role = normalize_role(raw, book_path.stem)
            # 手动指定了预设音色的角色不需要音色描述（合成走预设分支）
            if not role.get("name"):
                continue
            if not base_voice_description(role) and not role.get("presetVoice"):
                continue
            design_voices[str(role["name"])] = role
            for alias in role.get("aliases") or []:
                design_voices.setdefault(str(alias), role)
    clone_samples: dict[str, str] = {}
    clone_meta: dict[str, dict] = {}
    if args.clone_voices:
        data = json.loads(Path(args.clone_voices).read_text(encoding="utf-8"))
        for name, item in (data.get("voices") or {}).items():
            sample_path = Path(str(item.get("sample") or ""))
            if not sample_path.is_absolute():
                sample_path = Path(args.clone_voices).parent / sample_path
            if not sample_path.is_file():
                print(f"克隆样本不存在：{sample_path}", file=sys.stderr)
                return 2
            raw = sample_path.read_bytes()
            clone_samples[str(name)] = "data:audio/wav;base64," + base64.b64encode(raw).decode()
            clone_meta[str(name)] = {
                **{key: value for key, value in item.items() if key != "sample"},
                "sample": str(sample_path),
            }
        for name in clone_samples:
            voice_map[name] = f"clone:{name}"

    started = time.perf_counter()
    spans, reasks, skipped_labels = build_spans(
        chapter.paragraphs,
        plan,
        voice_map,
        args.pov,
        ollama_url,
        ollama_model,
        not args.no_reask,
        args.reask_timeout,
        args.thoughts,
        args.keep_labels,
        text_reask=text_reask,
        book_name=book_path.stem,
    )
    fallback_reasks = [item for item in reasks if item.get("source") == "fallback"]
    if fallback_reasks and args.strict_design:
        print("严格 design 模式拒绝复问回退，请先复核说话人", file=sys.stderr)
        return 2
    merged = limit_span_length(merge_spans(spans), args.max_span_chars)
    # 章节名用旁白音色播报，作为整章音频的第一段
    merged = prepend_chapter_title(
        merged, number, chapter.title, voice_map.get("旁白", args.narrator_voice)
    )
    missing_design: list[str] = []
    if design_voices:
        missing_design = sorted(
            {
                span.speaker
                for span in merged
                if span.speaker not in design_voices
                and span.speaker not in clone_samples
                and span.speaker not in ("旁白", "系统")
            }
        )
        if missing_design:
            print("没有音色描述，使用预设音色：" + "、".join(missing_design), file=sys.stderr)
            if args.strict_design:
                print("严格 design 模式已停止；请先更新角色表", file=sys.stderr)
                return 2
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "spans.json").write_text(
        json.dumps(
            {
                "chapter": number,
                "cast_version": cast_version,
                "max_span_chars": args.max_span_chars,
                "degraded": bool(fallback_reasks or missing_design),
                "voices": voice_map,
                "design_speakers": sorted(design_voices),
                "clone_voices": {name: item["sample"] for name, item in clone_meta.items()},
                "reasks": reasks,
                "skipped_labels": skipped_labels,
                "spans": [span.__dict__ for span in merged],
            },
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    print(
        f"第{number}章：切出 {len(spans)} 个片段，合并与限长后 {len(merged)} 个，"
        f"复问 {len(reasks)} 次，用时 {time.perf_counter()-started:.1f}s"
    )
    print(f"片段清单 {out_dir/'spans.json'}")
    if args.dry_run:
        for span in merged:
            print(
                f"  {span.span:03d} [{span.start}-{span.end}] {span.kind} "
                f"{span.speaker}/{span.voice} {span.text[:50]}"
            )
        return 0

    def build_request(span: Span) -> dict:
        sample_uri = clone_samples.get(span.speaker, "")
        role = design_voices.get(span.speaker, {})
        description = character_voice_text(role) if role else ""
        description_version = str(role.get("descriptionVersion") or "")
        speaker_id = str(role.get("id") or span.speaker_id or stable_role_id(book_path.stem, span.speaker))
        control = performance_control(span)
        spec = {
            "version": 2,
            "speaker_id": speaker_id,
            "text": span.text,
            "control": control,
            "format": "wav",
            "message_layout": "natural-language-v1",
        }
        voice_label, tts_kind, extra = resolve_voice_plan(
            span.speaker, sample_uri, role, description, span.voice, model
        )
        spec.update(extra)
        return {
            "sample_uri": sample_uri,
            "description": description,
            "description_version": description_version,
            "speaker_id": speaker_id,
            "evidence_confidence": str(role.get("evidenceConfidence") or "low"),
            "control": control,
            "voice_label": voice_label,
            "tts_kind": tts_kind,
            "hash": request_fingerprint(spec),
        }

    requests = {span.span: build_request(span) for span in merged}
    audio_cache_dir = Path(args.audio_cache_dir)
    if args.audio_cache != "off":
        audio_cache_dir.mkdir(parents=True, exist_ok=True)
    cache_locks: dict[str, threading.Lock] = {}
    cache_locks_guard = threading.Lock()

    def cache_lock(key: str) -> threading.Lock:
        with cache_locks_guard:
            return cache_locks.setdefault(key, threading.Lock())

    def load_or_synthesize(span: Span, details: dict) -> tuple[dict, bool]:
        key = details["hash"]
        cache_path = audio_cache_dir / f"{key}.wav"
        with cache_lock(key):
            if args.audio_cache == "readwrite":
                try:
                    cached_audio = cache_path.read_bytes()
                except OSError:
                    cached_audio = b""
                if cached_audio and wav_info(cached_audio):
                    return {"audio": cached_audio, "attempt": 0}, True
            if details["sample_uri"]:
                result = client.synthesize_clone(
                    span.text, details["sample_uri"], details["control"]
                )
            elif details["description"]:
                result = client.synthesize_design(
                    span.text, details["description"], details["control"]
                )
            else:
                result = client.synthesize(
                    span.text, span.voice, details["control"]
                )
            if not wav_info(result["audio"]):
                raise RuntimeError("响应不是有效 WAV")
            if args.audio_cache != "off":
                write_bytes_atomic(cache_path, result["audio"])
            return result, False

    completed: dict[int, dict] = {}
    if args.resume and (out_dir / "timing.jsonl").is_file():
        for line in (out_dir / "timing.jsonl").read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError:
                continue
            file_name = str(record.get("file") or "")
            try:
                index = int(record.get("index", -1))
            except (TypeError, ValueError):
                continue
            expected = requests.get(index, {}).get("hash")
            if (
                record.get("status") == "ok"
                and file_name
                and (out_dir / file_name).is_file()
                and record.get("request_hash") == expected
            ):
                record["resume_hit"] = True
                completed[index] = record
        if completed:
            print(f"续跑：跳过已完成 {len(completed)} 段")
    records: list[dict] = [completed[index] for index in sorted(completed)]
    pending = [span for span in merged if span.span not in completed]
    done = len(records)

    def work(span: Span) -> dict:
        started_one = time.perf_counter()
        details = requests[span.span]
        control = details["control"]
        voice_label = details["voice_label"]
        tts_kind = details["tts_kind"]
        audio_cache_hit = False
        try:
            result, audio_cache_hit = load_or_synthesize(span, details)
            elapsed = time.perf_counter() - started_one
            info = wav_info(result["audio"])
            name = (
                f"{span.span:04d}_{span.start:04d}-{span.end:04d}_"
                f"{safe_name(span.speaker)}_{safe_name(voice_label)}.wav"
            )
            (out_dir / name).write_bytes(result["audio"])
            return {
                "chapter": f"ch{number}",
                "index": span.span,
                "start": span.start,
                "end": span.end,
                "speaker": span.speaker,
                "speaker_id": details["speaker_id"],
                "description_version": details["description_version"],
                "evidence_confidence": details["evidence_confidence"],
                "voice": voice_label,
                "tts_kind": tts_kind,
                "kind": span.kind,
                "chars": len(span.text),
                "request_hash": details["hash"],
                "audio_cache_hit": audio_cache_hit,
                "resume_hit": False,
                "status": "ok",
                "latency_s": round(elapsed, 2),
                "http_attempt": result["attempt"],
                "audio_bytes": len(result["audio"]),
                "audio_duration": info["duration"] if info else None,
                "file": name,
                "text": span.text[:80],
                "gap_after": args.label_gap if span.text.rstrip().endswith(("：", ":")) else 0.25,
                "tone": span.tone,
                "style": span.style,
                "control": control,
            }
        except Exception as exc:
            return {
                "chapter": f"ch{number}",
                "index": span.span,
                "start": span.start,
                "end": span.end,
                "speaker": span.speaker,
                "speaker_id": details["speaker_id"],
                "description_version": details["description_version"],
                "evidence_confidence": details["evidence_confidence"],
                "voice": voice_label,
                "tts_kind": tts_kind,
                "kind": span.kind,
                "chars": len(span.text),
                "request_hash": details["hash"],
                "audio_cache_hit": audio_cache_hit,
                "resume_hit": False,
                "status": "error",
                "latency_s": round(time.perf_counter() - started_one, 2),
                "error": str(exc)[:300],
                "tone": span.tone,
                "style": span.style,
                "control": control,
                "file": "",
            }

    with ThreadPoolExecutor(max_workers=max(1, args.workers)) as pool:
        futures = {pool.submit(work, span): span for span in pending}
        for future in as_completed(futures):
            records.append(future.result())
            done += 1
            if done % 10 == 0 or done == len(merged):
                ok = sum(1 for record in records if record["status"] == "ok")
                print(f"  {done}/{len(merged)}，成功 {ok}，已用 {time.perf_counter()-started:.0f}s")

    records.sort(key=lambda record: record["index"])
    (out_dir / "timing.jsonl").write_text(
        "\n".join(json.dumps(record, ensure_ascii=False) for record in records) + "\n",
        encoding="utf-8",
    )
    ok = [record for record in records if record["status"] == "ok"]
    resume_hits = sum(bool(record.get("resume_hit")) for record in ok)
    audio_hits = sum(
        bool(record.get("audio_cache_hit")) and not record.get("resume_hit") for record in ok
    )
    network_ok = [
        record for record in ok
        if not record.get("resume_hit") and not record.get("audio_cache_hit")
    ]
    latencies = [record["latency_s"] for record in network_ok]
    fallback = sum(1 for item in reasks if item.get("source") == "fallback")
    lines = [
        "# 声音片段合成记录",
        "",
        f"- 片段 {len(merged)}，成功 {len(ok)}，失败 {len(records)-len(ok)}",
        f"- 单请求上限 {args.max_span_chars} 字；降级 {'是' if fallback_reasks or missing_design else '否'}",
        f"- 本次续跑复用 {resume_hits}，共享音频缓存命中 {audio_hits}，实际模型合成 {len(network_ok)}",
        f"- 复问 {len(reasks)} 次，其中复问模型不可用回退 {fallback} 次" if reasks else "- 复问 0 次",
        f"- 本次模型合成耗时 {sum(latencies):.1f}s，平均 {sum(latencies)/len(latencies):.2f}s" if latencies else "- 本次没有模型合成请求",
        f"- 模型请求延迟 p50 {percentile(latencies,0.5):.2f}s，p95 {percentile(latencies,0.95):.2f}s，最大 {max(latencies) if latencies else 0:.2f}s" if latencies else "- 模型请求延迟：无本次网络样本",
        f"- 音频总时长 {sum(record['audio_duration'] for record in ok if record.get('audio_duration')):.1f}s",
    ]
    (out_dir / "summary.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"完成：{len(ok)}/{len(records)}，摘要 {out_dir/'summary.md'}")
    return 0 if len(ok) == len(records) else 1


def main() -> int:
    parser = argparse.ArgumentParser(description="按引号切分片段后合成")
    parser.add_argument("--plan", required=True)
    parser.add_argument("--book", required=True)
    parser.add_argument("--voice-map", help="JSON：说话人 -> 音色")
    parser.add_argument("--design-voices", help="JSON：角色 -> 音色描述，命中时用 voicedesign")
    parser.add_argument("--strict-design", action="store_true", help="角色缺少描述时停止，不回退预设音色")
    parser.add_argument("--clone-voices", help="JSON：角色 -> 冻结的样本 WAV，命中时用 voiceclone")
    parser.add_argument("--out", required=True)
    parser.add_argument("--env", default=str(DEFAULT_ENV))
    parser.add_argument("--pov", default="", help="第一人称视角人物")
    parser.add_argument("--narrator-voice", default="白桦")
    parser.add_argument("--system-voice", default="苏打")
    parser.add_argument("--ollama-host", default="")
    parser.add_argument("--ollama-model", default="")
    parser.add_argument("--reask-backend", choices=["auto", "text", "ollama"], default="auto", help="auto 跟随章节计划；显式 ollama-host 时使用本地模型")
    parser.add_argument("--reask-model", default="", help="覆盖复问模型；默认取章节计划的 model")
    parser.add_argument("--allow-private", action="store_true")
    parser.add_argument("--reask-timeout", type=int, default=120)
    parser.add_argument("--thoughts", choices=["narrator", "character"], default="narrator", help="第三人称心理活动用旁白还是角色声音")
    label_group = parser.add_mutually_exclusive_group()
    label_group.add_argument("--keep-labels", dest="keep_labels", action="store_true", help="保留「苏桃：」这类纯标签（默认）")
    label_group.add_argument("--skip-labels", dest="keep_labels", action="store_false", help="跳过「苏桃：」这类纯标签")
    parser.set_defaults(keep_labels=True)
    parser.add_argument("--label-gap", type=float, default=0.6, help="说话人标签后的静音秒数")
    parser.add_argument("--max-span-chars", type=int, default=400, help="单个合成请求最大字符数，0 表示不限")
    parser.add_argument("--no-reask", action="store_true")
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--audio-cache", choices=["readwrite", "refresh", "off"], default="readwrite", help="共享 MiMo WAV 缓存")
    parser.add_argument("--audio-cache-dir", default=str(Path(__file__).parent / ".cache" / "audio"))
    parser.add_argument("--resume", action="store_true", help="按请求指纹跳过当前目录里仍有效的成功片段")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    return run(args)


if __name__ == "__main__":
    raise SystemExit(main())
