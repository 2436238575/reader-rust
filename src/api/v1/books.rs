//! `GET /v1/books/{bookId}/chapters`：章节列表（对外身份是 index）。
//!
//! 章节身份按 P-1 的登记表落地：**对外只有 `(bookId, index)`**，URL 不出现
//! 在请求参数里（红线 6）。数据来源三分支：
//! - 网络书：登记表优先（`chapters` 表），空则走目录抓取路径填充登记表——
//!   与 `/reader3/getChapterList` 共用同一份服务层，缓存/熔断/后台补全语义一致；
//! - 本地书（TXT/EPUB）：不写登记表（目录由文件确定性生成），直接经本地
//!   服务按 index 取章（D 注记）。
//!
//! 标题覆盖层（用户改名）在响应出口叠加，`titleOverridden` 显式标注；
//! ETag 基于最终序列化字节，覆盖变化自然改变 ETag。

use crate::api::problem::{ErrorCode, FieldIssue, Problem};
use crate::api::v1::{V1Query, V1User};
use crate::api::AppState;
use crate::model::book_chapter::BookChapter;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;
/// 缓存内检索词上限（与 /reader3 一致）。
const MAX_SEARCH_QUERY_CHARS: usize = 100;
/// 分页游标长度上限：书源的 nextOffset 是短串，超长只可能是误用/攻击。
const MAX_SEARCH_CURSOR_CHARS: usize = 256;
const DEFAULT_CACHED_SEARCH_LIMIT: u32 = 50;
const MAX_CACHED_SEARCH_LIMIT: u32 = 200;

use crate::api::etag::if_none_match_matches;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/books/{bookId}/chapters", get(list_chapters))
        .route(
            "/v1/books/{bookId}/cache-search",
            get(search_cached_content),
        )
        .route("/v1/books/{bookId}/content-search", get(content_search))
        .route("/v1/books/{bookId}/export-txt", get(export_book_txt))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListChaptersQuery {
    /// 上一页返回的 nextCursor；空表示第一页
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    /// 同步重抓目录（等价 `/reader3` 的 refresh=1；只对第一页生效）
    pub refresh: Option<bool>,
    /// 第一页响应里的 `tocVersion`：续页回传。目录在翻页途中被后台刷新
    /// 整表替换时（index 可能重新编号）返回 409 `STALE_CURSOR`
    pub toc_version: Option<i64>,
}

/// 章节条目：身份是 `index`（书籍内稳定序号，换源整表替换）。
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChapterItem {
    pub index: i32,
    pub title: String,
    /// 只读诊断字段（红线 6 例外：仅出现在响应里）。过渡期阅读器仍靠它
    /// 调 /reader3 的评论/配图/编辑接口与 IndexedDB 缓存键；这些域迁走后删除
    pub url: String,
    /// 用户改名覆盖生效中（改名走 `chapter_title_overrides`，不写回上游标题）
    pub title_overridden: bool,
    pub is_vip: bool,
    pub is_pay: bool,
    pub is_volume: bool,
    pub volume: Option<String>,
    pub word_count: Option<String>,
}

/// 游标分页容器（契约 §5.4）：`nextCursor: null` 表示到底。
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChapterPage {
    pub items: Vec<ChapterItem>,
    pub next_cursor: Option<String>,
    pub total: Option<u32>,
    /// 登记表已过 TTL：本次先返回旧目录，后台正在刷新；上游失败时也会
    /// 保持 true 继续服务旧数据（不再把「目录打不开」当过期代价）
    pub stale: bool,
    /// 目录是否抓全：false 表示只登记了部分章节（后台补全中/被截断），
    /// 客户端可稍后重取，不要把当前 `total` 当全书章节数
    pub complete: bool,
    /// 目录快照令牌（`book_toc_state.fetched_at`）：续页回传用于发现
    /// 「翻页途中后台刷新整表替换」；本地书没有登记表，恒为 null
    pub toc_version: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct CursorPayload {
    index: i32,
}

fn encode_cursor(index: i32) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(&CursorPayload { index }).expect("cursor json"))
}

