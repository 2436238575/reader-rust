#!/usr/bin/env python3
"""离线验证：用本地 Ollama 分析中文小说段落的说话人与语气。

只依赖标准库。书文件按参数传入，脚本不读同目录下的任何数据文件。

出站请求只允许 http/https，并且会解析主机、检查全部解析结果：
环回、链路本地、组播、保留地址一律拒绝；私网地址需要显式加
--allow-private。重定向不跟随。
"""

from __future__ import annotations

import argparse
import hashlib
import ipaddress
import json
import re
import socket
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from urllib import error, parse, request

CHAPTER_RE = re.compile(r"^第([0-9一二三四五六七八九十百千零两]+)章[ \t\u3000]*(.*)$")
SECTION_RE = re.compile(r"^(序章|序|终章|尾声|后记|前言|幕间|附录|Appendix)([ \t\u3000].*)?$", re.I)
AD_RE = re.compile(r"(biquge|www\.|https?://|本章未完|请收藏|加入书签|手机版|最新章节)", re.I)
HTML_ONLY_RE = re.compile(r"^\s*(<[^>]+>\s*)+$")
QUOTE_RE = re.compile(r"[“”「」『』]")

CHINESE_DIGITS = {"零": 0, "一": 1, "二": 2, "两": 2, "三": 3, "四": 4, "五": 5, "六": 6, "七": 7, "八": 8, "九": 9}
CHINESE_UNITS = {"十": 10, "百": 100, "千": 1000}


def chapter_number(raw: str) -> int | None:
    if raw.isdigit():
        return int(raw)
    total = 0
    current = 0
    for char in raw:
        if char in CHINESE_DIGITS:
            current = CHINESE_DIGITS[char]
        elif char in CHINESE_UNITS:
            total += (current or 1) * CHINESE_UNITS[char]
            current = 0
        else:
            return None
    return total + current

TONES = ["平静", "温柔", "愤怒", "悲伤", "紧张", "兴奋", "严肃", "调侃", "恐惧", "无奈", "冷漠"]

SYSTEM_PROMPT = """你是中文小说的朗读排版助手。为每个段落标注类型、说话人与语气，用于多音色朗读。

第一步：判断段落类型 kind。
- 对话：有引号（“”、『』或「」）的台词；或者没有引号、但明显是人物说出口的话。
- 心理：人物的心声、自语、回忆、内心判断，能看出是谁的心理活动。
- 叙述：动作、外貌、场景、他人反应、旁白评论。有视角人物时，第一人称叙述写视角人物；其余叙述写「旁白」，tone 写「平静」。

第二步：定说话人与语气。
1. 对话段写说话人。同一段既有旁白又有引号时，以引号内的话为准；引号前有提示语（说、道、问、喊、笑道）时，提示语里的名字优先。
   引号里只有拟声词、语气词或单个标点时（例如“唔——！”“滴答滴答......”“？”），可以按叙述处理；引号里有完整句子时，一律算对话。
   没有引号、也没有实际台词、只有「说道」「问道」这类提示语的句子，按叙述处理。
   上一段是对话、这一段只有引号而没有提示语时，默认沿用上一段的说话人，除非上下文明确换人。
2. 心理段写该人物；拿不准是谁的心理，就改成叙述。
3. 只在台词里被提到、没有实际出场的角色，不算说话人，也不要写进 characters。
4. 代词（他、她）按上下文最近的合理对象解析；拿不准就按叙述处理。
5. 系统提示、短信、字幕：能看出谁发出就写谁，否则写「旁白」；系统本身弹出的提示写「系统」。
6. 每个编号必须输出且只输出一条记录，编号原样照抄。不得合并段落、遗漏段落或编造编号。一段只能有一个 speaker。
7. 同一角色只用同一个正式名。aliases 只写同一人的别称，判断方法是把这个称呼替换成正式名后句子仍然通顺；拿不准就不写。不要把其他角色的名字写进 aliases。
8. characters 列出本章实际出场、有台词或动作的角色。新角色补全性别、年龄段、性格；本章确实没有角色时才为空。
9. tone：叙述固定「平静」；对话与心理按情绪从这些词里选一个：%s。
10. style 可选。只有台词的表演方式需要额外说明时才填一句很短的标签或描述，例如：喊叫、耳语、轻声、哽咽、颤抖、语速加快、语速放慢、停顿、笑、叹气；也可以用更贴切的短标签。普通叙述和普通对话留空，一章通常只有少数几段需要。只写声音的表演方式，不要写媒介、动作或场景。
11. 只输出 JSON，用紧凑格式，不要缩进、不要解释、不要 Markdown 代码块。

【示例】
[0] 张三见李四没有反应，他站起身走到窗边。
[1] 张三心中冷笑，这样也好。
[2] 张三叹了口气，“随你吧。”
[3] 李四和王五已经在城外等着了。
正确标注：第 0 段 kind 叙述、speaker 旁白；第 1 段 kind 心理、speaker 张三；第 2 段 kind 对话、speaker 张三；第 3 段 kind 叙述、speaker 旁白。第 3 段里的李四、王五只是被提到，不算说话人，也不要写进 characters。""" % "、".join(TONES)

