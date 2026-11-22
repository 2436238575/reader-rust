mod common;

use axum::http::StatusCode;
use reader_rust::{
    api::router::build_router,
    app::{bootstrap::build_state, config::AppConfig},
};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};

struct Server {
    base_url: String,
    temp_dir: PathBuf,
    client: reqwest::Client,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        common::remove_dir_retried(&self.temp_dir);
    }
}

impl Server {
    async fn start() -> Self {
        let temp_dir =
            std::env::temp_dir().join(format!("reader-rust-tts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let web_root = temp_dir.join("dist");
        std::fs::create_dir_all(&web_root).unwrap();
        std::fs::write(
            web_root.join("index.html"),
            "<!doctype html><title>tts</title>",
        )
        .unwrap();
        let fake =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/helpers/fake_tts_worker.py");
        std::env::set_var("TTS_ENABLED", "true");
        std::env::set_var(
            "TTS_WORKER_COMMAND",
            format!("python \"{}\"", fake.display()),
        );
        std::env::set_var("TTS_WORKER_TIMEOUT_SECS", "20");
        std::env::set_var("TTS_TEXT_SIMPLE_BASE_URL", "http://127.0.0.1:9");
        std::env::set_var("TTS_TEXT_SIMPLE_API_KEY", "fake-simple-key");
        std::env::set_var("TTS_TEXT_SIMPLE_MODEL", "fake-simple-model");
        std::env::set_var("TTS_TEXT_COMPLEX_BASE_URL", "http://127.0.0.1:9");
        std::env::set_var("TTS_TEXT_COMPLEX_API_KEY", "fake-complex-key");
        std::env::set_var("TTS_TEXT_COMPLEX_MODEL", "fake-complex-model");
        std::env::set_var("AI_SPEECH_ENABLED", "true");
        std::env::set_var("AI_SPEECH_BASE_URL", "http://127.0.0.1:9");
        std::env::set_var("AI_SPEECH_API_KEY", "fake-speech-key");
        std::env::set_var("AI_SPEECH_PROTOCOL", "mimo_chat");
        let cfg = AppConfig {
            storage_dir: temp_dir.to_string_lossy().to_string(),
            web_root: web_root.to_string_lossy().to_string(),
            assets_dir: temp_dir.join("assets").to_string_lossy().to_string(),
            agent_sidecar_enabled: false,
            allow_private_network: true,
            ..common::base_config(&temp_dir, "tts-flow-secret")
        };
        let state = build_state(cfg).await.unwrap();
        let app = build_router(state);
        let (base_url, _server) = common::spawn_app(app).await;
        let client = reqwest::Client::new();
        let token = common::login(&client, &base_url).await;
        Self {
            base_url,
            temp_dir,
            client,
            token,
        }
    }

    async fn upload(&self) -> String {
        self.upload_text("第1章 开始\n苏桃：“你好。”\n\n第2章 后续\n旁白正文。")
            .await
    }

    async fn upload_text(&self, text: &str) -> String {
        let boundary = "----tts-flow";
        let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"测试.txt\"\r\nContent-Type: text/plain\r\n\r\n{text}\r\n--{boundary}--\r\n");
        let response = self
            .client
            .post(format!("{}/v1/local-books", self.base_url))
            .bearer_auth(&self.token)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        let payload: Value = response.json().await.unwrap();
        payload["bookId"].as_str().unwrap().to_string()
    }

    async fn post_task(&self, path: &str) -> Value {
        self.post_task_body(path, json!({})).await
    }

    async fn post_task_body(&self, path: &str, body: Value) -> Value {
        let response = self
            .client
            .post(format!("{}{}", self.base_url, path))
            .bearer_auth(&self.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::ACCEPTED,
            "{:?}",
            response.text().await
        );
        response.json().await.unwrap()
    }

    async fn wait_task(&self, task: &Value) {
        let id = task["id"].as_str().unwrap();
        for _ in 0..200 {
            let response = self
                .client
                .get(format!("{}/v1/tasks/{id}", self.base_url))
                .bearer_auth(&self.token)
                .send()
                .await
                .unwrap();
            let view: Value = response.json().await.unwrap();
            match view["state"].as_str().unwrap() {
                "succeeded" => return,
                "failed" | "cancelled" => panic!("task failed: {view}"),
                _ => tokio::time::sleep(Duration::from_millis(25)).await,
            }
        }
        panic!("task timeout");
    }

    async fn wait_task_failed(&self, task: &Value) -> Value {
        let id = task["id"].as_str().unwrap();
        for _ in 0..200 {
            let response = self
                .client
                .get(format!("{}/v1/tasks/{id}", self.base_url))
                .bearer_auth(&self.token)
                .send()
                .await
                .unwrap();
            let view: Value = response.json().await.unwrap();
            match view["state"].as_str().unwrap() {
                "failed" => return view,
                "succeeded" => panic!("task unexpectedly succeeded: {view}"),
                "cancelled" => panic!("task cancelled: {view}"),
                _ => tokio::time::sleep(Duration::from_millis(25)).await,
            }
        }
        panic!("task timeout");
    }
}

#[tokio::test]
async fn cast_chapter_manifest_and_audio_flow() {
    let server = Server::start().await;
    let book_id = server.upload().await;
    let cast_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    assert_eq!(cast_task["kind"], "tts-cast");
    server.wait_task(&cast_task).await;
    let cast: Value = server
        .client
        .get(format!("{}/v1/books/{book_id}/tts/cast", server.base_url))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cast["castVersion"], "cast_fake_1");
    assert_eq!(cast["characterCount"], 2);
    assert_eq!(cast["characters"].as_array().map(Vec::len), Some(2));