fn decode_cursor(raw: &str) -> Result<i32, Problem> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| Problem::new(ErrorCode::InvalidCursor).detail("游标无法解码"))?;
    let payload: CursorPayload = serde_json::from_slice(&bytes)
        .map_err(|_| Problem::new(ErrorCode::InvalidCursor).detail("游标无法解码"))?;
    Ok(payload.index)
}

/// 缓存内全文检索查询：`q` 必填（≤100 字符），`limit` 1..=200 默认 50。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CachedSearchQuery {
    pub q: Option<String>,
    pub limit: Option<u32>,
}

/// 全书内容搜索查询：`cursor` 是上一页的 `nextCursor`（首页省略）。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContentSearchQuery {
    pub q: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CachedSearchHitItem {
    pub chapter_index: i32,
    pub chapter_title: String,
    /// 命中处前后各约 40 字符，单章最多 3 条
    pub snippets: Vec<String>,
    /// 命中内容来自编辑版（而非上游缓存）
    pub edited: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CachedSearchResponse {
    pub results: Vec<CachedSearchHitItem>,
    pub cached_chapters: u32,
    pub total_chapters: u32,
    pub truncated: bool,
}

fn search_field_error(pointer: &str, code: &str, detail: &str) -> Problem {
    Problem::new(ErrorCode::ValidationFailed)
        .detail(detail)
        .errors(vec![FieldIssue {
            pointer: pointer.to_string(),
            code: code.to_string(),
            detail: Some(detail.to_string()),
        }])
}

/// 缓存内全文检索：只扫本书已缓存的章节正文，不触发任何上游请求。
/// 与远程搜书（`POST /v1/searches`）无关；本地书不在检索范围。
#[utoipa::path(
    get,
    path = "/v1/books/{bookId}/cache-search",
    tag = "books",
    operation_id = "searchCachedContent",
    params(
        ("bookId" = String, Path, description = "书籍 id（book_<n>）"),
        ("q" = String, Query, description = "检索词，1..=100 字符", max_length = 100),
        ("limit" = Option<u32>, Query, description = "命中章节上限 1..=200，缺省 50", minimum = 1, maximum = 200),
    ),
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses(
        (status = 200, description = "按章聚合的命中与检索覆盖度", body = CachedSearchResponse),
        (status = 400, description = "查询参数类型非法", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "书籍不存在", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "q 为空/超长或 limit 越界", body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn search_cached_content(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
    V1Query(query): V1Query<CachedSearchQuery>,
) -> Result<Response, Problem> {
    let raw_query = query.q.unwrap_or_default();
    let term = raw_query.trim();
    if term.is_empty() {
        return Err(search_field_error("/q", "REQUIRED", "检索词不能为空"));
    }
    if term.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err(search_field_error(
            "/q",
            "TOO_LONG",
            "检索词最长 100 个字符",
        ));
    }
    let limit = query.limit.unwrap_or(DEFAULT_CACHED_SEARCH_LIMIT);
    if limit == 0 || limit > MAX_CACHED_SEARCH_LIMIT {
        return Err(search_field_error(
            "/limit",
            "RANGE",
            "limit 必须在 1..=200 之间",
        ));
    }
    crate::api::v1::ensure_book_registered(&state, &user.ns, &book_id).await?;
    let title_overrides = match crate::storage::db::repo::parse_book_id(&book_id) {
        Some(id) => state
            .chapter_title_override_repo
            .get_map(id)
            .await
            .map_err(Problem::from)?,
        None => Default::default(),
    };
    let outcome = state
        .book_service
        .search_cached_content(&user.ns, &book_id, term, limit as usize, &title_overrides)
        .await
        .map_err(Problem::from)?;
    let response = CachedSearchResponse {
        results: outcome
            .results
            .into_iter()
            .map(|hit| CachedSearchHitItem {
                chapter_index: hit.chapter_index,
                chapter_title: hit.chapter_title,
                snippets: hit.snippets,
                edited: hit.edited,
            })
            .collect(),
        cached_chapters: outcome.cached_chapters as u32,
        total_chapters: outcome.total_chapters as u32,
        truncated: outcome.truncated,
    };
    let body = serde_json::to_vec(&response).expect("cached search response serializes");
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        body,
    )
        .into_response())
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContentSearchHitItem {
    pub chapter_index: i32,
    pub chapter_title: String,
    /// 命中处片段，单章最多 3 条
    pub snippets: Vec<String>,
    /// 命中的章节当前显示的是编辑版/导入版
    pub edited: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContentSearchResponse {
    /// 结果来源：`bookSource`（书源全文检索，覆盖全书）或 `cache`（本地缓存检索）
    pub source: String,
    pub results: Vec<ContentSearchHitItem>,
    /// 书源报告的命中总数（通常是片段数）；缓存回退时省略
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = true)]
    pub total_matches: Option<i64>,
    /// 还有下一页：把 `nextCursor` 回传给 `cursor` 继续加载
    pub has_more: bool,
    /// 下一页游标（不透明字符串）；`hasMore=false` 时省略
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = true)]
    pub next_cursor: Option<String>,
    /// 书源检索失败、结果来自缓存回退（前端应替换而不是追加结果集）
    pub fallback: bool,
    /// 回退原因（直接展示给用户的提示文案）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = true)]
    pub notice: Option<String>,
    /// 仅缓存回退模式：实际参与检索的已缓存章节数
    pub cached_chapters: u32,
    /// 仅缓存回退模式：目录里的可检索章节总数
    pub total_chapters: u32,
}

