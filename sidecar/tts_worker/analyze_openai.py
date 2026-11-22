#!/usr/bin/env python3
"""用 OpenAI 兼容端点做说话人归属"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import tempfile
import time
from pathlib import Path
from urllib import error, parse, request

sys.path.insert(0, str(Path(__file__).parent))


class NoRedirect(request.HTTPRedirectHandler):
    """OpenAI 兼容端点不跟随重定向，防止凭据被带往非预期主机。"""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


from mimo_tts import load_env, record_model_io, use_text_profile  # noqa: E402
from tts_eval import (  # noqa: E402
    SCHEMA,
    TONES,
    PRONOUNS,
    Character,
    alias_map,
    build_messages,
    character_voice_text,
    clean_performance_hints,
    collect_segments,
    drop_pronoun_characters,
    ensure_speakers_in_roster,
    load_chapters,
    make_windows,
    merge_characters,
    merge_suffix_names,
    normalize_role,
    parse_content,
    previous_chapter_tail,
    prune_aliases,
    stable_role_id,
    write_report,
    validate_endpoint as validate_network_endpoint,
)

OUTPUT_CONTRACT = """输出 JSON，结构如下：
{"characters":[{"name":"正式名","aliases":["别名"],"gender":"男/女/未知","age":"少年/青年/中年/老年/未知","personality":"性格"}],
 "segments":[{"i":0,"kind":"对话/心理/叙述","speaker":"说话人","tone":"语气","style":""}]}
