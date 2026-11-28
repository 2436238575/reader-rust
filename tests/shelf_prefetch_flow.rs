//! 闲时正文预取：补齐缺失章节、到期回源检测上游修改、最近阅读优先、
//! 入站活动时不启动。假上游同时提供目录与正文。

mod common;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use reader_rust::api::router::build_router;
use reader_rust::app::bootstrap::build_state;
use reader_rust::app::config::AppConfig;
use reader_rust::service::shelf_prefetch_service::{ShelfPrefetchService, ShelfPrefetchSettings};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

#[derive(Clone)]
struct UpstreamState {
    content_hits: Arc<AtomicUsize>,
    content_version: Arc<AtomicUsize>,
    fail_content: bool,
    single_chapter: bool,
}

async fn toc(State(state): State<UpstreamState>) -> Json<Value> {
    let mut chapters = vec![
        json!({ "title": "第1章", "url": "/content?item_id=1" }),
        json!({ "title": "第2章", "url": "/content?item_id=2" }),
        json!({ "title": "第3章", "url": "/content?item_id=3" }),
        json!({ "title": "第4章", "url": "/content?item_id=4" }),
    ];
    if state.single_chapter {
        chapters.truncate(1);
    }
    Json(json!({ "data": { "chapters": chapters } }))
}

async fn chapter_content(
    State(state): State<UpstreamState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    state.content_hits.fetch_add(1, Ordering::SeqCst);
    if state.fail_content {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let version = state.content_version.load(Ordering::SeqCst);
    let item = params.get("item_id").cloned().unwrap_or_default();
    Json(json!({
        "data": { "content": format!("v{version} 正文 {item}") }
    }))
    .into_response()
}

async fn start_upstream(
    fail_content: bool,
    single_chapter: bool,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let state = UpstreamState {
        content_hits: Arc::new(AtomicUsize::new(0)),
        content_version: Arc::new(AtomicUsize::new(1)),
        fail_content,
        single_chapter,
    };
    let hits = state.content_hits.clone();
    let version = state.content_version.clone();
    let app = Router::new()
        .route("/toc", get(toc))
        .route("/content", get(chapter_content))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), hits, version)
}

fn book_source(upstream_url: &str) -> Value {
    json!({
        "bookSourceName": "闲时预取源",
        "bookSourceUrl": upstream_url,
        "concurrentRate": "0",
        "enabled": true,
        "ruleToc": {
            "chapterList": "$.data.chapters[*]",
            "chapterName": "$.title",
            "chapterUrl": "$.url"
        },
        "ruleContent": { "content": "$.data.content" }
    })
}

struct TestServer {
    base_url: String,
    upstream_url: String,
    temp_dir: PathBuf,
    client: reqwest::Client,
    token: String,
    source_id: i64,
    service: Arc<ShelfPrefetchService>,
    content_hits: Arc<AtomicUsize>,
    content_version: Arc<AtomicUsize>,
}

impl TestServer {
    async fn start() -> Self {
        Self::start_with(false, false).await
    }