/// 全书内容搜索：书源声明了 `ruleSearchContent` 时优先请求书源检索接口
/// （不需要先缓存全本），失败按退避重试 5 次后回退到本地缓存检索，并在
/// 响应里用 `fallback` / `notice` 明确提示结果可能不完整。
///
/// 分页：把上一页的 `nextCursor` 回传到 `cursor` 继续加载；`hasMore=false`
/// 表示到底。书源模式由书源 `nextOffset` 翻页，缓存模式按扫描下标翻页。
/// 与 `cache-search` 的区别：`cache-search` 只看已缓存章节、绝不触发上游。
#[utoipa::path(
    get,
    path = "/v1/books/{bookId}/content-search",
    tag = "books",
    operation_id = "searchBookContent",
    params(
        ("bookId" = String, Path, description = "书籍 id（book_<n>）"),
        ("q" = String, Query, description = "检索词，1..=100 字符", max_length = 100),
        ("limit" = Option<u32>, Query, description = "每页期望的命中章节数 1..=200，缺省 50", minimum = 1, maximum = 200),
        ("cursor" = Option<String>, Query, description = "上一页的 nextCursor；首页省略"),
    ),
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses(
        (status = 200, description = "命中与结果来源；书源失败时为缓存回退并带 fallback/notice", body = ContentSearchResponse),
        (status = 400, description = "查询参数类型非法", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "书籍不存在", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "q 为空/超长、limit 越界或 cursor 过长", body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn content_search(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
    V1Query(query): V1Query<ContentSearchQuery>,
) -> Result<Response, Problem> {
    let raw_query = query.q.unwrap_or_default();
    let term = raw_query.trim();
    if term.is_empty() {
        return Err(search_field_error("/q", "REQUIRED", "检索词不能为空"));
    }
    if term.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err(search_field_error(
            "/q",
            "TOO_LONG",
            "检索词最长 100 个字符",
        ));
    }
    let cursor = query
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if cursor
        .map(|value| value.chars().count() > MAX_SEARCH_CURSOR_CHARS)
        .unwrap_or(false)
    {
        return Err(search_field_error("/cursor", "TOO_LONG", "分页游标过长"));
    }
    let limit = query.limit.unwrap_or(DEFAULT_CACHED_SEARCH_LIMIT);
    if limit == 0 || limit > MAX_CACHED_SEARCH_LIMIT {
        return Err(search_field_error(
            "/limit",
            "RANGE",
            "limit 必须在 1..=200 之间",
        ));
    }
    let resolved = crate::api::handlers::book::resolve_book(&state, &user.ns, &book_id)
        .await
        .map_err(|error| match error {
            crate::error::error::AppError::NotFound(_) => {
                Problem::new(ErrorCode::BookNotFound).detail("书籍不存在")
            }
            other => Problem::from(other),
        })?;
    let title_overrides = match crate::storage::db::repo::parse_book_id(&book_id) {
        Some(id) => state
            .chapter_title_override_repo
            .get_map(id)
            .await
            .map_err(Problem::from)?,
        None => Default::default(),
    };
    let outcome = state
        .book_service
        .search_content(
            &user.ns,
            &book_id,
            &resolved.book_url,
            resolved.toc_url.as_deref(),
            &resolved.source,
            term,
            limit as usize,
            cursor,
            &title_overrides,
        )
        .await
        .map_err(Problem::from)?;
    let response = ContentSearchResponse {
        source: match outcome.source {
            crate::service::book_service::ContentSearchSource::BookSource => "bookSource",
            crate::service::book_service::ContentSearchSource::Cache => "cache",
        }
        .to_string(),
        results: outcome
            .results
            .into_iter()
            .map(|hit| ContentSearchHitItem {
                chapter_index: hit.chapter_index,
                chapter_title: hit.chapter_title,
                snippets: hit.snippets,
                edited: hit.edited,
            })
            .collect(),
        total_matches: outcome.total_matches,
        has_more: outcome.has_more,
        next_cursor: outcome.next_cursor,
        fallback: outcome.fallback,
        notice: outcome.notice,
        cached_chapters: outcome.cached_chapters as u32,
        total_chapters: outcome.total_chapters as u32,
    };
    let body = serde_json::to_vec(&response).expect("content search response serializes");
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        body,
    )
        .into_response())
}

