//! `/v1/me/shelf:refresh-toc`：主动更新书架目录（后台任务），以及自动更新
//! 的「只处理过期书」过滤。假上游提供一个可解析的目录页。

mod common;
use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use reader_rust::api::router::build_router;
use reader_rust::app::bootstrap::build_state;
use reader_rust::app::config::AppConfig;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

#[derive(Clone)]
struct UpstreamState {
    toc_hits: Arc<AtomicUsize>,
}

async fn toc(State(state): State<UpstreamState>) -> Json<Value> {
    state.toc_hits.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "data": { "chapters": [
            { "title": "第1章 开始", "url": "/ch/1" },
            { "title": "第2章 发展", "url": "/ch/2" },
            { "title": "第3章 尾声", "url": "/ch/3" }
        ]}
    }))
}

async fn start_upstream() -> (String, Arc<AtomicUsize>) {
    let state = UpstreamState {
        toc_hits: Arc::new(AtomicUsize::new(0)),
    };
    let hits = state.toc_hits.clone();
    let app = Router::new().route("/toc", get(toc)).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), hits)
}

fn book_source(upstream_url: &str) -> Value {
    json!({
        "bookSourceName": "书架目录更新源",
        "bookSourceUrl": upstream_url,
        "concurrentRate": "0",
        "enabled": true,
        "ruleToc": {
            "chapterList": "$.data.chapters[*]",
            "chapterName": "$.title",
            "chapterUrl": "$.url"
        }
    })
}

struct TestServer {
    base_url: String,
    temp_dir: PathBuf,
    client: reqwest::Client,
    token: String,
    book_id: String,
    upstream_toc_hits: Arc<AtomicUsize>,
    shelf_toc_service: Arc<reader_rust::service::shelf_toc_service::ShelfTocService>,
}

impl TestServer {
    async fn start() -> Self {
        let (upstream_url, upstream_toc_hits) = start_upstream().await;

        common::clean_stale_temp_dirs();
        let temp_dir =
            std::env::temp_dir().join(format!("reader-rust-shelf-toc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let cfg = AppConfig {
            server_host: "127.0.0.1".to_string(),
            server_port: 0,
            database_url: format!("sqlite:{}?mode=rwc", temp_dir.join("reader.db").display()),
            storage_dir: temp_dir.to_string_lossy().to_string(),
            web_root: temp_dir.to_string_lossy().to_string(),
            assets_dir: temp_dir.join("assets").to_string_lossy().to_string(),
            jwt_secret: "shelf-toc-test-secret".to_string(),
            request_timeout_secs: 10,
            admin_username: "reader1".to_string(),
            admin_password: "password123".to_string(),
            rate_limit_disabled: true,
            allow_private_network: true,
            // 测试只手动触发更新，关掉自动定时避免与断言竞争
            shelf_auto_update_interval_secs: 0,
            ..AppConfig::default()
        };
        let state = build_state(cfg).await.unwrap();
        let shelf_toc_service = state.shelf_toc_service.clone();
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });

        let client = reqwest::Client::new();
        let base_url = format!("http://{addr}");
        let token = common::login(&client, &base_url).await;

        let resp = client
            .post(format!("{base_url}/v1/sources"))
            .bearer_auth(&token)
            .json(&book_source(&upstream_url))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let payload: Value = resp.json().await.unwrap();
        let source_id = payload["id"]
            .as_str()
            .unwrap()
            .trim_start_matches("src_")
            .parse::<i64>()
            .unwrap();