SCHEMA = {
    "type": "object",
    "properties": {
        "characters": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "aliases": {"type": "array", "items": {"type": "string"}},
                    "gender": {"type": "string", "enum": ["男", "女", "未知"]},
                    "age": {"type": "string", "enum": ["少年", "青年", "中年", "老年", "未知"]},
                    "personality": {"type": "string"},
                },
                "required": ["name", "aliases", "gender", "age", "personality"],
            },
        },
        "segments": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "i": {"type": "integer"},
                    "kind": {"type": "string", "enum": ["对话", "心理", "叙述"]},
                    "speaker": {"type": "string"},
                    "tone": {"type": "string", "enum": TONES},
                    "style": {"type": "string"},
                },
                "required": ["i", "kind", "speaker", "tone"],
            },
        },
    },
    "required": ["characters", "segments"],
}


class NoRedirect(request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def validate_endpoint(raw: str, allow_private: bool) -> str:
    """校验 Ollama 地址，返回规范化后的 scheme://host:port。"""
    parts = parse.urlsplit(raw)
    if parts.scheme not in ("http", "https"):
        raise SystemExit(f"只允许 http/https：{raw}")
    if parts.username or parts.password:
        raise SystemExit("地址里不要带用户名或密码")
    if parts.path not in ("", "/") or parts.query or parts.fragment:
        raise SystemExit("地址只写到 scheme://host:port，不要带路径或查询串")
    host = parts.hostname
    if not host:
        raise SystemExit(f"地址缺少主机名：{raw}")
    port = parts.port or (443 if parts.scheme == "https" else 80)
    if host.lower() in {"localhost", "localhost.localdomain"}:
        raise SystemExit("拒绝 localhost")
    try:
        infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except socket.gaierror as exc:
        raise SystemExit(f"无法解析主机 {host}：{exc}") from exc
    for info in infos:
        address = info[4][0].split("%", 1)[0]
        try:
            ip = ipaddress.ip_address(address)
        except ValueError:
            raise SystemExit(f"解析结果不是合法 IP：{address}")
        if ip.is_loopback or ip.is_link_local or ip.is_multicast or ip.is_unspecified or ip.is_reserved:
            raise SystemExit(f"拒绝环回、链路本地、组播与保留地址：{address}")
        if not ip.is_global and not allow_private:
            raise SystemExit(f"{address} 不是公网地址；确需访问局域网请显式加 --allow-private")
    return f"{parts.scheme}://{parts.netloc}"


@dataclass
class Character:
    name: str
    aliases: list[str] = field(default_factory=list)
    gender: str = "未知"
    age: str = "未知"
    personality: str = ""
    voice: str = ""
    id: str = ""
    description_version: str = ""
    evidence_confidence: str = "low"
    performance_hints: list[str] = field(default_factory=list)

    def line(self) -> str:
        bits = [f"性别：{self.gender}", f"年龄段：{self.age}"]
        if self.aliases:
            bits.insert(0, "别名：" + "、".join(self.aliases))
        if self.personality:
            bits.append("性格：" + self.personality)
        if self.voice:
            bits.append("音色：" + self.voice[:140])
        return f"- {self.name}（" + "；".join(bits) + "）"


@dataclass
class Chapter:
    number: int
    title: str
    paragraphs: list[str] = field(default_factory=list)


def load_chapters(path: Path) -> dict[int, Chapter]:
    text = path.read_text(encoding="utf-8-sig")
    lines = text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    chapters: dict[int, Chapter] = {}
    current: Chapter | None = None
    section_counter = 9000
    for raw in lines:
        # 章节标题顶格，正文段落有缩进；靠这一点避开正文里以「第N章」开头的句子
        if raw and not raw[0].isspace() and raw[0] != "\u3000":
            # 序章/终章/后记这类无编号标题单独成章：序章记 0，其余从 9001 起
            if SECTION_RE.match(raw):
                title = raw.strip()
                if title.startswith(("序章", "序")):
                    number = 0
                else:
                    section_counter += 1
                    number = section_counter
                if number not in chapters:
                    current = Chapter(number=number, title=title)
                    chapters[number] = current
                continue
            m = CHAPTER_RE.match(raw)
            if m and len(m.group(2)) <= 40:
                number = chapter_number(m.group(1))
                if number is not None and number not in chapters:
                    current = Chapter(number=number, title=m.group(2).strip())
                    chapters[number] = current
                continue
        if current is None:
            continue
        para = raw.strip().strip("\u3000").strip()
        if not para or AD_RE.search(para) or HTML_ONLY_RE.match(para):
            continue
        current.paragraphs.append(para)
    return chapters


def previous_chapter_tail(chapters: dict[int, Chapter], number: int, max_chars: int = 1500) -> str:
    """上一章的结尾，按最近的可用章号取，避免缺章时拿不到上下文。"""
    previous = [n for n in chapters if n < number]
    if not previous:
        return ""
    text = "\n".join(chapters[max(previous)].paragraphs)
    return text[-max_chars:]


def make_windows(paragraphs: list[str], max_paragraphs: int, max_chars: int) -> list[list[int]]:
    windows: list[list[int]] = []
    current: list[int] = []
    chars = 0
    for index, text in enumerate(paragraphs):
        if current and (len(current) >= max_paragraphs or chars + len(text) > max_chars):
            windows.append(current)
            current = []
            chars = 0
        current.append(index)
        chars += len(text) + 1
    if current:
        windows.append(current)
    return windows


def build_messages(
    roster: dict[str, Character],
    paragraphs: list[str],
    indices: list[int],
    pov: str = "",
    previous_tail: str = "",
    following: list[tuple[int, str]] | None = None,
) -> list[dict]:
    roster_lines = [c.line() for c in roster.values()]
    user = ["【已有角色】", *(roster_lines or ["（无）"])]
    if pov:
        user += [
            "",
            "【视角人物】",
            f"{pov}。第一人称「我」指这个角色；第一人称的叙述与心理都写这个名字，第三人称叙述写旁白。",
        ]
    if previous_tail:
        user += [
            "",
            "【前情上下文（只用于代词、连续场景与跨章称呼；不要把这些段落当成当前待标注段落，也不要为它们输出记录）】",
            previous_tail,
        ]
    user += ["", "【本章段落】"]
    for index in indices:
        user.append(f"[{index}] {paragraphs[index]}")
    if following:
        user += [
            "",
            "【后文（只用于判断本窗口末尾的语气与说话人；不要为这些段落输出记录）】",
        ]
        for index, text in following:
            user.append(f"[{index}] {text}")
    return [
        {"role": "system", "content": SYSTEM_PROMPT},
        {"role": "user", "content": "\n".join(user)},
    ]


def ollama_chat(
    base_url: str,
    model: str,
    messages: list[dict],
    num_ctx: int,
    timeout: int,
    num_predict: int = 4096,
    think: str = "auto",
) -> dict:
    body = {
        "model": model,
        "messages": messages,
        "stream": False,
        "format": SCHEMA,
        "keep_alive": "30m",
        "options": {
            "temperature": 0,
            "top_p": 0.9,
            "num_ctx": num_ctx,
            "num_predict": num_predict,
        },
    }
    if think == "on":
        body["think"] = True
    elif think == "off":
        body["think"] = False
    elif model.startswith("qwen3") and "instruct-2507" not in model and "thinking" not in model:
        # Qwen3 混合思考模型默认会先输出思考过程；只要最终标注时关掉。
        body["think"] = False
    payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
    req = request.Request(
        base_url + "/api/chat",
        data=payload,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    opener = request.build_opener(NoRedirect)
    from mimo_tts import record_model_io
    try:
        with opener.open(req, timeout=timeout) as resp:
            raw = resp.read()
        record_model_io("ollama", model, body, response=raw.decode("utf-8", "replace"), endpoint=base_url + "/api/chat")
        data = json.loads(raw.decode("utf-8"))
    except error.HTTPError as exc:
        detail = exc.read().decode("utf-8", "replace")
        record_model_io("ollama", model, body, response=detail, error_text=f"HTTP {exc.code}", endpoint=base_url + "/api/chat")
        raise RuntimeError(f"Ollama 返回 {exc.code}: {detail[:800]}") from exc
    if "error" in data:
        raise RuntimeError(f"Ollama 错误: {data['error']}")
    return data


def parse_content(content: str) -> dict:
    text = content.strip()
    if text.startswith("```"):
        text = re.sub(r"^```[a-zA-Z]*\s*", "", text)
        text = re.sub(r"\s*```$", "", text)
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        start = min((p for p in (text.find("{"), text.find("[")) if p >= 0), default=-1)
        end = max(text.rfind("}"), text.rfind("]"))
        if start >= 0 and end > start:
            return json.loads(text[start : end + 1])
        raise


def normalize_name(name: str) -> str:
    return re.sub(r"[\s\"'“”‘’「」『』：:，,。.]+", "", name or "")


def clean_performance_hints(value) -> list[str]:
    if isinstance(value, str):
        value = [value]
    if not isinstance(value, list):
        return []
    hints: list[str] = []
    for item in value:
        text = str(item or "").strip()
        if not text or len(text) > 60 or "\n" in text or text in hints:
            continue
        hints.append(text)
        if len(hints) == 3:
            break
    return hints


def stable_role_id(book_name: str, name: str) -> str:
    if name == "旁白":
        return "narrator"
    if name == "系统":
        return "system"
    material = book_name.strip() + "\0" + normalize_name(name)
    return "role_" + hashlib.sha256(material.encode("utf-8")).hexdigest()[:16]


def base_voice_description(item: dict) -> str:
    return str(item.get("voiceDescription") or item.get("description") or "").strip()


def role_description_version(item: dict) -> str:
    material = {
        "voiceDescription": base_voice_description(item),
        "performanceHints": clean_performance_hints(item.get("performanceHints")),
    }
    raw = json.dumps(material, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return "voice_" + hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]


def character_voice_text(item: dict, include_hints: bool = True) -> str:
    description = base_voice_description(item)
    hints = clean_performance_hints(item.get("performanceHints"))
    if include_hints and hints:
        description += "\n\n角色稳定说话习惯：" + "；".join(hints)
    return description.strip()


def normalize_role(item: dict, book_name: str) -> dict:
    result = dict(item)
    name = str(result.get("name") or "").strip()
    result["name"] = name
    result["id"] = str(result.get("id") or stable_role_id(book_name, name))
    result["voiceDescription"] = base_voice_description(result)
    result["performanceHints"] = clean_performance_hints(result.get("performanceHints"))
    confidence = str(result.get("evidenceConfidence") or "").strip().lower()
    if confidence not in ("high", "medium", "low"):
        confidence = "medium" if result.get("sources") else "low"
    result["evidenceConfidence"] = confidence
    result["descriptionVersion"] = role_description_version(result)
    result.pop("description", None)
    return result


def merge_characters(roster: dict[str, Character], payload: list[dict]) -> None:
    payload_names = {
        normalize_name(str(item.get("name", "")))
        for item in payload
        if normalize_name(str(item.get("name", "")))
    }
    all_names = set(roster) | payload_names
    for item in payload:
        name = normalize_name(str(item.get("name", "")))
        if not name or name == "旁白":
            continue
        aliases = [
            normalize_name(str(a))
            for a in item.get("aliases", [])
            if normalize_name(str(a)) and normalize_name(str(a)) not in all_names
        ]
        entry = roster.get(name)
        if entry is None:
            roster[name] = Character(
                name=name,
                aliases=aliases,
                gender=str(item.get("gender") or "未知"),
                age=str(item.get("age") or "未知"),
                personality=str(item.get("personality") or ""),
            )
        else:
            for alias in aliases:
                if alias != entry.name and alias not in entry.aliases:
                    entry.aliases.append(alias)
            if entry.gender == "未知" and item.get("gender"):
                entry.gender = str(item["gender"])
            if entry.age == "未知" and item.get("age"):
                entry.age = str(item["age"])
            if not entry.personality and item.get("personality"):
                entry.personality = str(item["personality"])


def prune_aliases(roster: dict[str, Character]) -> None:
    names = set(roster)
    for character in roster.values():
        character.aliases = [a for a in character.aliases if a not in names]


# 代词/非角色名统一词表：book_cast 的候选过滤、resolve_speaker 的归一与
# tts_spans 的说话人归一共用同一份（此前 book_cast 另有一份且口径不一致，
# 方言代词「咱/俺」与泛称「大家」按并集收进来，「旁白」防误抓成角色名；
# 「自己」与日系自称「吾辈」在轻小说排版的邻接段开头会高频出现，同样不当角色）
PRONOUNS = {
    "我", "我们", "咱们", "你", "你们", "他", "她", "它",
    "他们", "她们", "咱", "俺", "大家", "自己", "吾辈", "旁白",
}


def merge_suffix_names(roster: dict[str, Character]) -> None:
    """把简称并到唯一的长名里，例如 蕾雅→莲见蕾雅、安安→夏目安安。

    只在“更长的名字只有一个”时合并，避免把两个同姓角色并错。
    """
    for short in list(roster):
        if len(short) < 2:
            continue
        candidates = [
            name for name in roster if name != short and len(name) > len(short) and name.endswith(short)
        ]
        if len(candidates) != 1:
            continue
        target = roster[candidates[0]]
        if short not in target.aliases:
            target.aliases.append(short)
        for alias in roster[short].aliases:
            if alias != target.name and alias not in target.aliases:
                target.aliases.append(alias)
        del roster[short]


def drop_pronoun_characters(roster: dict[str, Character]) -> None:
    for name in list(roster):
        if name in PRONOUNS:
            del roster[name]


def resolve_speaker(raw_name: str, roster: dict[str, Character], names: dict[str, str], pov: str) -> str:
    if not raw_name:
        return "旁白"
    if raw_name in ("旁白", "系统"):
        return raw_name
    speaker = names.get(raw_name, raw_name)
    if speaker in PRONOUNS:
        if speaker == "我" and pov:
            return pov
        return "旁白"
    if speaker not in roster:
        candidates = [
            name for name in roster if len(name) > len(speaker) >= 2 and name.endswith(speaker)
        ]
        if len(candidates) == 1:
            return candidates[0]
    return speaker


def alias_map(roster: dict[str, Character]) -> dict[str, str]:
    mapping: dict[str, str] = {}
    for character in roster.values():
        mapping[character.name] = character.name
        for alias in character.aliases:
            mapping.setdefault(alias, character.name)
    # 传递解析：A -> B -> C 归到 C，遇到环就停在当前值
    resolved: dict[str, str] = {}
    for key in mapping:
        seen = {key}
        value = mapping[key]
        while value in mapping and mapping[value] != value and value not in seen:
            seen.add(value)
            value = mapping[value]
        resolved[key] = value
    return resolved


def ensure_speakers_in_roster(roster: dict[str, Character], segments: dict[int, dict]) -> None:
    """模型有时在 segments 里用了一个名字，却没写进 characters；按首次出现自动入表。"""
    for segment in segments.values():
        name = segment["speaker"]
        if name in ("旁白", "系统") or name in roster:
            continue
        roster[name] = Character(name=name)


def collect_segments(
    payload: dict,
    expected: set[int],
    names: dict[str, str],
    roster: dict[str, Character],
    pov: str,
    paragraphs: list[str],
) -> tuple[dict[int, dict], list[int], list[int]]:
    segments: dict[int, dict] = {}
    duplicates: list[int] = []
    for seg in payload.get("segments", []):
        try:
            index = int(seg.get("i"))
        except (TypeError, ValueError):
            continue
        if index not in expected:
            continue
        if index in segments:
            duplicates.append(index)
            continue
        raw_speaker = str(seg.get("speaker", ""))
        speaker = resolve_speaker(normalize_name(raw_speaker), roster, names, pov)
        kind = str(seg.get("kind") or "")
        # 一段只能有一个声音：多说话人字符串按旁白处理
        if any(mark in raw_speaker for mark in "、，,和与"):
            kind = "叙述"
        text = paragraphs[index]
        first_person = bool(pov) and "我" in text and not QUOTE_RE.search(text)
        if kind == "叙述":
            # 第一人称小说的叙述就是视角人物自己的声音，不换成旁白
            speaker = pov if first_person else "旁白"
            tone = "平静"
        elif first_person and kind == "对话":
            # 没引号的第一人称句子不是对话，改回叙述，但仍用视角人物的声音
            kind = "叙述"
            speaker = pov
            tone = "平静"
        else:
            tone = str(seg.get("tone") or "平静")
        style = str(seg.get("style") or "").strip()
        if len(style) > 16 or "\n" in style:
            style = ""
        segments[index] = {
            "speaker": speaker,
            "tone": tone,
            "kind": kind or "未标注",
            "style": style,
        }
    missing = [i for i in sorted(expected) if i not in segments]
    return segments, missing, duplicates


def analyze_chapter(
    base_url: str,
    model: str,
    chapter: Chapter,
    roster: dict[str, Character],
    args: argparse.Namespace,
    previous_tail: str = "",
) -> dict:
    for name, description in getattr(args, "voice_map", {}).items():
        if name not in roster:
            roster[name] = Character(name=name, voice=description)
        elif not roster[name].voice:
            roster[name].voice = description
    windows = make_windows(chapter.paragraphs, args.max_paragraphs, args.window_chars)
    all_segments: dict[int, dict] = {}
    calls: list[dict] = []
    missing_total: list[int] = []
    duplicates_total: list[int] = []

    for window_no, indices in enumerate(windows, 1):
        messages = build_messages(roster, chapter.paragraphs, indices, args.pov, previous_tail)
        started = time.time()
        response = ollama_chat(
            base_url, model, messages, args.num_ctx, args.timeout, args.num_predict, args.think
        )
        elapsed = time.time() - started
        content = response.get("message", {}).get("content", "")
        try:
            payload = parse_content(content)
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
        segments, missing, duplicates = collect_segments(payload, set(indices), names, roster, args.pov, chapter.paragraphs)
        ensure_speakers_in_roster(roster, segments)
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
                "elapsed_s": round(elapsed, 1),
                "prompt_eval_count": response.get("prompt_eval_count"),
                "eval_count": response.get("eval_count"),
                "eval_tokens_per_s": round(
                    response.get("eval_count", 0) / (response.get("eval_duration", 1) / 1e9), 1
                )
                if response.get("eval_duration")
                else None,
                "missing": len(missing),
                "duplicates": len(duplicates),
                "raw": content,
            }
        )
        print(
            f"  窗口 {window_no}/{len(windows)}：{len(indices)} 段，"
            f"{elapsed:.1f}s，缺 {len(missing)}，重 {len(duplicates)}"
        )

    # 差集补写：只把缺失段落再发一次
    if missing_total:
        retry = sorted(set(missing_total))
        print(f"  补写 {len(retry)} 个缺失段落")
        messages = build_messages(roster, chapter.paragraphs, retry, args.pov, previous_tail)
        response = ollama_chat(
            base_url, model, messages, args.num_ctx, args.timeout, args.num_predict, args.think
        )
        content = response.get("message", {}).get("content", "")
        try:
            payload = parse_content(content)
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
        segments, still_missing, duplicates = collect_segments(payload, set(retry), names, roster, args.pov, chapter.paragraphs)
        ensure_speakers_in_roster(roster, segments)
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
                "prompt_eval_count": response.get("prompt_eval_count"),
                "eval_count": response.get("eval_count"),
                "missing": len(still_missing),
                "duplicates": len(duplicates),
                "raw": content,
            }
        )

    return {
        "chapter": chapter.number,
        "title": chapter.title,
        "paragraphs": len(chapter.paragraphs),
        "covered": len(all_segments),
        "missing": sorted(missing_total),
        "duplicates": sorted(set(duplicates_total)),
        "segments": [{"i": i, **all_segments[i]} for i in sorted(all_segments)],
        "calls": calls,
    }