/// 章节列表。
///
/// `refresh=true` 是用户显式刷新：上游失败直接 502，不回退旧登记表
/// （静默成功会掩盖书源已失效）；普通读才用旧目录兜底并标 `stale`。
#[utoipa::path(
    get,
    path = "/v1/books/{bookId}/chapters",
    tag = "books",
    operation_id = "listChapters",
    params(
        ("bookId" = String, Path, description = "书籍 id（book_<n>）"),
        ("cursor" = Option<String>, Query, description = "上一页的 nextCursor"),
        ("limit" = Option<u32>, Query, description = "页大小，默认 50，上限 200"),
        ("refresh" = Option<bool>, Query, description = "同步重抓目录（只对第一页生效）"),
        ("tocVersion" = Option<i64>, Query, description = "第一页的 tocVersion，续页回传用于检测目录快照已刷新"),
    ),
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses(
        (status = 200, description = "章节页（按 index 升序）", body = ChapterPage),
        (status = 304, description = "If-None-Match 命中，无 body"),
        (status = 400, description = "limit 超上限", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = "未登录或令牌失效", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "书籍不存在", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "目录已刷新（tocVersion 不匹配），客户端从第一页重拉", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "游标无法解码", body = Problem, content_type = "application/problem+json"),
        (status = 502, description = "上游失败；refresh=true 时不回退旧目录，如实报错", body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list_chapters(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
    V1Query(query): V1Query<ListChaptersQuery>,
    headers: HeaderMap,
) -> Result<Response, Problem> {
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
    if limit == 0 || limit > MAX_LIMIT {
        return Err(Problem::new(ErrorCode::MalformedRequest)
            .detail(format!("limit 必须在 1..={MAX_LIMIT} 之间")));
    }
    let after_index = match query.cursor.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(decode_cursor(raw)?),
        _ => None,
    };

    // 书籍不存在用精确码（通用 NOT_FOUND 兜底只服务未预期路径）
    let resolved = crate::api::handlers::book::resolve_book(&state, &user.ns, &book_id)
        .await
        .map_err(|error| match error {
            crate::error::error::AppError::NotFound(_) => {
                Problem::new(ErrorCode::BookNotFound).detail("书籍不存在")
            }
            other => Problem::from(other),
        })?;

    // refresh 与 /reader3 的 refresh=1 同语义：不读缓存，同步重抓后整表替换。
    // 只对第一页生效——分页中途重抓会让后续页与已返回页错位；失败时旧登记行
    // 保留（不做先删后抓），下一次普通读还能用。
    let refresh = query.refresh.unwrap_or(false) && after_index.is_none();
    let ChapterList {
        chapters,
        stale,
        complete,
        toc_version,
    } = load_chapters(
        &state,
        &user.ns,
        &book_id,
        &resolved,
        refresh,
        after_index.is_none(),
    )
    .await?;

    // 续页发现目录快照已被后台刷新替换：index 可能重新编号，继续按旧游标
    // 切片会在接缝处重复/漏章。让客户端从第一页重拉一次。
    if after_index.is_some() {
        if let Some(sent_version) = query.toc_version {
            if toc_version != Some(sent_version) {
                return Err(
                    Problem::new(ErrorCode::StaleCursor).detail("目录已刷新，请从第一页重新拉取")
                );
            }
        }
    }

    // 标题覆盖层：读取时叠加，titleOverridden 显式标注
    let override_map = match crate::storage::db::repo::parse_book_id(&book_id) {
        Some(id) => state
            .chapter_title_override_repo
            .get_map(id)
            .await
            .unwrap_or_default(),
        None => Default::default(),
    };

    let mut items: Vec<ChapterItem> = Vec::with_capacity(chapters.len());
    for chapter in &chapters {
        let overridden = override_map.get(&chapter.url).cloned();
        items.push(ChapterItem {
            index: chapter.index,
            title: overridden.clone().unwrap_or_else(|| chapter.title.clone()),
            url: chapter.url.clone(),
            title_overridden: overridden.is_some(),
            is_vip: chapter.is_vip,
            is_pay: chapter.is_pay,
            is_volume: chapter.is_volume,
            volume: chapter.volume.clone(),
            word_count: chapter.word_count.clone(),
        });
    }
    let total = items.len() as u32;
    if let Some(after) = after_index {
        items.retain(|item| item.index > after);
    }
    let has_more = items.len() as u32 > limit;
    items.truncate(limit as usize);
    let next_cursor = has_more
        .then(|| items.last().map(|last| encode_cursor(last.index)))
        .flatten();

    let page = ChapterPage {
        items,
        next_cursor,
        total: Some(total),
        stale,
        complete,
        toc_version,
    };
    let body = serde_json::to_vec(&page).expect("chapter page serializes");
    let etag = crate::api::etag::strong_etag(&body);
    let mut response = if if_none_match_matches(headers.get(header::IF_NONE_MATCH), &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, "application/json")], body).into_response()
    };
    response.headers_mut().insert(header::ETAG, etag);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok(response)
}