    let chapter_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/chapters/0"))
        .await;
    assert_eq!(chapter_task["kind"], "tts-chapter");
    server.wait_task(&chapter_task).await;
    let manifest: Value = server
        .client
        .get(format!(
            "{}/v1/books/{book_id}/tts/chapters/0",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(manifest["chapterIndex"], 0);
    assert_eq!(manifest["audioBytes"], 4844);
    // 新 manifest 的 audioUrl 带版本参数：浏览器按 immutable 长缓存，
    // 重新生成后版本变化即新 URL，天然绕开旧缓存
    let audio_url = manifest["audioUrl"].as_str().unwrap();
    assert!(audio_url.starts_with(&format!("/v1/books/{book_id}/tts/chapters/0/audio?v=")));

    // MP3 优先返回：拼接阶段产出的语音档 MP3 比整章 WAV 省约 8 倍流量
    let response = server
        .client
        .get(format!("{0}{audio_url}", server.base_url))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "audio/mpeg");
    assert_eq!(
        response.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    let bytes = response.bytes().await.unwrap();
    assert_eq!(&bytes[..3], b"ID3");

    // 回退：MP3 缺失（无 ffmpeg 的环境）时返回 WAV，缓存保持重验证
    let audio_path = manifest["audioPath"].as_str().unwrap().replace('/', "\\");
    let chapter_mp3 = server
        .temp_dir
        .join("tts")
        .join("user_1")
        .join(&book_id)
        .join(&audio_path)
        .with_extension("mp3");
    std::fs::remove_file(&chapter_mp3).unwrap();
    let fallback = server
        .client
        .get(format!(
            "{}/v1/books/{book_id}/tts/chapters/0/audio",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap();
    assert_eq!(fallback.status(), StatusCode::OK);
    assert_eq!(fallback.headers()["content-type"], "audio/wav");
    assert_eq!(fallback.headers()["cache-control"], "private, no-cache");
    let wav = fallback.bytes().await.unwrap();
    assert_eq!(wav.len(), 4844);
    assert_eq!(&wav[..4], b"RIFF");
}

#[tokio::test]
async fn character_patch_and_locked_merge_survive_recast() {
    let server = Server::start().await;
    let book_id = server.upload().await;
    let cast_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    server.wait_task(&cast_task).await;

    // 手动维护：锁定「甲」并指定 MiMo 预设音色；别名整组替换并去重
    let patched: Value = server
        .client
        .patch(format!(
            "{}/v1/books/{book_id}/tts/cast/characters/role_fake_a",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .header("x-requested-with", "XMLHttpRequest")
        .json(&json!({
            "locked": true,
            "presetVoice": "冰糖",
            "aliases": ["甲甲", "甲甲", " "],
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["characters"][0]["locked"], json!(true));
    assert_eq!(patched["characters"][0]["presetVoice"], json!("冰糖"));
    let aliases = patched["characters"][0]["aliases"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(aliases, vec![json!("甲甲")]);
    // 手动编辑推进整体版本，让既有章节音频显示过期
    assert!(patched["castVersion"]
        .as_str()
        .is_some_and(|v| v.len() == 20));

    // 重新生成：锁定条目原样保留（含预设音色），未锁定的「乙」照常被覆盖
    let recast = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    server.wait_task(&recast).await;
    let cast: Value = server
        .client
        .get(format!("{}/v1/books/{book_id}/tts/cast", server.base_url))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let characters = cast["characters"].as_array().unwrap().clone();
    let a = characters
        .iter()
        .find(|item| item["name"] == json!("甲"))
        .expect("甲保留在角色表");
    assert_eq!(a["locked"], json!(true));
    assert_eq!(a["presetVoice"], json!("冰糖"));
    assert_eq!(a["id"], json!("role_fake_a"));
    assert!(characters
        .iter()
        .any(|item| item["name"] == json!("乙") && item.get("locked").is_none()));
}

#[tokio::test]
async fn character_patch_validates_character_and_voice() {
    let server = Server::start().await;
    let book_id = server.upload().await;
    let cast_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    server.wait_task(&cast_task).await;

    let base = format!("{}/v1/books/{book_id}/tts/cast/characters", server.base_url);
    let patch = |path: &str, body: Value| {
        server
            .client
            .patch(format!("{base}{path}"))
            .bearer_auth(&server.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&body)
            .send()
    };

    // 不存在的角色 → 404 problem
    let missing = patch("/role_missing", json!({"locked": true}))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let problem: Value = missing.json().await.unwrap();
    assert_eq!(problem["code"], json!("NOT_FOUND"));

    // 非法预设音色 → 422；空描述同样拒绝
    let invalid = patch("/role_fake_a", json!({"presetVoice": "不存在"}))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let empty = patch("/role_fake_a", json!({"voiceDescription": "  "}))
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // 未生成角色表的书 → 404（换一本书：本地书按内容去重，同文本会得到同一 bookId）
    let other = server.upload_text("第1章 另一本\n苏桃：“另一本书。”").await;
    assert_ne!(other, book_id);
    let no_cast = server
        .client
        .patch(format!(
            "{}/v1/books/{other}/tts/cast/characters/role_fake_a",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .header("x-requested-with", "XMLHttpRequest")
        .json(&json!({"locked": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(no_cast.status(), StatusCode::NOT_FOUND);
    let problem: Value = no_cast.json().await.unwrap();
    assert_eq!(problem["code"], json!("NOT_FOUND"));
}

#[tokio::test]
async fn cast_and_chapter_tasks_skip_image_only_chapters() {
    let server = Server::start().await;
    // 第 1 章是封面（空正文）、第 2 章起才有可朗读内容；本地 epub 的
    // BookWalker 封面章在这条链路上就是空正文章
    let book_id = server
        .upload_text("第1章 封面\n\n第2章 开始\n苏桃：“你好。”\n\n第3章 后续\n旁白正文。")
        .await;

    // 角色表导出跳过空章而不是让整个任务失败
    let cast_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    server.wait_task(&cast_task).await;

    // 合成第 2 章：陪跑的第 1 章是空章，同样跳过
    let chapter_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/chapters/1"))
        .await;
    server.wait_task(&chapter_task).await;
    let manifest: Value = server
        .client
        .get(format!(
            "{}/v1/books/{book_id}/tts/chapters/1",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(manifest["chapterIndex"], 1);

    // 对空章本身发起合成：目标章为空才是真错误
    let empty_task = server
        .post_task(&format!("/v1/books/{book_id}/tts/chapters/0"))
        .await;
    let failed = server.wait_task_failed(&empty_task).await;
    assert!(
        failed["error"]["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("第 1 章没有可用正文")),
        "unexpected failure detail: {failed}"
    );
}

#[tokio::test]
async fn cancel_kills_worker_and_releases_book() {
    let server = Server::start().await;
    let book_id = server.upload().await;
    let task = server
        .post_task_body(
            &format!("/v1/books/{book_id}/tts/cast"),
            json!({"top": 99, "minTurns": 12}),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let id = task["id"].as_str().unwrap();
    let response = server
        .client
        .delete(format!("{}/v1/tasks/{id}", server.base_url))
        .bearer_auth(&server.token)
        .header("x-requested-with", "XMLHttpRequest")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    for _ in 0..100 {
        let view: Value = server
            .client
            .get(format!("{}/v1/tasks/{id}", server.base_url))
            .bearer_auth(&server.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if view["state"] == "cancelled" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let retry = server
        .post_task(&format!("/v1/books/{book_id}/tts/cast"))
        .await;
    server.wait_task(&retry).await;
}
