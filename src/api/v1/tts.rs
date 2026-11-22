use crate::{
    api::{
        problem::{ErrorCode, Problem},
        v1::{V1Json, V1User},
        AppState,
    },
    service::{
        task_service::TaskView,
        tts_service::{CharacterUpdate, MIMO_PRESET_VOICES},
    },
};
use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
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
            "/v1/books/{bookId}/tts/cast/characters/{characterId}",
            patch(update_character),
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

/// 角色表单字段手动更新；全部字段可选，只更新给出的项。
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TtsCharacterPatch {
    /// 基准音色描述；给出时重算描述版本让旧章节音频显示过期
    #[schema(min_length = 1, max_length = 2000)]
    pub voice_description: Option<String>,
    #[schema(max_length = 32)]
    pub gender: Option<String>,
    #[schema(max_length = 32)]
    pub age: Option<String>,
    /// 别名整组替换
    #[schema(max_items = 20)]
    pub aliases: Option<Vec<String>>,
    /// MiMo 预设音色；空串清除（恢复按音色描述合成）
    #[schema(max_length = 32)]
    pub preset_voice: Option<String>,
    /// 锁定后重新生成与增量更新跳过该角色，只允许手动编辑
    pub locked: Option<bool>,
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
    /// 手动锁定：重新生成与增量更新跳过该角色
    pub locked: Option<bool>,
    /// 手动指定的 MiMo 预设音色；None 表示按音色描述合成
    pub preset_voice: Option<String>,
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
    patch, path = "/v1/books/{bookId}/tts/cast/characters/{characterId}", tag = "tts", operation_id = "updateTtsCharacter",
    params(("bookId" = String, Path), ("characterId" = String, Path)),
    request_body = TtsCharacterPatch,
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses((status = 200, body = TtsCastManifest), (status = 404, body = Problem, content_type = "application/problem+json"), (status = 422, body = Problem, content_type = "application/problem+json"))
)]
async fn update_character(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path((book_id, character_id)): Path<(String, String)>,
    V1Json(request): V1Json<TtsCharacterPatch>,
) -> Result<Json<Value>, Problem> {
    let voice_description = match request.voice_description {
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                return Err(Problem::new(ErrorCode::ValidationFailed)
                    .detail("音色描述不能为空；改用预设音色请传 presetVoice"));
            }
            Some(trimmed)
        }
        None => None,
    };
    let preset_voice = match request.preset_voice {
        Some(value) => {
            let trimmed = value.trim().to_string();
            if !trimmed.is_empty() && !MIMO_PRESET_VOICES.contains(&trimmed.as_str()) {
                return Err(Problem::new(ErrorCode::ValidationFailed)
                    .detail(format!("预设音色只支持：{}", MIMO_PRESET_VOICES.join("、"))));
            }
            Some(trimmed)
        }
        None => None,
    };
    let aliases = request.aliases.map(|items| {
        let mut cleaned: Vec<String> = Vec::new();
        for item in items {
            let trimmed = item.trim().to_string();
            if !trimmed.is_empty() && !cleaned.contains(&trimmed) {
                cleaned.push(trimmed);
            }
        }
        cleaned
    });
    if let Some(aliases) = aliases.as_ref() {
        if aliases.len() > 20 || aliases.iter().any(|item| item.chars().count() > 32) {
            return Err(Problem::new(ErrorCode::ValidationFailed)
                .detail("别名最多 20 个，每个不超过 32 字"));
        }
    }
    let update = CharacterUpdate {
        voice_description,
        gender: request.gender,
        age: request.age,
        aliases,
        preset_voice,
        locked: request.locked,
    };
    let cast = state
        .tts_service
        .update_character(&user.ns, &book_id, &character_id, update)
        .await?;
    Ok(Json(cast))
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
    responses((status = 200, content_type = "audio/mpeg"), (status = 404, body = Problem, content_type = "application/problem+json"))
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
    // ServeFile 内建 Range/条件请求：整章音频几十 MB，浏览器 seek 时
    // 只取对应分片而不是整文件重拉。
    // 缓存：URL 带 ?v=<createdAt>（manifest 的 audioUrl 自带）时内容
    // 绝不再变，按 immutable 长缓存——重听零请求；不带版本参数的旧
    // manifest 保持 no-cache 重验证，重新生成后不会被旧缓存欺骗。
    let has_version = request.uri().query().is_some_and(|query| {
        query.split('&').any(|pair| {
            let mut parts = pair.splitn(2, '=');
            parts.next() == Some("v") && parts.next().is_some_and(|value| !value.is_empty())
        })
    });
    let cache_control = if has_version {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    let mut serve = ServeFile::new(path);
    let mut response = serve
        .call(request)
        .await
        .map_err(|_| Problem::new(ErrorCode::Internal).detail("音频响应失败"))?
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    Ok(response)
}