/// 一次目录读取的结果：章节列表 + 新鲜度/完整性/快照令牌（随响应原样下发）。
struct ChapterList {
    chapters: Vec<BookChapter>,
    /// 登记表已过 TTL：本次用旧目录兜底，后台正在刷新
    stale: bool,
    /// 目录是否抓全（false = 只登记了部分章节）
    complete: bool,
    /// 目录快照令牌（`book_toc_state.fetched_at`）；本地书为 None
    toc_version: Option<i64>,
}

async fn load_chapters(
    state: &AppState,
    user_ns: &str,
    book_id: &str,
    resolved: &crate::api::handlers::book::ResolvedBook,
    refresh: bool,
    first_page: bool,
) -> Result<ChapterList, Problem> {
    use crate::service::local_epub_book::is_local_epub_url;
    use crate::service::local_txt_book::is_local_txt_url;

    // 本地书：目录由文件确定性生成，直接经本地服务按 index 取章（不写登记表）
    if is_local_txt_url(&resolved.book_url) {
        let chapters = state
            .local_txt_book_service
            .get_chapter_list(user_ns, &resolved.book_url)
            .await
            .map_err(Problem::from)?;
        return Ok(ChapterList {
            chapters,
            stale: false,
            complete: true,
            toc_version: None,
        });
    }
    if is_local_epub_url(&resolved.book_url) {
        let chapters = state
            .local_epub_book_service
            .get_chapter_list(user_ns, &resolved.book_url)
            .await
            .map_err(Problem::from)?;
        return Ok(ChapterList {
            chapters,
            stale: false,
            complete: true,
            toc_version: None,
        });
    }

    // 网络书：登记表优先；**过期不阻塞**——先返回旧目录（stale=true）并拉起
    // 后台刷新（stale-while-revalidate），只有 refresh=true 才同步重抓。
    // 这样 TTL 过期不会把开书变成「串行抓全部分页」（慢源上开书要等上界未知
    // 的往返），上游挂掉也还能读旧目录，而不是抱着上千章登记行报错。
    // 分页续页只读裸登记行，避免翻页途中重抓把已返回页的 index 打乱。
    if !refresh {
        // 裸登记行读取（不看 TTL）：TTL 过期由下面的 stale 标记 + 后台刷新处理
        let cached = state
            .book_service
            .load_chapter_list_cache(user_ns, book_id)
            .await;
        if let Some(list) = cached.map_err(Problem::from)? {
            if !list.is_empty() {
                let toc_state = state
                    .book_service
                    .get_toc_state(book_id)
                    .await
                    .map_err(Problem::from)?;
                let (complete, fresh, fetched_at) = match toc_state {
                    Some(row) => (
                        row.complete,
                        crate::service::book_service::BookService::toc_state_is_fresh(
                            row.complete,
                            row.fetched_at,
                        ),
                        row.fetched_at,
                    ),
                    // 有登记行却没有状态行（移出书架/清缓存后）：按过期处理，
                    // 旧目录照常服务，后台重新抓取
                    None => (false, false, 0),
                };
                if !fresh && first_page {
                    spawn_toc_refresh(state, user_ns, book_id, resolved);
                }
                return Ok(ChapterList {
                    chapters: list,
                    stale: !fresh,
                    complete,
                    toc_version: Some(fetched_at),
                });
            }
        }
    }

    let toc_url = resolve_toc_url(state, user_ns, book_id, resolved).await?;
    let chapters = state
        .book_service
        .get_chapter_list_with_cache(user_ns, book_id, &resolved.source, &toc_url, refresh)
        .await
        .map_err(Problem::from)?;
    // 刚抓完的状态由 store_chapter_list 写入；截断/未完成会落 complete=false
    let toc_state = state
        .book_service
        .get_toc_state(book_id)
        .await
        .map_err(Problem::from)?;
    let complete = toc_state.map(|row| row.complete).unwrap_or(false);
    let toc_version = Some(toc_state.map(|row| row.fetched_at).unwrap_or(0));
    Ok(ChapterList {
        chapters,
        stale: false,
        complete,
        toc_version,
    })
}

