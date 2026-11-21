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
        let boundary = "----tts-flow";
        let text = "第1章 开始\n苏桃：“你好。”\n\n第2章 后续\n旁白正文。";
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
    let response = server
        .client
        .get(format!(
            "{}/v1/books/{book_id}/tts/chapters/0/audio",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "audio/wav");
    let bytes = response.bytes().await.unwrap();
    assert_eq!(bytes.len(), 4844);
    assert_eq!(&bytes[..4], b"RIFF");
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
