from pathlib import Path

from tts_worker.mimo_tts import TtsClient, load_env, record_model_io, wav_info
from tts_worker.tts_eval import PRONOUNS, resolve_speaker
from tts_worker.worker import activate_text_model


def test_process_env_is_used_without_env_file(monkeypatch, tmp_path: Path):
    monkeypatch.setenv("TTS_TEXT_ACTIVE_BASE_URL", "https://text.example.test/v1")
    monkeypatch.setenv("TTS_TEXT_ACTIVE_API_KEY", "test-key")
    values = load_env(tmp_path / "missing.env")
    assert values["TTS_TEXT_ACTIVE_BASE_URL"] == "https://text.example.test/v1"
    assert values["TTS_TEXT_ACTIVE_API_KEY"] == "test-key"


def test_text_profiles_have_independent_endpoints_and_keys(monkeypatch):
    frame = {"config": {"textModels": {
        "simple": {"baseUrl": "https://simple.test/v1", "apiKey": "simple-key", "model": "simple-model"},
        "complex": {"baseUrl": "https://complex.test/v1", "apiKey": "complex-key", "model": "complex-model"},
    }}}
    import os
    assert activate_text_model(frame, "simple") == "simple-model"
    assert os.environ["TTS_TEXT_ACTIVE_BASE_URL"] == "https://simple.test/v1"
    assert os.environ["TTS_TEXT_ACTIVE_API_KEY"] == "simple-key"
    assert activate_text_model(frame, "complex") == "complex-model"
    assert os.environ["TTS_TEXT_ACTIVE_BASE_URL"] == "https://complex.test/v1"
    assert os.environ["TTS_TEXT_ACTIVE_API_KEY"] == "complex-key"


def test_rollout_is_off_by_default(monkeypatch, tmp_path: Path):
    monkeypatch.delenv("TTS_ROLLOUT_ENABLED", raising=False)
    monkeypatch.setenv("TTS_ROLLOUT_DIR", str(tmp_path))
    record_model_io("text", "m", {"messages": [{"role": "user", "content": "完整输入"}]}, response="完整输出")
    assert list(tmp_path.iterdir()) == []


def test_rollout_writes_complete_request_and_raw_response(monkeypatch, tmp_path: Path):
    monkeypatch.setenv("TTS_ROLLOUT_ENABLED", "true")
    monkeypatch.setenv("TTS_ROLLOUT_DIR", str(tmp_path))
    body = {"model": "m", "messages": [{"role": "assistant", "content": "完整输入" * 1000}]}
    raw = "{\"result\":\"" + ("完整输出" * 1000) + "\"}"
    record_model_io("text", "m", body, response=raw, endpoint="https://text.test/v1/chat/completions")
    files = list(tmp_path.glob("*.json"))
    assert len(files) == 1
    import json
    saved = json.loads(files[0].read_text(encoding="utf-8"))
    assert saved["request"] == body
    assert saved["response"] == raw
    assert saved["success"] is True
    assert "apiKey" not in saved["request"]


# ─── wav_info：标准库 wave 门禁与拼接阶段同口径 ───


def _pcm_wav(channels: int = 1, rate: int = 16000, width: int = 2, frames: int = 160) -> bytes:
    import io
    import wave

    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as handle:
        handle.setnchannels(channels)
        handle.setsampwidth(width)
        handle.setframerate(rate)
        handle.writeframes(b"\x00" * (frames * channels * width))
    return buffer.getvalue()


def _float32_wav() -> bytes:
    """手写 IEEE float（format tag 3）头：wave 门禁应拒绝。"""
    import struct

    data = b"\x00" * 8
    fmt = struct.pack("<HHIIHH", 3, 1, 16000, 64000, 4, 32)
    riff = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data
    return b"RIFF" + struct.pack("<I", len(riff)) + riff


def test_wav_info_accepts_pcm_and_reports_duration():
    info = wav_info(_pcm_wav(frames=320))
    assert info == {"channels": 1, "rate": 16000, "bits": 16, "duration": 0.02}


def test_wav_info_rejects_non_pcm_and_truncated():
    assert wav_info(_float32_wav()) is None
    assert wav_info(_pcm_wav()[:20]) is None
    assert wav_info(b"") is None
    assert wav_info(b"RIFF") is None


# ─── 引号配对原语：book_cast 与 tts_spans 共用一份栈式算法 ───