每个段落编号在 segments 里恰好出现一次，编号照抄输入。style 可选，普通段落留空；只有台词的表演方式需要额外说明时才填一句很短的标签或描述，例如：喊叫、耳语、停顿、语速加快。只写声音的表演方式，不要写媒介、动作或场景。"""

DEFAULT_RESPONSE_CACHE = Path(
    os.environ.get("TTS_TEXT_CACHE_DIR", str(Path(__file__).parent / ".cache" / "text"))
)


def request_cache_key(
    base_url: str,
    model: str,
    messages: list[dict],
    max_tokens: int,
    schema: dict | None,
    temperature: float,
) -> str:
    material = {
        "version": 1,
        "base_url": base_url.rstrip("/"),
        "model": model,
        "messages": messages,
        "max_tokens": max_tokens,
        "schema": schema or SCHEMA,
        "temperature": temperature,
    }
    raw = json.dumps(material, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


def read_cached_response(path: Path) -> dict | None:
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    response = payload.get("response")
    if payload.get("version") != 1 or not isinstance(response, dict):
        return None
    if not str(response.get("content") or "").strip():
        return None
    return response


def write_cached_response(path: Path, response: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix="request-", suffix=".json", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump({"version": 1, "response": response}, handle, ensure_ascii=False)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def openai_chat(
    base_url: str,
    api_key: str,
    model: str,
    messages: list[dict],
    max_tokens: int,
    timeout: int,
    schema: dict | None = None,
    temperature: float = 0,
    allow_private: bool = False,
    response_cache: str = "readwrite",
    cache_dir: Path = DEFAULT_RESPONSE_CACHE,
) -> dict:
    parts = parse.urlsplit(base_url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise SystemExit("文本模型端点必须是 http/https 且带主机名")
    if parts.scheme != "https" and not allow_private:
        raise SystemExit("HTTP 端点只允许在显式指定 --allow-private 后使用")
    if parts.query or parts.fragment:
        raise SystemExit("文本模型端点不要带查询串或片段")
    validate_network_endpoint(f"{parts.scheme}://{parts.netloc}", allow_private)
    if parts.path.rstrip("/") not in ("/v1", "/api/v3", "/api/plan/v3"):
        raise SystemExit("文本模型路径应为 /v1、/api/v3 或 /api/plan/v3")
    url = base_url.rstrip("/") + "/chat/completions"
    if response_cache not in ("readwrite", "refresh", "off"):
        raise ValueError("response_cache 应为 readwrite、refresh 或 off")
    cache_key = request_cache_key(base_url, model, messages, max_tokens, schema, temperature)
    cache_path = cache_dir / f"{cache_key}.json"
    if response_cache == "readwrite":
        read_started = time.perf_counter()
        cached = read_cached_response(cache_path)
        if cached is not None:
            return {
                **cached,
                "elapsed": time.perf_counter() - read_started,
                "network_elapsed": cached.get("elapsed"),
                "response_cache_hit": True,
                "response_cache_key": cache_key,
            }
    modes = [
        (
            "json_schema",
            {
                "type": "json_schema",
                "json_schema": {"name": "structured_output", "schema": schema or SCHEMA, "strict": False},
            },
        ),
        ("json_object", {"type": "json_object"}),
        ("prompt", None),
    ]
    opener = request.build_opener(NoRedirect)
    last_error = ""
    for mode_name, response_format in modes:
        body = {
            "model": model,
            "messages": messages,
            "temperature": temperature,
            "max_tokens": max_tokens,
        }
        if response_format is not None:
            body["response_format"] = response_format
        payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
        for attempt in range(1, 3):
            started = time.perf_counter()
            try:
                req = request.Request(
                    url,
                    data=payload,
                    headers={
                        "Content-Type": "application/json; charset=utf-8",
                        "Authorization": f"Bearer {api_key}",
                    },
                    method="POST",
                )
                with opener.open(req, timeout=timeout) as resp:
                    raw = resp.read()
                record_model_io("text", model, body, response=raw.decode("utf-8", "replace"), endpoint=url)
                elapsed = time.perf_counter() - started
                data = json.loads(raw.decode("utf-8"))
                content = data.get("choices", [{}])[0].get("message", {}).get("content", "")
                usage = data.get("usage", {}) or {}
                result = {
                    "content": content,
                    "elapsed": elapsed,
                    "prompt_tokens": usage.get("prompt_tokens"),
                    "completion_tokens": usage.get("completion_tokens"),
                    "reasoning_tokens": (usage.get("completion_tokens_details") or {}).get("reasoning_tokens"),
                    "cached_tokens": (usage.get("prompt_tokens_details") or {}).get("cached_tokens"),
                    "mode": mode_name,
                    "response_cache_hit": False,
                    "response_cache_key": cache_key,
                }
                if response_cache != "off" and content.strip():
                    try:
                        write_cached_response(cache_path, result)
                    except OSError as exc:
                        print(f"写入本地响应缓存失败：{exc}", file=sys.stderr)
                return result
            except error.HTTPError as exc:
                detail = exc.read().decode("utf-8", "replace")
                record_model_io("text", model, body, response=detail, error_text=f"HTTP {exc.code}", endpoint=url)
                last_error = f"{mode_name} HTTP {exc.code}: {detail[:300]}"
                if exc.code in (401, 403):
                    raise RuntimeError(last_error) from exc
                if exc.code == 400 and any(
                    key in detail.lower()
                    for key in ("response_format", "json_schema", "structured", "schema")
                ):
                    break
                if attempt < 2:
                    time.sleep(2 ** attempt)
            except (error.URLError, TimeoutError, json.JSONDecodeError) as exc:
                record_model_io("text", model, body, error_text=f"{type(exc).__name__}: {exc}", endpoint=url)
                last_error = f"{mode_name} {type(exc).__name__}: {exc}"
                if attempt < 2:
                    time.sleep(2 ** attempt)
    raise RuntimeError(last_error or "请求失败")


def analyze_chapter(
    base_url: str,
    api_key: str,
    model: str,
    chapter,
    roster: dict[str, Character],
    args: argparse.Namespace,
    previous_tail: str = "",
) -> dict:
    def ensure_roster_ids() -> None:
        for character in roster.values():
            if not character.id:
                character.id = stable_role_id(args.book_name, character.name)

    ensure_roster_ids()
    for name, description in getattr(args, "voice_map", {}).items():
        if name not in roster:
            roster[name] = Character(name=name, voice=description)
        elif not roster[name].voice:
            roster[name].voice = description
    windows = make_windows(chapter.paragraphs, args.max_paragraphs, args.window_chars)

    def context_before(indices: list[int]) -> str:
        limit = max(0, args.context_chars)
        if limit == 0:
            return ""
        if indices and indices[0] > 0:
            text = "\n".join(chapter.paragraphs[: indices[0]])
            return text[-limit:]
        return previous_tail[-limit:]

    all_segments: dict[int, dict] = {}
    calls: list[dict] = []
    missing_total: list[int] = []
    duplicates_total: list[int] = []

    for window_no, indices in enumerate(windows, 1):
        context_tail = context_before(indices)
        following = [
            (position, chapter.paragraphs[position])
            for position in range(
                indices[-1] + 1,
                min(len(chapter.paragraphs), indices[-1] + 1 + max(0, args.lookahead_paragraphs)),
            )
        ]
        messages = build_messages(
            roster, chapter.paragraphs, indices, args.pov, context_tail, following
        )
        messages[0]["content"] = messages[0]["content"] + "\n\n" + OUTPUT_CONTRACT
        response = openai_chat(
            base_url, api_key, model, messages, args.max_tokens, args.timeout,
            allow_private=args.allow_private,
            response_cache=args.response_cache,
        )
        try:
            payload = parse_content(response["content"])
        except json.JSONDecodeError as exc:
            print(f"  窗口 {window_no} JSON 解析失败: {exc}", file=sys.stderr)
            payload = {"characters": [], "segments": []}
        merge_characters(roster, payload.get("characters", []))
        for name, character in roster.items():
            if not character.voice:
                character.voice = args.voice_map.get(name, "")
        merge_suffix_names(roster)
        drop_pronoun_characters(roster)
        prune_aliases(roster)
        names = alias_map(roster)
        segments, missing, duplicates = collect_segments(
            payload, set(indices), names, roster, args.pov, chapter.paragraphs
        )
        ensure_speakers_in_roster(roster, segments)
        ensure_roster_ids()
        for name, character in roster.items():
            if not character.voice:
                character.voice = args.voice_map.get(name, "")
        all_segments.update(segments)
        missing_total.extend(missing)
        duplicates_total.extend(duplicates)
        calls.append(
            {
                "window": window_no,
                "paragraphs": len(indices),
                "elapsed_s": round(response["elapsed"], 1),
                "prompt_eval_count": response.get("prompt_tokens"),
                "eval_count": response.get("completion_tokens"),
                "reasoning_tokens": response.get("reasoning_tokens"),
                "cached_tokens": response.get("cached_tokens"),
                "response_cache_hit": response.get("response_cache_hit", False),
                "context_chars": len(context_tail),
                "lookahead_paragraphs": len(following),
                "missing": len(missing),
                "duplicates": len(duplicates),
                "raw": response["content"],
                "response_mode": response.get("mode"),
            }
        )
        cache_note = "，本地响应缓存命中" if response.get("response_cache_hit") else ""
        if response.get("cached_tokens"):
            cache_note += f"，前缀缓存 {response['cached_tokens']} token"
        print(
            f"  窗口 {window_no}/{len(windows)}：{len(indices)} 段，"
            f"{response['elapsed']:.1f}s，缺 {len(missing)}，重 {len(duplicates)}{cache_note}"
        )

    if missing_total:
        retry = sorted(set(missing_total))
        print(f"  补写 {len(retry)} 个缺失段落")
        messages = build_messages(roster, chapter.paragraphs, retry, args.pov, context_before(retry))
        messages[0]["content"] = messages[0]["content"] + "\n\n" + OUTPUT_CONTRACT
        response = openai_chat(
            base_url, api_key, model, messages, args.max_tokens, args.timeout,
            allow_private=args.allow_private,
            response_cache=args.response_cache,
        )
        try:
            payload = parse_content(response["content"])
        except json.JSONDecodeError:
            payload = {"characters": [], "segments": []}
        merge_characters(roster, payload.get("characters", []))
        for name, character in roster.items():
            if not character.voice:
                character.voice = args.voice_map.get(name, "")
        merge_suffix_names(roster)
        drop_pronoun_characters(roster)
        prune_aliases(roster)
        names = alias_map(roster)
        segments, still_missing, duplicates = collect_segments(
            payload, set(retry), names, roster, args.pov, chapter.paragraphs
        )
        ensure_speakers_in_roster(roster, segments)
        ensure_roster_ids()
        for name, character in roster.items():
            if not character.voice:
                character.voice = args.voice_map.get(name, "")
        all_segments.update(segments)
        missing_total = still_missing
        duplicates_total.extend(duplicates)
        calls.append(
            {
                "window": "repair",
                "paragraphs": len(retry),
                "elapsed_s": round(response["elapsed"], 1),
                "prompt_eval_count": response.get("prompt_tokens"),
                "eval_count": response.get("completion_tokens"),
                "reasoning_tokens": response.get("reasoning_tokens"),
                "cached_tokens": response.get("cached_tokens"),
                "response_cache_hit": response.get("response_cache_hit", False),
                "missing": len(still_missing),
                "duplicates": len(duplicates),
                "raw": response["content"],
                "response_mode": response.get("mode"),
            }
        )

    ensure_roster_ids()
    names = alias_map(roster)
    final_segments: list[dict] = []
    for index in sorted(all_segments):
        segment = {"i": index, **all_segments[index]}
        speaker = segment["speaker"]
        if speaker in ("旁白", "系统"):
            segment["speakerId"] = stable_role_id(args.book_name, speaker)
        else:
            canonical = names.get(speaker, speaker)
            segment["speakerId"] = roster[canonical].id if canonical in roster else stable_role_id(args.book_name, speaker)
        final_segments.append(segment)
    invalid = [
        item["i"] for item in final_segments
        if item.get("kind") not in ("对话", "心理", "叙述")
        or item.get("tone") not in TONES
        # 旁白/系统是合法说话人；PRONOUNS 含「旁白」是给 book_cast 候选
        # 过滤防误抓用的，不是说话人黑名单——模型把叙述段标给旁白是常态
        or (item.get("speaker") in PRONOUNS and item.get("speaker") not in ("旁白", "系统"))
        or not item.get("speakerId")
    ]
    gate_issues = []
    if missing_total:
        gate_issues.append({"type": "missing", "indices": sorted(missing_total)})
    if duplicates_total:
        gate_issues.append({"type": "duplicates", "indices": sorted(set(duplicates_total))})
    if invalid:
        gate_issues.append({"type": "invalidSegments", "indices": invalid})
    return {
        "chapter": chapter.number,
        "title": chapter.title,
        "paragraphs": len(chapter.paragraphs),
        "covered": len(all_segments),
        "missing": sorted(missing_total),
        "duplicates": sorted(set(duplicates_total)),
        "segments": final_segments,
        "gate": {"status": "failed" if gate_issues else "passed", "issues": gate_issues},
        "calls": calls,
        "model": model,
        "context_chars": args.context_chars,
        "lookahead_paragraphs": args.lookahead_paragraphs,
        "roster": [
            {
                "id": item.id,
                "name": item.name,
                "aliases": item.aliases,
                "gender": item.gender,
                "age": item.age,
                "personality": item.personality,
                "voice": item.voice,
                "descriptionVersion": item.description_version,
                "evidenceConfidence": item.evidence_confidence,
                "performanceHints": item.performance_hints,
            }
            for item in roster.values()
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="OpenAI 兼容端点的说话人归属")
    parser.add_argument("--book", required=True)
    parser.add_argument("--chapters", required=True)
    parser.add_argument("--model", default="")
    parser.add_argument("--env", default=str(Path(__file__).parent / ".env"))
    parser.add_argument("--base-url")
    parser.add_argument("--allow-private", action="store_true", help="允许访问 HTTP/私网 文本模型网关")
    parser.add_argument("--out", required=True)
    parser.add_argument("--pov", default="")
    parser.add_argument("--voice-descriptions", help="角色表 JSON：读取角色元数据、别名与音色描述")
    parser.add_argument("--max-paragraphs", type=int, default=80)
    parser.add_argument("--window-chars", type=int, default=4000)
    parser.add_argument("--context-chars", type=int, default=1500, help="每个窗口携带的前文字数")
    parser.add_argument("--lookahead-paragraphs", type=int, default=2, help="窗口末尾额外可见、但不输出的后文段数")
    parser.add_argument("--response-cache", choices=["readwrite", "refresh", "off"], default="readwrite", help="本地 文本模型成功响应缓存")
    parser.add_argument("--max-tokens", type=int, default=8192)
    parser.add_argument("--timeout", type=int, default=300)
    args = parser.parse_args()
    if not args.model.strip():
        print("--model 必须显式配置", file=sys.stderr)
        return 2
    args.book_name = Path(args.book).stem
    args.voice_map = {}
    args.cast_characters: list[dict] = []
    if args.voice_descriptions:
        data = json.loads(Path(args.voice_descriptions).read_text(encoding="utf-8"))
        if data.get("missing") or data.get("gate", {}).get("status") == "failed":
            print(f"角色表门禁失败：missing={data.get('missing')} gate={data.get('gate')}", file=sys.stderr)
            return 1
        if isinstance(data.get("descriptions"), dict):
            args.cast_characters = [
                normalize_role({"name": str(key), "description": str(value)}, args.book_name)
                for key, value in data["descriptions"].items()
                if str(key).strip()
            ]
        elif isinstance(data.get("characters"), list):
            args.cast_characters = [
                normalize_role(item, args.book_name)
                for item in data["characters"]
                if isinstance(item, dict) and item.get("name")
            ]
        args.voice_map = {
            str(item.get("name")): character_voice_text(item)
            for item in args.cast_characters
        }

    env = use_text_profile(load_env(Path(args.env)), "simple")
    api_key = env.get("TTS_TEXT_ACTIVE_API_KEY", "").strip()
    base_url = (args.base_url or env.get("TTS_TEXT_ACTIVE_BASE_URL", "")).strip()
    if not api_key or not base_url:
        print("TTS_TEXT_ACTIVE_API_KEY 或 TTS_TEXT_ACTIVE_BASE_URL 为空", file=sys.stderr)
        return 2

    chapters = load_chapters(Path(args.book))
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    results = []
    roster: dict[str, Character] = {}
    for item in args.cast_characters:
        name = str(item.get("name") or "").strip()
        if not name:
            continue
        roster[name] = Character(
            name=name,
            aliases=[str(alias) for alias in item.get("aliases") or [] if str(alias).strip()],
            gender=str(item.get("gender") or "未知"),
            age=str(item.get("age") or "未知"),
            personality=str(item.get("personality") or ""),
            voice=character_voice_text(item),
            id=str(item.get("id") or stable_role_id(args.book_name, name)),
            description_version=str(item.get("descriptionVersion") or ""),
            evidence_confidence=str(item.get("evidenceConfidence") or "low"),
            performance_hints=clean_performance_hints(item.get("performanceHints")),
        )
    if args.pov and args.pov not in roster:
        roster[args.pov] = Character(name=args.pov)
    for number in [int(item) for item in args.chapters.split(",") if item.strip()]:
        chapter = chapters.get(number)
        if chapter is None:
            print(f"书里没有第 {number} 章", file=sys.stderr)
            return 2
        print(f"第{number}章 {chapter.title}（{len(chapter.paragraphs)} 段） model={args.model}")
        result = analyze_chapter(
            base_url, api_key, args.model, chapter, roster, args, previous_chapter_tail(chapters, number)
        )
        results.append(result)
        (out_dir / f"chapter_{number:03d}.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8"
        )
    report = write_report(out_dir, Path(args.book).stem, results, chapters, roster)
    total = sum(result["paragraphs"] for result in results)
    covered = sum(result["covered"] for result in results)
    print(f"完成：{covered}/{total} 段，报告 {report}")
    gate_passed = all(result.get("gate", {}).get("status") == "passed" for result in results)
    return 0 if covered == total and gate_passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