/// 目录地址：登记表 > 书籍详情（详情缓存按 bookId，顺带回填 toc_url）> book_url。
async fn resolve_toc_url(
    state: &AppState,
    user_ns: &str,
    book_id: &str,
    resolved: &crate::api::handlers::book::ResolvedBook,
) -> Result<String, Problem> {
    let toc_url = match resolved
        .toc_url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        Some(toc_url) => toc_url.to_string(),
        None => state
            .book_service
            .get_book_info(
                user_ns,
                book_id,
                &resolved.source,
                &resolved.book_url,
                false,
            )
            .await
            .map_err(Problem::from)?
            .toc_url
            .unwrap_or_else(|| resolved.book_url.clone()),
    };
    Ok(crate::util::text::repair_encoded_url(&toc_url))
}

/// 过期登记表的后台刷新（single-flight）：与 `/reader3` 的后台补全共用
/// `try_begin_toc_fill` 守卫，同一本书同一时刻只跑一个。失败只记日志——
/// 请求已经拿到旧目录，下一次读取会在 TTL 仍过期时再次尝试。
fn spawn_toc_refresh(
    state: &AppState,
    user_ns: &str,
    book_id: &str,
    resolved: &crate::api::handlers::book::ResolvedBook,
) {
    let Some(guard) = state.book_service.try_begin_toc_fill(user_ns, book_id) else {
        return;
    };
    let state = state.clone();
    let user_ns = user_ns.to_string();
    let book_id = book_id.to_string();
    let resolved = resolved.clone();
    tokio::spawn(async move {
        let _guard = guard;
        let toc_url = match resolve_toc_url(&state, &user_ns, &book_id, &resolved).await {
            Ok(toc_url) => toc_url,
            Err(error) => {
                tracing::warn!(?error, book_id, "目录后台刷新解析 tocUrl 失败");
                return;
            }
        };
        match state
            .book_service
            .refresh_chapter_list_if_current(
                &user_ns,
                &book_id,
                &resolved.book_url,
                &resolved.source,
                &toc_url,
            )
            .await
        {
            Ok(true) => {}
            // 抓取期间换源/改绑：旧源的整表结果丢弃，不能覆盖新源目录
            Ok(false) => tracing::warn!(book_id, "目录刷新期间书籍已换源，丢弃旧源结果"),
            Err(error) => {
                tracing::warn!(%error, book_id, "目录后台刷新失败，继续服务旧登记表")
            }
        }
    });
}