def test_quote_ranges_pairs_nested_and_unmatched():
    from tts_worker.tts_spans import quote_ranges

    assert quote_ranges("没有引号") == ([], True)
    assert quote_ranges("「外层『内层』收尾」后续") == ([(0, 10)], True)
    # 不匹配的闭引号按字面处理，栈不受影响
    assert quote_ranges("”先闭「后开」") == ([(3, 7)], True)
    # 未闭合：开区间到文本末，balanced=False
    spans, balanced = quote_ranges("前言「没闭合")
    assert spans == [(2, 6)] and balanced is False


def test_split_spans_degrades_unclosed_to_narration():
    from tts_worker.tts_spans import split_spans

    assert split_spans("「台词」叙述") == [("「台词」", True), ("叙述", False)]
    assert split_spans("嵌「外『深』」尾") == [("嵌", False), ("「外『深』」", True), ("尾", False)]
    assert split_spans("旁白「未闭合") == [("旁白「未闭合", False)]
    assert split_spans("  ") == []


def test_book_cast_quote_spans_shares_the_same_primitive():
    from tts_worker.book_cast import quote_spans

    assert quote_spans("「引号」外「另一段」") == [(0, 4), (5, 10)]


# ─── PRONOUNS：两份词表统一为 tts_eval 的并集口径 ───


def test_pronouns_table_is_unified():
    from tts_worker import book_cast, tts_eval

    # sidecar 模块同时存在包路径与 sys.path 顶层两份实例，比较内容而非身份：
    # book_cast 不再有本地副本，将来任何一侧分叉都会在这里失败
    assert book_cast.PRONOUNS == tts_eval.PRONOUNS == PRONOUNS
    # 并集口径：方言代词与泛称都按非角色处理，「旁白」防误抓
    for word in ("咱", "俺", "咱们", "大家", "旁白"):
        assert word in PRONOUNS
    assert resolve_speaker("咱", {}, {}, pov="") == "旁白"


# ─── TtsClient 合并后的公共传输层 ───


class _FakeResponse:
    def __init__(self, status_code: int, body: dict | str, headers: dict | None = None):
        import json as json_module

        self.status_code = status_code
        self.text = body if isinstance(body, str) else json_module.dumps(body, ensure_ascii=False)
        self.headers = headers or {}


class _FakeHttp:
    def __init__(self, responses: list[_FakeResponse]):
        self.responses = list(responses)
        self.calls: list[dict] = []

    def post(self, url, json=None):
        self.calls.append({"url": url, "json": json})
        return self.responses.pop(0)


def _client(fake: _FakeHttp) -> TtsClient:
    client = TtsClient(base_url="https://tts.example.test", api_key="k", model="m")
    client._http = fake
    return client


def _audio_payload(data: bytes) -> dict:
    import base64

    return {"choices": [{"message": {"audio": {"data": base64.b64encode(data).decode()}}}]}


def test_synthesize_decodes_audio_and_sets_headers():
    fake = _FakeHttp([_FakeResponse(200, _audio_payload(b"RIFFDATA"))])
    client = _client(fake)
    result = client.synthesize("台词", "冰糖", "低沉")
    assert result["audio"] == b"RIFFDATA"
    assert result["attempt"] == 1
    # 风格指令进 user 消息；认证头由共享 Client 持有，不在逐请求 body 里
    call = fake.calls[0]
    assert call["json"]["messages"][0]["role"] == "user"
    assert call["json"]["messages"][-1] == {"role": "assistant", "content": "台词"}


def test_synthesize_does_not_retry_credentials_errors():
    fake = _FakeHttp([_FakeResponse(401, {"error": "bad key"})])
    client = _client(fake)
    try:
        client.synthesize("台词", "冰糖")
        raise AssertionError("应当抛出合成失败")
    except RuntimeError as exc:
        assert "HTTP 401" in str(exc)
    assert len(fake.calls) == 1


def test_synthesize_retries_429_with_backoff_and_recovers(monkeypatch):
    sleeps: list[float] = []
    monkeypatch.setattr("time.sleep", lambda seconds: sleeps.append(seconds))
    fake = _FakeHttp([
        _FakeResponse(429, {"error": "rate"}, headers={"Retry-After": "3"}),
        _FakeResponse(200, _audio_payload(b"RIFFDATA")),
    ])
    client = _client(fake)
    result = client.synthesize("台词", "冰糖")
    assert result["attempt"] == 2
    # Retry-After 优先于默认退避
    assert sleeps == [3]


