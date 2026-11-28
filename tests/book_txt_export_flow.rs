//! 全书 TXT 导出：各章正文取「当前选择的版本」（编辑版 > 手动选择 > 最新上游），
//! 导出不触发任何上游请求；网络书未缓存章写占位行，本地书回退文件内容。

mod common;
use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use reader_rust::util::text::percent_encode_utf8;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

#[derive(Clone)]
struct UpstreamState {
    content_hits: Arc<AtomicUsize>,
    content_version: Arc<AtomicUsize>,
}

async fn toc() -> Json<Value> {
    let chapters = vec![
        json!({ "title": "第一章 起点", "url": "/content?item_id=1" }),
        json!({ "title": "第二章 转折", "url": "/content?item_id=2" }),
        json!({ "title": "第三章 高潮", "url": "/content?item_id=3" }),
        json!({ "title": "第四章 收尾", "url": "/content?item_id=4" }),
    ];
    Json(json!({ "data": { "chapters": chapters } }))
}

async fn chapter_content(
    State(state): State<UpstreamState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    state.content_hits.fetch_add(1, Ordering::SeqCst);
    let version = state.content_version.load(Ordering::SeqCst);
    let item = params.get("item_id").cloned().unwrap_or_default();
    Json(json!({
        "data": { "content": format!("<p>v{version} 正文 {item}</p>") }
    }))
    .into_response()
}

async fn start_upstream() -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let state = UpstreamState {
        content_hits: Arc::new(AtomicUsize::new(0)),
        content_version: Arc::new(AtomicUsize::new(1)),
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
        "bookSourceName": "全书导出源",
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
    content_hits: Arc<AtomicUsize>,
    content_version: Arc<AtomicUsize>,
}

