use crate::{
    api::{
        problem::{ErrorCode, Problem},
        v1::{V1Json, V1User},
        AppState,
    },
    service::task_service::TaskView,
};
use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::Value;
use tower::Service;
use tower_http::services::ServeFile;
use utoipa::ToSchema;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/books/{bookId}/tts/cast",
            post(start_cast).get(get_cast),
        )
        .route(
            "/v1/books/{bookId}/tts/chapters/{chapterIndex}",
            post(start_chapter).get(get_chapter),
        )
        .route(
            "/v1/books/{bookId}/tts/chapters/{chapterIndex}/audio",
            get(get_audio),
        )
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TtsCastRequest {
    #[schema(minimum = 1, maximum = 100)]
    pub top: u32,
    #[schema(minimum = 1, maximum = 1000)]
    pub min_turns: u32,
    pub refresh: bool,
}

impl Default for TtsCastRequest {
    fn default() -> Self {
        Self {
            top: 30,
            min_turns: 12,
            refresh: false,
        }
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TtsChapterRequest {
    pub refresh: bool,
}

#[derive(serde::Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsCharacterSource {
    pub index: i64,
    pub quote: String,
}

#[derive(serde::Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsCharacter {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub gender: String,
    pub age: String,
    pub personality: String,
    pub voice_description: String,
    pub performance_hints: Vec<String>,
    pub evidence_confidence: String,
    pub description_version: String,
    pub turns: u32,
    pub chapter_count: u32,
    pub first: i64,
    pub last: i64,
    pub sources: Vec<TtsCharacterSource>,
}

#[derive(serde::Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsGate {
    pub status: String,
    pub issues: Vec<String>,
}

#[derive(serde::Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsCastManifest {
    pub operation: String,
    pub cast_version: Option<String>,
    pub character_count: u32,
    pub characters: Vec<TtsCharacter>,
    pub model: Option<String>,
    pub gate: TtsGate,
}

#[derive(serde::Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TtsChapterManifest {
    pub operation: String,
    pub book_id: Option<String>,
    pub chapter_index: u32,
    pub cast_version: Option<String>,
    pub cast_file: Option<String>,
    pub plan_file: Option<String>,
    pub audio_file: Option<String>,
    pub audio_path: Option<String>,
    pub audio_url: Option<String>,
    pub audio_bytes: u64,
    pub audio_duration_secs: f64,
    pub audio_cache_hits: u32,
    pub spans: u32,
    pub model: Option<String>,
    pub created_at: i64,
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<&str>, Problem> {
    let value = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if value.is_some_and(|value| value.chars().count() > 200) {
        return Err(
            Problem::new(ErrorCode::MalformedRequest).detail("Idempotency-Key 不能超过 200 个字符")
        );
    }
    Ok(value)
}

#[utoipa::path(
    post, path = "/v1/books/{bookId}/tts/cast", tag = "tts", operation_id = "startTtsCast",
    params(("bookId" = String, Path), ("Idempotency-Key" = Option<String>, Header)),
    request_body = TtsCastRequest,
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 202, body = TaskView), (status = 409, body = Problem, content_type = "application/problem+json"), (status = 429, body = Problem, content_type = "application/problem+json"))
)]
async fn start_cast(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
    headers: HeaderMap,
    V1Json(request): V1Json<TtsCastRequest>,
) -> Result<
    (
        StatusCode,
        [(header::HeaderName, String); 1],
        Json<TaskView>,
    ),
    Problem,
> {
    if !(1..=100).contains(&request.top) || !(1..=1000).contains(&request.min_turns) {
        return Err(Problem::new(ErrorCode::ValidationFailed)
            .detail("top 需在 1..=100，minTurns 需在 1..=1000"));
    }
    let key = idempotency_key(&headers)?;
    let task = state
        .tts_service
        .start_cast(
            &user.ns,
            &book_id,
            request.top,
            request.min_turns,
            request.refresh,
            key,
        )
        .await?;
    let location = format!("/v1/tasks/{}", task.id);
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(task),
    ))
}

#[utoipa::path(
    get, path = "/v1/books/{bookId}/tts/cast", tag = "tts", operation_id = "getTtsCast",
    params(("bookId" = String, Path)), security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 200, body = Value), (status = 404, body = Problem, content_type = "application/problem+json"))
)]
async fn get_cast(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
) -> Result<Json<Value>, Problem> {
    Ok(Json(state.tts_service.cast_json(&user.ns, &book_id).await?))
}

#[utoipa::path(
    post, path = "/v1/books/{bookId}/tts/chapters/{chapterIndex}", tag = "tts", operation_id = "startTtsChapter",
    params(("bookId" = String, Path), ("chapterIndex" = usize, Path), ("Idempotency-Key" = Option<String>, Header)),
    request_body = TtsChapterRequest,
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 202, body = TaskView), (status = 404, body = Problem, content_type = "application/problem+json"), (status = 409, body = Problem, content_type = "application/problem+json"))
)]
async fn start_chapter(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path((book_id, chapter_index)): Path<(String, usize)>,
    headers: HeaderMap,
    V1Json(request): V1Json<TtsChapterRequest>,
) -> Result<
    (
        StatusCode,
        [(header::HeaderName, String); 1],
        Json<TaskView>,
    ),
    Problem,
> {
    let key = idempotency_key(&headers)?;
    let task = state
        .tts_service
        .start_chapter(&user.ns, &book_id, chapter_index, request.refresh, key)
        .await?;
    let location = format!("/v1/tasks/{}", task.id);
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(task),
    ))
}

#[utoipa::path(
    get, path = "/v1/books/{bookId}/tts/chapters/{chapterIndex}", tag = "tts", operation_id = "getTtsChapter",
    params(("bookId" = String, Path), ("chapterIndex" = usize, Path)), security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 200, body = Value), (status = 404, body = Problem, content_type = "application/problem+json"))
)]
async fn get_chapter(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path((book_id, chapter_index)): Path<(String, usize)>,
) -> Result<Json<Value>, Problem> {
    Ok(Json(
        state
            .tts_service
            .chapter_json(&user.ns, &book_id, chapter_index)
            .await?,
    ))
}

#[utoipa::path(
    get, path = "/v1/books/{bookId}/tts/chapters/{chapterIndex}/audio", tag = "tts", operation_id = "getTtsChapterAudio",
    params(("bookId" = String, Path), ("chapterIndex" = usize, Path)), security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 200, content_type = "audio/wav"), (status = 404, body = Problem, content_type = "application/problem+json"))
)]
async fn get_audio(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path((book_id, chapter_index)): Path<(String, usize)>,
    request: Request,
) -> Result<Response, Problem> {
    let (path, _) = state
        .tts_service
        .audio_file(&user.ns, &book_id, chapter_index)
        .await?;
    // ServeFile 内建 Range/条件请求：整章 WAV 数十 MB，浏览器 seek 时
    // 只取对应分片而不是整文件重拉
    let mut serve = ServeFile::new(path);
    let mut response = serve
        .call(request)
        .await
        .map_err(|_| Problem::new(ErrorCode::Internal).detail("音频响应失败"))?
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok(response)
}