def test_synthesize_clone_uses_longer_429_backoff(monkeypatch):
    sleeps: list[float] = []
    monkeypatch.setattr("time.sleep", lambda seconds: sleeps.append(seconds))
    responses = [_FakeResponse(429, {"error": "rate"}) for _ in range(4)]
    responses.append(_FakeResponse(200, _audio_payload(b"RIFFDATA")))
    fake = _FakeHttp(responses)
    client = _client(fake)
    result = client.synthesize_clone("台词", "data:audio/wav;base64,QQ==")
    assert result["attempt"] == 5
    # clone 的 429 退避：5 * attempt
    assert sleeps[:4] == [5.0, 10.0, 15.0, 20.0]


def test_synthesize_design_requires_description():
    client = _client(_FakeHttp([]))
    try:
        client.synthesize_design("台词", "  ")
        raise AssertionError("应当拒绝空音色描述")
    except RuntimeError as exc:
        assert "voicedesign" in str(exc)


# ─── 角色候选发现：两种排版形态共用一套管线 ───


def _write_book(tmp_path: Path, text: str) -> Path:
    book = tmp_path / "book.txt"
    book.write_text(text, encoding="utf-8")
    return book


def test_adjacent_discovery_covers_light_novel_layout(tmp_path: Path):
    """轻小说排版：对白独立成段、名字在对白邻接段开头，没有中文姓氏也没有
    「名字+说道」结构——候选靠邻接段开头发现，三字名靠「下一字符全书恒定」
    延伸拼全，归属交给 attribute_book 的 last_speaker 机制。"""
    from tts_worker.book_cast import attribute_book, build_mention_dictionary, collect_name_counts
    from tts_worker.tts_eval import load_chapters

    text = "\n".join([
        "第1章 开始",
        "雪莉盯着面前的杯子，沉默不语。",
        "“真的要喝下去吗？”",
        "米莉亚托着腮想了想。",
        "“味道好极了哦。”",
        "米莉亚，声音压得很低。",
        "“骗人的吧！”",
        "米莉亚立刻反驳。",
        "“不骗你。”",
        "雪莉叹了口气。",
        "“我尝一口。”",
        "米莉亚托着腮想了想。",
        "“那就交给你了。”",
        "周围的人全都屏住呼吸。",
        "“结束了吗？”",
        "然后大家都散了。",
        "然后大家都散了。",
        "雪莉叹了口气。",
        "“嗯。”",
    ])
    chapters = load_chapters(_write_book(tmp_path, text))
    counts = collect_name_counts(chapters, set(), build_mention_dictionary(chapters))
    # 二字名保持原样；三字名「米莉亚」由恒定延伸拼全而不是截断成「米莉」
    assert counts["雪莉"] >= 3
    assert counts["米莉亚"] >= 3
    assert "米莉" not in counts
    # 叙述套词不进候选：「周围」次数不足、「然后」在停用词表
    assert "周围" not in counts
    assert "然后" not in counts

    stats = attribute_book(chapters, sorted(counts), {name: name for name in counts})
    # 名字段 → 纯对白段沿用 last_speaker，台词都归得到人
    assert stats["米莉亚"]["turns"] >= 3
    assert stats["雪莉"]["turns"] >= 3


def test_speech_verb_discovery_keeps_classic_layout(tmp_path: Path):
    """传统排版：名字+说道 紧跟引号——既有路径不回归。"""
    from tts_worker.book_cast import build_mention_dictionary, collect_name_counts
    from tts_worker.tts_eval import load_chapters

    text = "\n".join([
        "第1章 开始",
        "张三说道：“今天天气不错。”",
        "李四笑道：“是啊。”",
        "王五问道：“要一起去吗？”",
        "张三说道：“走吧。”",
        "李四笑道：“正好顺路。”",
        "王五问道：“什么时候出发？”",
        "张三说道：“就现在。”",
        "李四笑道：“行。”",
        "王五问道：“谁开车？”",
    ])
    chapters = load_chapters(_write_book(tmp_path, text))
    counts = collect_name_counts(chapters, set(), build_mention_dictionary(chapters))
    assert {name for name in counts if len(name) == 2} >= {"张三", "李四", "王五"}


