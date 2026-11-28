//! `/v1/books/{bookId}/content-search`：书源全文检索优先、失败退避重试后
//! 回退缓存检索。假上游实现 FQWeb 的 `/search/content` 响应形状。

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
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const UPSTREAM_BOOK_ID: &str = "7406592861791063064";

#[derive(Clone)]
struct UpstreamState {
    search_hits: Arc<AtomicUsize>,
    fail_search: bool,
}

async fn search_content(
    State(state): State<UpstreamState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    state.search_hits.fetch_add(1, Ordering::SeqCst);
    if state.fail_search {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    // 两页数据：首页 nextOffset=0 返回前两章，第二页 nextOffset=2 返回第三章。
    let second_page = params
        .get("next_offset")
        .map(|value| value == "2")
        .unwrap_or(false);
    let body = if second_page {
        json!({
            "isSuccess": true,
            "data": { "data": {
                "query": "",
                "total": 3,
                "has_more": 0,
                "nextOffset": 3,
                "search_result": [
                    {
                        "chapter_title": "第三章 尾声",
                        "item_id": "333",
                        "search_high_light": [{ "text": "尾声里小橙走了。" }]
                    }
                ]
            }}
        })
    } else {
        json!({
            "isSuccess": true,
            "data": { "data": {
                "query": "",
                "total": 3,
                "has_more": 1,
                "nextOffset": 2,
                "search_result": [
                    {
                        "chapter_title": "第一章 开始",
                        "item_id": "111",
                        "search_high_light": [
                            { "text": "池小橙抬起了头。" },
                            { "text": "小橙没有说话。" }
                        ]
                    },
                    {
                        "chapter_title": "第二章 发展",
                        "item_id": "222",
                        "search_high_light": [{ "text": "最后小橙笑了。" }]
                    }
                ]
            }}
        })
    };
    Json(body).into_response()
}

async fn chapter_content() -> Json<Value> {
    Json(json!({
        "data": { "data": { "content": "正文里提到了小橙这个名字。" } }
    }))
}

async fn start_upstream(fail_search: bool) -> (String, Arc<AtomicUsize>) {
    let state = UpstreamState {
        search_hits: Arc::new(AtomicUsize::new(0)),
        fail_search,
    };
    let hits = state.search_hits.clone();
    let app = Router::new()
        .route("/search/content", get(search_content))
        .route("/content", get(chapter_content))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), hits)
}

fn book_source(upstream_url: &str, with_search_rule: bool) -> Value {
    let mut source = json!({
        "bookSourceName": "假全文搜索源",
        "bookSourceUrl": upstream_url,
        "concurrentRate": "0",
        "enabled": true,
        "ruleContent": { "content": "$.data.data.content" },
    });
    if with_search_rule {
        source["ruleSearchContent"] = json!({
            "searchUrl": "search/content?book_id={{bookId}}&query={{key}}&count={{count}}&next_offset={{nextOffset}}",
            "listRule": "$.data.data.search_result[*]",
            "chapterNameRule": "$.chapter_title",
            "chapterUrlRule": "content?item_id={{$.item_id}}",
            "snippetRule": "$.search_high_light[*].text",
            "totalRule": "$.data.data.total",
            "hasMoreRule": "$.data.data.has_more",
            "nextOffsetRule": "$.data.data.nextOffset"
        });
    }
    source
}

struct TestServer {
    base_url: String,
    temp_dir: PathBuf,
    client: reqwest::Client,
    token: String,
    book_id: String,
    upstream_search_hits: Arc<AtomicUsize>,
}

impl TestServer {
    async fn start(fail_search: bool) -> Self {
        Self::start_with_search_rule(fail_search, true).await
    }

    async fn start_without_search_rule() -> Self {
        Self::start_with_search_rule(false, false).await
    }

