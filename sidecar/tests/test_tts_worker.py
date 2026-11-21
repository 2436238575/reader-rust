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