# ─── 角色表手动维护：预设音色优先级与字段透传 ───


def test_resolve_voice_plan_branches():
    """合成方式优先级：克隆样本 > 手动预设音色 > voicedesign 描述 > 自动映射。"""
    from tts_worker.tts_spans import resolve_voice_plan

    # 克隆样本最优先
    label, kind, extra = resolve_voice_plan("甲", "data:audio/wav;base64,QQ==", {}, "", "苏打", "m")
    assert (label, kind) == ("clone:甲", "clone")
    assert extra["model"] == "mimo-v2.5-tts-voiceclone"
    assert extra["sample_sha256"]

    # 手动预设音色压过 voicedesign 描述
    label, kind, extra = resolve_voice_plan(
        "米莉亚", "", {"presetVoice": "冰糖", "descriptionVersion": "v1"}, "描述文本", "苏打", "m"
    )
    assert (label, kind) == ("冰糖", "preset")
    assert extra == {"model": "m", "voice": "冰糖"}

    # 无预设时走 voicedesign
    label, kind, extra = resolve_voice_plan(
        "米莉亚", "", {"descriptionVersion": "v1"}, "描述文本", "苏打", "m"
    )
    assert (label, kind) == ("voicedesign", "voicedesign")
    assert extra["description"] == "描述文本"
    assert extra["description_version"] == "v1"

    # 都没有：回落到片段自动映射的预设音色
    label, kind, extra = resolve_voice_plan("路人", "", {}, "", "白桦", "m")
    assert (label, kind) == ("白桦", "preset")
    assert extra == {"model": "m", "voice": "白桦"}


def test_normalize_role_keeps_manual_fields():
    """normalize_role 透传手动维护字段：locked 与 presetVoice 不被归一过程剥掉。"""
    from tts_worker.tts_eval import normalize_role

    role = normalize_role(
        {
            "name": "米莉亚",
            "description": "清爽少女声线",
            "locked": True,
            "presetVoice": "茉莉",
        },
        "book",
    )
    assert role["locked"] is True
    assert role["presetVoice"] == "茉莉"


# ─── 章节音频 MP3 转码：ffmpeg 探测降级 ───