/// 全书 TXT 导出（attachment）：各章正文取「当前选择的版本」，与阅读页显示
/// 一致（用户选择 > 最近用户版本 > 最新上游），编辑过的章导出编辑版。
///
/// 只读既有数据，不触发任何上游正文请求：网络书池未命中的章写占位行
/// （可先跑预下载任务补齐）；本地书池未命中的章回退本地文件内容。
/// 目录用登记表裸读（书源被删也能导出已缓存内容），登记表为空时才走
/// 目录抓取路径（本地书是确定性目录，网络书需要书源）。
#[utoipa::path(
    get,
    path = "/v1/books/{bookId}/export-txt",
    tag = "books",
    operation_id = "exportBookTxt",
    params(("bookId" = String, Path, description = "书籍 id（book_<n>）")),
    security(("cookieAuth" = []), ("bearerAuth" = [])),
    responses(
        (status = 200, description = "整本 TXT 文本（attachment，UTF-8）", content_type = "text/plain"),
        (status = 404, description = "书籍不存在", body = Problem, content_type = "application/problem+json"),
        (status = 400, description = "目录为空或没有可用正文", body = Problem, content_type = "application/problem+json"),
        (status = 502, description = "登记表为空且目录抓取失败", body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn export_book_txt(
    State(state): State<AppState>,
    V1User(user): V1User,
    Path(book_id): Path<String>,
) -> Result<Response, Problem> {
    // 登记表行：书名/作者进 TXT 头部，book_url 识别本地书
    let book = state
        .book_service
        .book_repo()
        .get(&user.ns, &book_id)
        .await
        .map_err(Problem::from)?
        .ok_or_else(|| Problem::new(ErrorCode::BookNotFound).detail("书籍不存在"))?;

    let chapters = match state
        .book_service
        .load_chapter_list_cache(&user.ns, &book_id)
        .await
        .map_err(Problem::from)?
    {
        Some(list) if !list.is_empty() => list,
        // 登记表为空：本地书走确定性目录；网络书抓一次目录（需要书源）
        _ => {
            let resolved = crate::api::handlers::book::resolve_book(&state, &user.ns, &book_id)
                .await
                .map_err(|error| match error {
                    crate::error::error::AppError::NotFound(detail) => {
                        Problem::new(crate::api::problem::ErrorCode::SourceNotFound)
                            .detail(format!("无法抓取目录：{detail}"))
                    }
                    other => Problem::from(other),
                })?;
            load_chapters(&state, &user.ns, &book_id, &resolved, false, true)
                .await?
                .chapters
        }
    };

    // 标题覆盖层（用户改名）与目录一致
    let title_overrides = match crate::storage::db::repo::parse_book_id(&book_id) {
        Some(id) => state
            .chapter_title_override_repo
            .get_map(id)
            .await
            .map_err(Problem::from)?,
        None => Default::default(),
    };
    let outcome = state
        .book_export_service
        .export_txt(&user.ns, &book, &chapters, &title_overrides)
        .await
        .map_err(Problem::from)?;

    let filename = format!("{}.txt", outcome.file_name);
    let ascii_fallback = if filename.is_ascii() {
        filename.clone()
    } else {
        "book-export.txt".to_string()
    };
    let disposition = format!(
        "attachment; filename=\"{ascii_fallback}\"; filename*=UTF-8''{}",
        crate::util::text::percent_encode_utf8(&filename)
    );
    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "text/plain; charset=utf-8".to_string(),
            ),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        outcome.body,
    )
        .into_response())
}