def write_report(out_dir: Path, book_name: str, results: list[dict], chapters: dict[int, Chapter], roster: dict[str, Character]) -> Path:
    lines = [f"# 说话人归属验证：{book_name}", ""]
    if results:
        lines.append(f"模型：`{results[0].get('model', '')}`")
    total_paras = sum(r["paragraphs"] for r in results)
    total_covered = sum(r["covered"] for r in results)
    lines.append(f"覆盖：{total_covered}/{total_paras} 段；角色 {len(roster)} 个")
    lines.append("")

    for result in results:
        chapter = chapters[result["chapter"]]
        lines.append(f"## 第{result['chapter']}章 {result['title']}")
        missing = "无" if not result["missing"] else "、".join(map(str, result["missing"]))
        lines.append(f"- 段落 {result['paragraphs']}，覆盖 {result['covered']}，缺失 {missing}")
        if result.get("gate"):
            lines.append(f"- 门禁：{result['gate'].get('status')}；问题：{result['gate'].get('issues') or '无'}")
        for call in result["calls"]:
            cache_notes = []
            if call.get("response_cache_hit"):
                cache_notes.append("本地响应缓存命中")
            if call.get("cached_tokens"):
                cache_notes.append(f"前缀缓存 {call['cached_tokens']} token")
            suffix = "，" + "，".join(cache_notes) if cache_notes else ""
            lines.append(
                f"- 窗口 {call['window']}：{call['paragraphs']} 段，"
                f"{call.get('elapsed_s', '?')}s，"
                f"输入 {call.get('prompt_eval_count')} / 输出 {call.get('eval_count')} tokens{suffix}"
            )
        lines.append("")
        lines.append("| # | 类型 | 说话人 | 语气 | 正文 |")
        lines.append("| --- | --- | --- | --- | --- |")
        for seg in result["segments"]:
            text = chapter.paragraphs[seg["i"]].replace("|", "\\|").replace("\n", " ")
            if len(text) > 60:
                text = text[:60] + "…"
            lines.append(
                f"| {seg['i']} | {seg.get('kind', '')} | {seg['speaker']} | {seg['tone']} | {text} |"
            )
        lines.append("")

    lines.append("## 角色表")
    lines.append("")
    lines.append("| 正式名 | 别名 | 性别 | 年龄段 | 性格 |")
    lines.append("| --- | --- | --- | --- | --- |")
    for character in roster.values():
        lines.append(
            f"| {character.name} | {'、'.join(character.aliases) or '-'} | "
            f"{character.gender} | {character.age} | {character.personality or '-'} |"
        )
    lines.append("")
    report_path = out_dir / "report.md"
    report_path.write_text("\n".join(lines), encoding="utf-8")
    return report_path