def _tiny_wav(path) -> None:
    import wave

    with wave.open(str(path), "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(24000)
        handle.writeframes(b"\0\0" * 10)


def test_encode_mp3_uses_voice_profile_and_reports(tmp_path, monkeypatch):
    from tts_worker import concat_wavs

    wav = tmp_path / "full.wav"
    _tiny_wav(wav)
    seen: dict = {}

    def fake_run(command, **kwargs):
        seen["command"] = command
        seen["timeout"] = kwargs.get("timeout")
        # 模拟真实 ffmpeg：成功时产出目标文件
        import pathlib

        pathlib.Path(command[-1]).write_bytes(b"ID3 fake frames")
        return None

    monkeypatch.setattr(concat_wavs.shutil, "which", lambda name: "/usr/bin/ffmpeg")
    monkeypatch.setattr(concat_wavs.subprocess, "run", fake_run)

    target = concat_wavs.encode_mp3(wav, (1, 2, 24000))
    assert target == wav.with_suffix(".mp3")
    command = seen["command"]
    assert command[:2] == ["ffmpeg", "-loglevel"]
    assert "-b:a" in command and command[command.index("-b:a") + 1] == "48k"
    assert command[command.index("-ac") + 1] == "1"
    assert command[-1].endswith("full.mp3")


def test_encode_mp3_degrades_without_ffmpeg(tmp_path, monkeypatch):
    from tts_worker import concat_wavs

    wav = tmp_path / "full.wav"
    _tiny_wav(wav)
    monkeypatch.setattr(concat_wavs.shutil, "which", lambda name: None)

    assert concat_wavs.encode_mp3(wav, (1, 2, 24000)) is None
    assert not wav.with_suffix(".mp3").exists()


def test_encode_mp3_removes_partial_output_on_failure(tmp_path, monkeypatch):
    from tts_worker import concat_wavs

    wav = tmp_path / "full.wav"
    _tiny_wav(wav)

    def failing_run(command, **kwargs):
        # 模拟真实 ffmpeg 行为：失败前留下半个文件，check=True 抛错
        import pathlib
        import subprocess

        pathlib.Path(command[-1]).write_bytes(b"ID3")
        raise subprocess.CalledProcessError(1, command)

    monkeypatch.setattr(concat_wavs.shutil, "which", lambda name: "/usr/bin/ffmpeg")
    monkeypatch.setattr(concat_wavs.subprocess, "run", failing_run)

    assert concat_wavs.encode_mp3(wav, (1, 2, 24000)) is None
    assert not wav.with_suffix(".mp3").exists()


# ─── 归属 gate：旁白是合法说话人 ───


def test_analyze_gate_accepts_narrator_segments(tmp_path, monkeypatch):
    """回归：PRONOUNS 并入「旁白」后，生成侧 gate 曾把所有旁白段判非法，
    整章 invalidSegments 导致任务失败。旁白/系统是合法说话人。"""
    import argparse
    import json

    from tts_worker import analyze_openai

    book = tmp_path / "book.txt"
    book.write_text("第1章 试\n旁白第一段。\n“台词一。”\n旁白第二段。\n", encoding="utf-8")
    plan_payload = {
        "characters": [],
        "segments": [
            {"i": 0, "kind": "叙述", "speaker": "旁白", "tone": "平静", "style": ""},
            {"i": 1, "kind": "对话", "speaker": "旁白", "tone": "平静", "style": ""},
            {"i": 2, "kind": "叙述", "speaker": "旁白", "tone": "平静", "style": ""},
        ],
    }

    def fake_chat(base_url, api_key, model, messages, max_tokens, timeout, **kwargs):
        return {
            "content": json.dumps(plan_payload, ensure_ascii=False),
            "elapsed": 0.1,
        }

    monkeypatch.setattr(analyze_openai, "openai_chat", fake_chat)

    from tts_eval import load_chapters

    chapter = load_chapters(book)[1]
    args = argparse.Namespace(
        model="m", max_paragraphs=80, window_chars=4000, context_chars=0,
        lookahead_paragraphs=0, response_cache="off", max_tokens=512, timeout=30,
        allow_private=False, pov="", book_name="book", voice_map={}, cast_characters=[],
    )
    result = analyze_openai.analyze_chapter("http://127.0.0.1:9", "k", "m", chapter, {}, args)
    assert result["covered"] == 3
    assert result["gate"]["status"] == "passed", result["gate"]
    speakers = {segment["speaker"] for segment in result["segments"]}
    assert speakers == {"旁白"}


# ─── 章节名播报段 ───


def _span(index: int, speaker: str = "旁白", text: str = "正文。"):
    from tts_worker.tts_spans import Span

    return Span(
        span=index, start=index, end=index, text=text, speaker=speaker,
        voice="白桦", kind="叙述", tone="平静", is_quote=False,
    )


def test_prepend_chapter_title_inserts_narrator_head_and_renumbers():
    from tts_worker.tts_spans import prepend_chapter_title

    spans = [_span(0), _span(1)]
    result = prepend_chapter_title(spans, number=7, title="暗之奈落", narrator_voice="白桦")
    assert len(result) == 3
    head = result[0]
    assert head.text == "第7章 暗之奈落"
    assert head.speaker == "旁白" and head.voice == "白桦"
    assert (head.start, head.end) == (0, 0)
    # 序号整体重排，正文段保持原有顺序
    assert [item.span for item in result] == [0, 1, 2]
    assert result[1].text == "正文。" and result[2].text == "正文。"


def test_prepend_chapter_title_skips_empty_title_or_spans():
    from tts_worker.tts_spans import prepend_chapter_title

    same = [_span(0)]
    assert prepend_chapter_title(same, 7, "  ", "白桦") is same
    assert prepend_chapter_title([], 7, "标题", "白桦") == []


def test_chapter_title_text_never_doubles_chapter_number():
    from tts_worker.tts_spans import chapter_title_text

    # 无前缀的标题补章号
    assert chapter_title_text(7, "暗之奈落") == "第7章 暗之奈落"
    # 标题本身带「第N章」前缀（网文双前缀命名经导出后常见）就原样使用
    assert chapter_title_text(300, "第300章 矛盾的小橙") == "第300章 矛盾的小橙"
    # 序章等无编号段原样播报，不拼「第0章」前缀
    assert chapter_title_text(0, "序章 影") == "序章 影"
    assert chapter_title_text(9001, "终章 梦") == "终章 梦"