        let resp = client
            .post(format!("{base_url}/reader3/saveBook"))
            .bearer_auth(&token)
            .json(&json!({
                "name": "目录更新测试",
                "author": "作者",
                "bookUrl": format!("{upstream_url}/book/1"),
                "bookSourceId": source_id,
                "tocUrl": format!("{upstream_url}/toc"),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let payload: Value = resp.json().await.unwrap();
        let book_id = payload["data"]["bookId"].as_str().unwrap().to_string();

        // 入架（/reader3/saveBook 通常已经入架，PUT 此时幂等返回 200）
        let resp = client
            .put(format!("{base_url}/v1/me/shelf/{book_id}"))
            .bearer_auth(&token)
            .json(&json!({ "name": "目录更新测试", "author": "作者" }))
            .send()
            .await
            .unwrap();
        assert!(
            matches!(resp.status(), StatusCode::CREATED | StatusCode::OK),
            "入架失败：{}",
            resp.status()
        );

        Self {
            base_url,
            temp_dir,
            client,
            token,
            book_id,
            upstream_toc_hits,
            shelf_toc_service,
        }
    }

    async fn get(&self, path: &str) -> reqwest::Response {
        self.client
            .get(format!("{}{path}", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap()
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Response {
        self.client
            .post(format!("{}{path}", self.base_url))
            .bearer_auth(&self.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// 轮询任务直到终态（目录更新通常很快；上限 20 秒）。
    async fn wait_task(&self, task_id: &str) -> Value {
        for _ in 0..200 {
            let resp = self.get(&format!("/v1/tasks/{task_id}")).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let task: Value = resp.json().await.unwrap();
            let state = task["state"].as_str().unwrap_or_default();
            if matches!(state, "succeeded" | "failed" | "cancelled") {
                return task;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("任务未在 20 秒内结束");
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        common::remove_dir_retried(&self.temp_dir);
    }
}

#[tokio::test]
async fn manual_refresh_updates_shelf_metadata_and_chapters() {
    let server = TestServer::start().await;

    let resp = server.post("/v1/me/shelf:refresh-toc", json!({})).await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let task: Value = resp.json().await.unwrap();
    assert_eq!(task["kind"], json!("shelf-toc-update"));
    let task_id = task["id"].as_str().unwrap().to_string();
    let task = server.wait_task(&task_id).await;
    assert_eq!(task["state"], json!("succeeded"), "{task}");

    let resp = server.get(&format!("/v1/tasks/{task_id}/result")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let summary: Value = resp.json().await.unwrap();
    assert_eq!(summary["requested"], json!(1));
    assert_eq!(summary["updated"], json!(1));
    assert_eq!(summary["failed"], json!(0));

    let resp = server
        .get(&format!("/v1/me/shelf/{}", server.book_id))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let item: Value = resp.json().await.unwrap();
    assert_eq!(item["latestChapterTitle"], json!("第3章 尾声"));
    assert_eq!(item["totalChapters"], json!(3));
    assert!(item["lastCheckAt"].is_string(), "应记录检查时间: {item}");

    let resp = server
        .get(&format!("/v1/books/{}/chapters", server.book_id))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page: Value = resp.json().await.unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 3);
    assert_eq!(page["items"][2]["title"], json!("第3章 尾声"));

    // 第二次刷新目录没变：unchanged=1
    let resp = server.post("/v1/me/shelf:refresh-toc", json!({})).await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let task: Value = resp.json().await.unwrap();
    let task_id = task["id"].as_str().unwrap().to_string();
    let task = server.wait_task(&task_id).await;
    assert_eq!(task["state"], json!("succeeded"));
    let summary: Value = server
        .get(&format!("/v1/tasks/{task_id}/result"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(summary["updated"], json!(0));
    assert_eq!(summary["unchanged"], json!(1));
    assert_eq!(server.upstream_toc_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn auto_refresh_skips_books_checked_recently() {
    let server = TestServer::start().await;
    // 手动更新一次，写 lastCheckTime
    let resp = server.post("/v1/me/shelf:refresh-toc", json!({})).await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let task: Value = resp.json().await.unwrap();
    let task_id = task["id"].as_str().unwrap().to_string();
    assert_eq!(
        server.wait_task(&task_id).await["state"],
        json!("succeeded")
    );

    // 自动更新：cutoff 设在 60 秒前 → 这本书刚检查过（lastCheckTime 更新），
    // 晚于 cutoff，应被过滤掉
    let result = server
        .shelf_toc_service
        .refresh_books_if_idle("user_1", Some(reader_rust::util::time::now_ts() - 60))
        .await;
    let summary = result.expect("没有并发更新").expect("自动更新不应失败");
    assert_eq!(summary.requested, 0);
    // 没有额外打上游
    assert_eq!(server.upstream_toc_hits.load(Ordering::SeqCst), 1);
}