    async fn start_with_search_rule(fail_search: bool, with_search_rule: bool) -> Self {
        let (upstream_url, upstream_search_hits) = start_upstream(fail_search).await;

        common::clean_stale_temp_dirs();
        let temp_dir = std::env::temp_dir().join(format!(
            "reader-rust-content-search-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let cfg = AppConfig {
            server_host: "127.0.0.1".to_string(),
            server_port: 0,
            database_url: format!("sqlite:{}?mode=rwc", temp_dir.join("reader.db").display()),
            storage_dir: temp_dir.to_string_lossy().to_string(),
            web_root: temp_dir.to_string_lossy().to_string(),
            assets_dir: temp_dir.join("assets").to_string_lossy().to_string(),
            jwt_secret: "content-search-test-secret".to_string(),
            request_timeout_secs: 10,
            admin_username: "reader1".to_string(),
            admin_password: "password123".to_string(),
            rate_limit_disabled: true,
            // 假上游监听 127.0.0.1：显式放行私网出站（默认拦截）
            allow_private_network: true,
            ..AppConfig::default()
        };

        let state = build_state(cfg).await.unwrap();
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
            .json(&book_source(&upstream_url, with_search_rule))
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
                "name": "全文搜索测试书",
                "author": "作者",
                "bookUrl": format!("{upstream_url}/info?book_id={UPSTREAM_BOOK_ID}"),
                "bookSourceId": source_id,
                "tocUrl": format!("{upstream_url}/catalog?book_id={UPSTREAM_BOOK_ID}"),
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let payload: Value = resp.json().await.unwrap();
        let book_id = payload["data"]["bookId"].as_str().unwrap().to_string();

        // 章节登记表：index 0/1 → 上游正文地址（命中映射靠 URL/标题）
        let pool = sqlx::SqlitePool::connect(&format!(
            "sqlite:{}?mode=rw",
            temp_dir.join("reader.db").display()
        ))
        .await
        .unwrap();
        let id: i64 = book_id.trim_start_matches("book_").parse().unwrap();
        for (index, title, item_id) in [
            (0, "第一章 开始", "111"),
            (1, "第二章 发展", "222"),
            (2, "第三章 尾声", "333"),
        ] {
            sqlx::query(
                "INSERT INTO chapters (book_id, chapter_index, url, title) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(id)
            .bind(index)
            .bind(format!("{upstream_url}/content?item_id={item_id}"))
            .bind(title)
            .execute(&pool)
            .await
            .unwrap();
        }
        pool.close().await;

        Self {
            base_url,
            temp_dir,
            client,
            token,
            book_id,
            upstream_search_hits,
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

    /// 先读一章正文，把上游正文写进正文池（缓存回退的检索对象）。
    async fn warm_chapter_cache(&self, index: i32) {
        let resp = self
            .get(&format!(
                "/v1/books/{}/chapters/{index}/content",
                self.book_id
            ))
            .await;
        assert_eq!(resp.status(), StatusCode::OK);
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        common::remove_dir_retried(&self.temp_dir);
    }
}

#[tokio::test]
async fn content_search_prefers_book_source_and_maps_hits_to_chapters() {
    let server = TestServer::start(false).await;
    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99",
            server.book_id
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();

    assert_eq!(body["source"], json!("bookSource"));
    assert_eq!(body["fallback"], json!(false));
    assert_eq!(body["totalMatches"], json!(3));
    assert_eq!(body["hasMore"], json!(true));
    assert_eq!(body["nextCursor"], json!("2"));
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["chapterIndex"], json!(0));
    assert_eq!(results[0]["chapterTitle"], json!("第一章 开始"));
    assert_eq!(
        results[0]["snippets"],
        json!(["池小橙抬起了头。", "小橙没有说话。"])
    );
    assert_eq!(results[1]["chapterIndex"], json!(1));
    assert_eq!(results[1]["snippets"], json!(["最后小橙笑了。"]));

    // 第二页：游标原样传给书源 nextOffset，追加第三章且没有下一页
    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99&cursor=2",
            server.book_id
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["source"], json!("bookSource"));
    assert_eq!(body["hasMore"], json!(false));
    assert!(body.get("nextCursor").is_none(), "到底时不应返回游标");
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["chapterIndex"], json!(2));
    assert_eq!(results[0]["snippets"], json!(["尾声里小橙走了。"]));
    // 两页各请求一次，没有触发重试
    assert_eq!(server.upstream_search_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn content_search_falls_back_to_cache_after_five_retries() {
    let server = TestServer::start(true).await;
    server.warm_chapter_cache(0).await;

    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99",
            server.book_id
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();

    assert_eq!(body["source"], json!("cache"));
    assert_eq!(body["fallback"], json!(true));
    assert!(
        body["notice"]
            .as_str()
            .unwrap()
            .contains("已回退到本地缓存检索"),
        "回退提示缺失: {body}"
    );
    // 只缓存了第一章：命中来自缓存且覆盖度如实上报
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["chapterIndex"], json!(0));
    assert_eq!(body["cachedChapters"], json!(1));
    assert_eq!(body["totalChapters"], json!(3));
    // 只缓存了第一章、且已扫到结尾：没有下一页
    assert_eq!(body["hasMore"], json!(false));
    // 首次 + 5 次重试 = 6 次上游请求
    assert_eq!(server.upstream_search_hits.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn content_search_validates_query_and_limit() {
    let server = TestServer::start(false).await;
    let cases = [
        (format!("/v1/books/{}/content-search", server.book_id), "/q"),
        (
            format!(
                "/v1/books/{}/content-search?q={}",
                server.book_id,
                "x".repeat(101)
            ),
            "/q",
        ),
        (
            format!("/v1/books/{}/content-search?q=x&limit=0", server.book_id),
            "/limit",
        ),
        (
            format!("/v1/books/{}/content-search?q=x&limit=201", server.book_id),
            "/limit",
        ),
        (
            format!(
                "/v1/books/{}/content-search?q=x&cursor={}",
                server.book_id,
                "c".repeat(257)
            ),
            "/cursor",
        ),
    ];
    for (path, pointer) in cases {
        let resp = server.get(&path).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["errors"][0]["pointer"], json!(pointer), "{path}");
    }
}

#[tokio::test]
async fn content_search_uses_cache_when_source_has_no_rule() {
    let server = TestServer::start_without_search_rule().await;
    server.warm_chapter_cache(0).await;

    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99",
            server.book_id
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();

    assert_eq!(body["source"], json!("cache"));
    assert_eq!(body["fallback"], json!(false));
    assert_eq!(body["results"].as_array().unwrap().len(), 1);
    // 没声明规则时不请求书源接口
    assert_eq!(server.upstream_search_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cache_search_paginates_instead_of_truncating() {
    let server = TestServer::start_without_search_rule().await;
    for index in 0..3 {
        server.warm_chapter_cache(index).await;
    }

    // limit=1：每页只取 1 章命中，但后面两页通过游标继续，不丢结果
    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99&limit=1",
            server.book_id
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["source"], json!("cache"));
    assert_eq!(body["results"].as_array().unwrap().len(), 1);
    assert_eq!(body["results"][0]["chapterIndex"], json!(0));
    assert_eq!(body["hasMore"], json!(true));
    assert_eq!(body["nextCursor"], json!("1"));

    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99&limit=1&cursor=1",
            server.book_id
        ))
        .await;
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["results"][0]["chapterIndex"], json!(1));
    assert_eq!(body["nextCursor"], json!("2"));

    let resp = server
        .get(&format!(
            "/v1/books/{}/content-search?q=%E5%B0%8F%E6%A9%99&limit=1&cursor=2",
            server.book_id
        ))
        .await;
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["results"][0]["chapterIndex"], json!(2));
    assert_eq!(body["hasMore"], json!(false));
    assert!(body.get("nextCursor").is_none());
}