impl TestServer {
    async fn start() -> Self {
        let (upstream_url, content_hits, content_version) = start_upstream().await;
        common::clean_stale_temp_dirs();
        let temp_dir =
            std::env::temp_dir().join(format!("reader-rust-txt-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        // 假上游在本机回环地址：显式放行私网（与 shelf_prefetch_flow 同配置）
        let cfg = reader_rust::app::config::AppConfig {
            allow_private_network: true,
            ..common::base_config(&temp_dir, "txt-export-test-secret")
        };
        let state = reader_rust::app::bootstrap::build_state(cfg).await.unwrap();
        let app = reader_rust::api::router::build_router(state);
        let (base_url, _server) = common::spawn_app(app).await;

        let client = reqwest::Client::new();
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
            content_hits,
            content_version,
        }
    }

    async fn add_book(&self, name: &str) -> String {
        let resp = self
            .client
            .post(format!("{}/reader3/saveBook", self.base_url))
            .bearer_auth(&self.token)
            .json(&json!({
                "name": name,
                "author": "测试作者",
                "bookUrl": format!("{upstream_url}/book/{name}", upstream_url = self.upstream_url),
                "bookSourceId": self.source_id,
                "tocUrl": format!("{}/toc", self.upstream_url),
                "durChapterTime": reader_rust::util::time::now_ts(),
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

    async fn fetch_content(&self, book_id: &str, index: i32, refresh: bool) -> Value {
        let suffix = if refresh { "?refresh=true" } else { "" };
        let resp = self
            .client
            .get(format!(
                "{}/v1/books/{book_id}/chapters/{index}/content{suffix}",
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

    /// 手动选择某条历史版本（versionId 形如 cv_<n>）。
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

    async fn rename_chapter(&self, book_id: &str, index: i32, title: &str) {
        let resp = self
            .client
            .patch(format!(
                "{}/v1/books/{book_id}/chapters/{index}",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .header("x-requested-with", "XMLHttpRequest")
            .json(&json!({ "title": title }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// 导出 TXT（原样返回响应，供头与体断言）。
    async fn export_txt(&self, book_id: &str) -> reqwest::Response {
        self.client
            .get(format!("{}/v1/books/{book_id}/export-txt", self.base_url))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap()
    }

    /// 本地 TXT 夹具（index 定位，无需上游）。
    async fn upload_local_txt(&self, name: &str, content: &str) -> String {
        let boundary = "----txt-export-test";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}.txt\"\r\nContent-Type: text/plain\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(content.as_bytes());
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let resp = self
            .client
            .post(format!("{}/reader3/uploadTxtBook", self.base_url))
            .bearer_auth(&self.token)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .unwrap();
        let payload: Value = resp.json().await.unwrap();
        assert_eq!(payload["isSuccess"], json!(true), "上传应成功: {payload}");
        payload["data"]["bookId"].as_str().unwrap().to_string()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        common::remove_dir_retried(&self.temp_dir);
    }
}

#[tokio::test]
async fn network_book_exports_current_selections() {
    let server = TestServer::start().await;
    let book_id = server.add_book("全书导出测试").await;
    server.prime_toc(&book_id).await;

    // 缓存第 1、2 章（上游 v1）；第 3、4 章保持未缓存
    server.fetch_content(&book_id, 0, false).await;
    server.fetch_content(&book_id, 1, false).await;

    // 第 1 章编辑：当前显示编辑版
    server.save_edit(&book_id, 0, "编辑后的第一章正文").await;

    // 上游 v2：第 2 章同步回源后跟随最新上游（正文响应保留书源的 HTML 包裹）
    server.content_version.store(2, Ordering::SeqCst);
    let refreshed = server.fetch_content(&book_id, 1, true).await;
    assert_eq!(refreshed["body"], json!("<p>v2 正文 2</p>"));
    // 时间线已有两条 upstream：把显示切回 v1（手动选择历史版本）
    let latest_id = refreshed["latestUpstreamVersionId"]
        .as_str()
        .unwrap()
        .to_string();
    let timeline = server
        .client
        .get(format!(
            "{}/v1/books/{book_id}/chapters/1/versions",
            server.base_url
        ))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let v1_id = timeline["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == json!("upstream") && item["versionId"] != json!(latest_id))
        .map(|item| item["versionId"].as_str().unwrap().to_string())
        .next()
        .expect("应有旧 upstream 版本");
    server.select_version(&book_id, 1, &v1_id).await;

    // 第 3 章改名：导出标题走覆盖层
    server.rename_chapter(&book_id, 2, "第三章（改名）").await;

    // 快照在导出前一刻：此前的回源/编辑请求不算在导出头上
    let hits_before_export = server.content_hits.load(Ordering::SeqCst);

    let resp = server.export_txt(&book_id).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let headers = resp.headers();
    assert!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .starts_with("text/plain"),
        "正文应是纯文本"
    );
    let disposition = headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(
        disposition.starts_with("attachment;"),
        "应是附件下载: {disposition}"
    );
    let expected_name = percent_encode_utf8("全书导出测试.txt");
    assert!(
        disposition.contains(&expected_name),
        "应带 RFC 5987 文件名: {disposition}"
    );

    let body = resp.text().await.unwrap();
    // 头部：书名 + 作者
    assert!(
        body.starts_with("《全书导出测试》\n作者：测试作者\n\n"),
        "头部不符: {}",
        &body[..80.min(body.len())]
    );
    // 第 1 章：编辑版（不是上游 v1）
    assert!(body.contains("编辑后的第一章正文"), "应含编辑版正文");
    assert!(!body.contains("v1 正文 1"), "编辑章不应导出上游旧版");
    // 第 2 章：手动选择的历史 v1（不是最新上游 v2）
    assert!(body.contains("v1 正文 2"), "应含手动选择的历史版本");
    assert!(
        !body.contains("v2 正文 2"),
        "选择历史版本后不应导出最新上游"
    );
    // 第 3 章：改名标题 + 未缓存占位
    assert!(body.contains("第三章（改名）"));
    assert!(body.contains("（本章正文未缓存"), "未缓存章应有占位行");
    // 第 4 章同样未缓存
    assert!(body.contains("第四章 收尾"));

    // 导出绝不触发上游正文请求
    assert_eq!(
        server.content_hits.load(Ordering::SeqCst),
        hits_before_export,
        "导出不应访问上游"
    );
}

#[tokio::test]
async fn export_rejects_book_without_cached_content() {
    let server = TestServer::start().await;
    let book_id = server.add_book("空缓存书").await;
    server.prime_toc(&book_id).await;

    let resp = server.export_txt(&book_id).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let problem: Value = resp.json().await.unwrap();
    assert!(
        problem["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("没有可用正文"),
        "应说明缺正文: {problem}"
    );
}

#[tokio::test]
async fn local_txt_book_exports_edits_and_file_content() {
    let server = TestServer::start().await;
    let book_id = server
        .upload_local_txt(
            "本地导出",
            "第一章 开始\n原始正文第一句。\n第二章 继续\n第二章内容。\n第三章 尾声\n第三章内容。\n",
        )
        .await;

    // 编辑第一章：导出带编辑版，其余章回退文件内容
    server.save_edit(&book_id, 0, "编辑后的第一章").await;

    let resp = server.export_txt(&book_id).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();
    assert!(body.contains("编辑后的第一章"), "应含编辑版: {body}");
    assert!(!body.contains("原始正文第一句"), "编辑章不应再导出文件原文");
    assert!(
        body.contains("第二章内容。"),
        "未编辑章应回退文件内容，实际导出：\n{body}"
    );
    assert!(body.contains("第三章内容。"));
}
