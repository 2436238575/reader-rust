from pathlib import Path

from tts_worker.mimo_tts import load_env, record_model_io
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