def main() -> int:
    parser = argparse.ArgumentParser(description="用本地 Ollama 验证中文小说说话人归属")
    parser.add_argument("--book", required=True, help="小说 txt 路径")
    parser.add_argument("--host", default="", help="Ollama 地址")
    parser.add_argument("--allow-private", action="store_true", help="允许访问局域网地址")
    parser.add_argument("--model", default="")
    parser.add_argument("--chapters", required=True, help="章号，逗号分隔")
    parser.add_argument("--num-ctx", type=int, default=16384)
    parser.add_argument("--num-predict", type=int, default=4096)
    parser.add_argument("--think", choices=["auto", "on", "off"], default="auto")
    parser.add_argument("--window-chars", type=int, default=4000)
    parser.add_argument("--max-paragraphs", type=int, default=80)
    parser.add_argument("--timeout", type=int, default=900)
    parser.add_argument("--out", default=str(Path(__file__).parent / "out"))
    parser.add_argument("--first-n", type=int, default=0, help="每章只取前 N 段，用于快速试验")
    parser.add_argument("--pov", default="", help="第一人称小说的视角人物名；「我」会解析到该角色")
    parser.add_argument("--voice-descriptions", help="JSON：角色 -> 音色描述，放进角色表提示词")
    parser.add_argument("--dry-run", action="store_true", help="只打印第一窗提示词")
    args = parser.parse_args()
    if not args.host.strip() or not args.model.strip():
        print("--host 与 --model 必须显式配置", file=sys.stderr)
        return 2
    args.voice_map = {}
    if args.voice_descriptions:
        data = json.loads(Path(args.voice_descriptions).read_text(encoding="utf-8"))
        args.voice_map = {
            str(key): str(value) for key, value in data.get("descriptions", {}).items()
        }

    base_url = validate_endpoint(args.host, args.allow_private)

    book_path = Path(args.book)
    if not book_path.is_file():
        print(f"找不到书文件：{book_path}", file=sys.stderr)
        return 2
    chapters = load_chapters(book_path)
    print(f"载入 {len(chapters)} 章，共 {sum(len(c.paragraphs) for c in chapters.values())} 段")

    wanted = [int(x) for x in args.chapters.split(",") if x.strip()]
    missing_chapters = [n for n in wanted if n not in chapters]
    if missing_chapters:
        print(f"章号不存在：{missing_chapters}", file=sys.stderr)
        return 2

    if args.dry_run:
        first = chapters[wanted[0]]
        indices = make_windows(first.paragraphs, args.max_paragraphs, args.window_chars)[0]
        print(json.dumps(build_messages({}, first.paragraphs, indices, args.pov, previous_chapter_tail(chapters, wanted[0])), ensure_ascii=False, indent=2)[:6000])
        return 0

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    roster: dict[str, Character] = {}
    if args.pov:
        roster[args.pov] = Character(name=args.pov)
    results: list[dict] = []
    for number in wanted:
        chapter = chapters[number]
        if args.first_n and len(chapter.paragraphs) > args.first_n:
            chapter = Chapter(
                number=chapter.number,
                title=chapter.title,
                paragraphs=chapter.paragraphs[: args.first_n],
            )
            chapters[number] = chapter
        print(f"第{number}章 {chapter.title}（{len(chapter.paragraphs)} 段，{sum(len(p) for p in chapter.paragraphs)} 字）")
        result = analyze_chapter(
            base_url, args.model, chapter, roster, args, previous_chapter_tail(chapters, number)
        )
        result["model"] = args.model
        result["roster"] = [
            {
                "name": c.name,
                "aliases": c.aliases,
                "gender": c.gender,
                "age": c.age,
                "personality": c.personality,
                "voice": c.voice,
            }
            for c in roster.values()
        ]
        results.append(result)
        (out_dir / f"chapter_{number:03d}.json").write_text(
            json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8"
        )

    report = write_report(out_dir, book_path.stem, results, chapters, roster)
    total = sum(r["paragraphs"] for r in results)
    covered = sum(r["covered"] for r in results)
    print(f"完成：{covered}/{total} 段，报告 {report}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