    async fn start_with(fail_content: bool, single_chapter: bool) -> Self {
        let (upstream_url, content_hits, content_version) =
            start_upstream(fail_content, single_chapter).await;
        common::clean_stale_temp_dirs();
        let temp_dir =
            std::env::temp_dir().join(format!("reader-rust-prefetch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let cfg = AppConfig {
            server_host: "127.0.0.1".to_string(),
            server_port: 0,
            database_url: format!("sqlite:{}?mode=rwc", temp_dir.join("reader.db").display()),
            storage_dir: temp_dir.to_string_lossy().to_string(),
            web_root: temp_dir.to_string_lossy().to_string(),
            assets_dir: temp_dir.join("assets").to_string_lossy().to_string(),
            jwt_secret: "shelf-prefetch-test-secret".to_string(),
            request_timeout_secs: 10,
            admin_username: "reader1".to_string(),
            admin_password: "password123".to_string(),
            rate_limit_disabled: true,
            allow_private_network: true,
            // 测试只手动调 run_round，关掉后台循环
            shelf_prefetch_interval_secs: 0,
            shelf_auto_update_interval_secs: 0,
            ..AppConfig::default()
        };
        let state = build_state(cfg).await.unwrap();
        let service = state.shelf_prefetch_service.clone();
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
        let source_id = resp.json::<Value>().await.unwrap()["id"]
            .as_str()
            .unwrap()
            .trim_start_matches("src_")
            .parse::<i64>()
            .unwrap();

        Self {
            base_url,
            upstream_url,
            temp_dir,
            client,
            token,
            source_id,
            service,
            content_hits,
            content_version,
        }
    }

    async fn add_book(&self, name: &str, last_read_at: i64) -> String {
        let resp = self
            .client
            .post(format!("{}/reader3/saveBook", self.base_url))
            .bearer_auth(&self.token)
            .json(&json!({
                "name": name,
                "author": "作者",
                "bookUrl": format!("{}/book/{name}", self.upstream_url),
                "bookSourceId": self.source_id,
                "tocUrl": format!("{}/toc", self.upstream_url),
                "durChapterTime": last_read_at,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json::<Value>().await.unwrap()["data"]["bookId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn prime_toc(&self, book_id: &str) {
        let resp = self
            .client
            .get(format!(
                "{}/v1/books/{book_id}/chapters?refresh=true",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    async fn shelf_item(&self, book_id: &str) -> Value {
        let resp = self
            .client
            .get(format!("{}/v1/me/shelf/{book_id}", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.unwrap()
    }

    async fn chapter_content(&self, book_id: &str, index: i32) -> Value {
        let resp = self
            .client
            .get(format!(
                "{}/v1/books/{book_id}/chapters/{index}/content",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.unwrap()
    }

    async fn save_edit(&self, book_id: &str, index: i32, content: &str) {
        let resp = self
            .client
            .put(format!(
                "{}/v1/books/{book_id}/chapters/{index}/content",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&json!({ "content": content }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    async fn select_version(&self, book_id: &str, index: i32, version_id: &str) {
        let resp = self
            .client
            .post(format!(
                "{}/v1/books/{book_id}/chapters/{index}/content:select",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&json!({ "versionId": version_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    async fn versions(&self, book_id: &str, index: i32) -> Value {
        let resp = self
            .client
            .get(format!(
                "{}/v1/books/{book_id}/chapters/{index}/versions",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.json().await.unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        common::remove_dir_retried(&self.temp_dir);
    }
}

fn settings(chapters_per_round: usize) -> ShelfPrefetchSettings {
    ShelfPrefetchSettings {
        books_per_round: 3,
        chapters_per_round,
        request_interval: Duration::ZERO,
        revalidate_ttl: Duration::from_secs(7 * 24 * 3600),
        idle_threshold: Duration::ZERO,
    }
}

#[tokio::test]
async fn prefetch_fills_missing_chapters_and_detects_upstream_changes() {
    let server = TestServer::start().await;
    let book_id = server.add_book("预取测试", 1_700_000_000).await;
    server.prime_toc(&book_id).await;

    // 第一轮只取 2 章：从当前阅读位置（未读 → index 0）往后补第 2、3 章
    let summary = server
        .service
        .run_round("user_1", settings(2))
        .await
        .unwrap();
    assert_eq!(summary.fetched, 2);
    assert_eq!(server.content_hits.load(Ordering::SeqCst), 2);
    assert_eq!(
        server.chapter_content(&book_id, 1).await["body"],
        json!("v1 正文 2")
    );
    assert_eq!(
        server.chapter_content(&book_id, 2).await["body"],
        json!("v1 正文 3")
    );

    // 第二轮补完剩余两章
    let summary = server
        .service
        .run_round("user_1", settings(2))
        .await
        .unwrap();
    assert_eq!(summary.fetched, 2);
    assert_eq!(server.content_hits.load(Ordering::SeqCst), 4);
    assert_eq!(
        server.shelf_item(&book_id).await["cachedChapters"],
        json!(4)
    );

    // 上游正文变化 + TTL 归零：下一轮全部回源并识别 changed
    server.content_version.store(2, Ordering::SeqCst);
    let summary = server
        .service
        .run_round(
            "user_1",
            ShelfPrefetchSettings {
                revalidate_ttl: Duration::ZERO,
                ..settings(4)
            },
        )
        .await
        .unwrap();
    assert_eq!(summary.refreshed, 4);
    assert_eq!(summary.changed, 4);
    assert_eq!(
        server.chapter_content(&book_id, 0).await["body"],
        json!("v2 正文 1")
    );
}

#[tokio::test]
async fn prefetch_prefers_recently_read_book() {
    let server = TestServer::start().await;
    let now = reader_rust::util::time::now_ts();
    let recent = server.add_book("最近读", now).await;
    let older = server.add_book("很久没读", now - 30 * 24 * 3600).await;
    server.prime_toc(&recent).await;
    server.prime_toc(&older).await;

    let summary = server
        .service
        .run_round(
            "user_1",
            ShelfPrefetchSettings {
                books_per_round: 1,
                chapters_per_round: 1,
                ..settings(1)
            },
        )
        .await
        .unwrap();
    assert_eq!(summary.books, 1);
    assert_eq!(summary.fetched, 1);
    assert_eq!(server.shelf_item(&recent).await["cachedChapters"], json!(1));
    assert_eq!(server.shelf_item(&older).await["cachedChapters"], json!(0));
}

#[tokio::test]
async fn prefetch_skips_when_user_is_active() {
    let server = TestServer::start().await;
    let book_id = server
        .add_book("活动检查", reader_rust::util::time::now_ts())
        .await;
    server.prime_toc(&book_id).await;

    // 刚刚有过鉴权请求：阈值 1 小时 → 不启动
    let summary = server
        .service
        .run_round(
            "user_1",
            ShelfPrefetchSettings {
                idle_threshold: Duration::from_secs(3600),
                ..settings(2)
            },
        )
        .await
        .unwrap();
    assert_eq!(summary.fetched, 0);
    assert_eq!(server.content_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn failed_chapter_backs_off_and_is_not_retried_every_round() {
    // 上游正文接口固定 500；单章书避免其它章干扰
    let server = TestServer::start_with(true, true).await;
    let book_id = server
        .add_book("失败退避", reader_rust::util::time::now_ts())
        .await;
    server.prime_toc(&book_id).await;

    let first = server
        .service
        .run_round("user_1", settings(2))
        .await
        .unwrap();
    assert_eq!(first.failed, 1);
    let hits_after_first = server.content_hits.load(Ordering::SeqCst);
    assert!(hits_after_first >= 1);

    // 失败指针落库后进入 6 小时退避：下一轮没有候选，不再打上游
    let second = server
        .service
        .run_round("user_1", settings(2))
        .await
        .unwrap();
    assert_eq!(second.failed, 0);
    assert_eq!(second.fetched, 0);
    assert_eq!(second.books, 0);
    assert_eq!(server.content_hits.load(Ordering::SeqCst), hits_after_first);
}

#[tokio::test]
async fn three_consecutive_failures_abort_the_round() {
    let server = TestServer::start_with(true, false).await;
    let book_id = server
        .add_book("连续失败", reader_rust::util::time::now_ts())
        .await;
    server.prime_toc(&book_id).await;

    // 4 章、预算 6：连续 3 章失败后应中止，不继续打第 4 章
    let summary = server
        .service
        .run_round("user_1", settings(6))
        .await
        .unwrap();
    assert_eq!(summary.failed, 3);
    assert_eq!(summary.fetched, 0);
    assert!(server.content_hits.load(Ordering::SeqCst) >= 3);
    assert_eq!(summary.books, 1);
}

#[tokio::test]
async fn upstream_change_switches_only_when_current_is_latest_upstream() {
    let server = TestServer::start().await;
    let book_id = server
        .add_book("版本跟随", reader_rust::util::time::now_ts())
        .await;
    server.prime_toc(&book_id).await;

    // 先缓存第 2 章（index 1）v1
    let summary = server
        .service
        .run_round("user_1", settings(1))
        .await
        .unwrap();
    assert_eq!(summary.fetched, 1);

    // 用户编辑第 2 章：当前显示编辑版
    server.save_edit(&book_id, 1, "编辑版内容").await;
    let edited = server.chapter_content(&book_id, 1).await;
    assert_eq!(edited["body"], json!("编辑版内容"));
    assert_eq!(edited["edited"], json!(true));

    // 上游 v2 + TTL 0：回源追加新的 upstream 版本，但显示仍是编辑版
    server.content_version.store(2, Ordering::SeqCst);
    server
        .service
        .run_round(
            "user_1",
            ShelfPrefetchSettings {
                revalidate_ttl: Duration::ZERO,
                ..settings(4)
            },
        )
        .await
        .unwrap();
    let after_v2 = server.chapter_content(&book_id, 1).await;
    assert_eq!(after_v2["body"], json!("编辑版内容"));
    assert_eq!(after_v2["edited"], json!(true));
    let latest_v2 = after_v2["latestUpstreamVersionId"]
        .as_str()
        .unwrap()
        .to_string();
    // 时间线里已有两条 upstream（v1 + v2）与一条 edited
    let timeline = server.versions(&book_id, 1).await;
    let upstream_count = timeline["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == json!("upstream"))
        .count();
    assert_eq!(upstream_count, 2);

    // 手动选择最新上游：当前跟随 v2
    server.select_version(&book_id, 1, &latest_v2).await;
    let selected = server.chapter_content(&book_id, 1).await;
    assert_eq!(selected["body"], json!("v2 正文 2"));
    assert_eq!(selected["selectionSource"], json!("selected"));

    // 上游 v3：回源只追加历史，不把用户选择切走
    server.content_version.store(3, Ordering::SeqCst);
    server
        .service
        .run_round(
            "user_1",
            ShelfPrefetchSettings {
                revalidate_ttl: Duration::ZERO,
                ..settings(4)
            },
        )
        .await
        .unwrap();
    let after_v3 = server.chapter_content(&book_id, 1).await;
    assert_eq!(after_v3["body"], json!("v2 正文 2"));
    assert_eq!(after_v3["selectionSource"], json!("selected"));
    assert_ne!(
        after_v3["latestUpstreamVersionId"].as_str().unwrap(),
        latest_v2
    );
    let timeline = server.versions(&book_id, 1).await;
    assert_eq!(
        timeline["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == json!("upstream"))
            .count(),
        3
    );

    // 没有用户版本的章节（第 3 章）当前是上游最新：回源后显示 v3
    assert_eq!(
        server.chapter_content(&book_id, 2).await["body"],
        json!("v3 正文 3")
    );
}
