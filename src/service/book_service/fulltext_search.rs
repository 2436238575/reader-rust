//! 书内全文搜索：优先走书源检索接口，失败时退避重试并回退缓存检索。
//!
//! 书源声明了 `ruleSearchContent` 时，全书搜索先请求书源提供的检索接口
//! （不需要先缓存全本）；接口失败（网络、上游状态码、`isSuccess=false`）
//! 按 100ms 起步的指数退避重试 5 次，仍失败才回退到
//! [`BookService::search_cached_content`]，并在响应里带 `fallback` + `notice`
//! 让前端明确提示「结果可能不完整」。
//!
//! 结果按页返回：书源模式把 `nextOffsetRule` 求出的游标回传给
//! `{{nextOffset}}`；缓存模式用有效版本清单的扫描下标。前端「加载更多」
//! 追加下一页，不在单页里截断。
//!
//! 书源返回的是章节地址 / 标题，服务层负责映射回目录的 `chapterIndex`
//! （对外身份只有 index）。映射不到的命中会被丢弃（通常是目录未加载或
//! 书源给的章节地址与目录不一致）。

use super::BookService;
use crate::error::error::AppError;
use crate::model::book_chapter::BookChapter;
use crate::model::book_source::BookSource;
use crate::model::content_search::{SourceSearchHit, SourceSearchPage};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// 单次请求失败后的重试次数（首次 + 5 次重试）。
const MAX_SOURCE_RETRIES: usize = 5;
/// 退避起点：100ms，逐次翻倍，单次最多 2s（总计约 3.1s）。
const RETRY_BASE_DELAY: Duration = Duration::from_millis(100);
const RETRY_MAX_DELAY: Duration = Duration::from_secs(2);
/// 每章预估片段数：只用于把「每页章节数」换算成书源的 `count`（片段数）。
/// 实际返回多少条就展示多少条，不再按章截断。
const SNIPPETS_PER_CHAPTER_HINT: usize = 3;
/// 向书源请求的片段上限：书源通常按片段计数而不是章数。
const MAX_SOURCE_SNIPPETS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentSearchSource {
    /// 命中来自书源的检索接口（覆盖全书，不要求已缓存）。
    BookSource,
    /// 命中来自本地已缓存章节的检索。
    Cache,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSearchHit {
    pub chapter_index: i32,
    pub chapter_title: String,
    pub snippets: Vec<String>,
    /// 命中的章节当前显示的是编辑版/导入版（前端标「已编辑」）
    pub edited: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSearchOutcome {
    pub source: ContentSearchSource,
    pub results: Vec<ContentSearchHit>,
    /// 书源报告的命中总数（片段数）；缓存回退时为 None
    pub total_matches: Option<i64>,
    /// 还有下一页（`next_cursor` 不为空）
    pub has_more: bool,
    /// 下一页游标：书源模式是书源的 `nextOffset`，缓存模式是扫描下标
    pub next_cursor: Option<String>,
    /// 书源检索失败、结果来自缓存回退
    pub fallback: bool,
    /// 回退原因（面向用户的提示文案），未回退时为 None
    pub notice: Option<String>,
    /// 仅缓存回退模式：本页实际参与检索的已缓存章节数
    pub cached_chapters: usize,
    /// 仅缓存回退模式：目录里的可检索章节总数
    pub total_chapters: usize,
}

fn retry_delay(attempt: usize) -> Duration {
    let factor = 1u64 << attempt.saturating_sub(1).min(10);
    (RETRY_BASE_DELAY * factor as u32).min(RETRY_MAX_DELAY)
}

/// 从书籍地址里提取上游书籍 id：查询参数 `book_id` / `bookId`。
///
/// 全文搜索接口通常要的是上游 id 而不是本站的 `book_<n>`；书源规则也可以
/// 直接用 `{{bookUrl}}` 自行解析，这个上下文键只是常见写法的便利。
fn extract_source_book_id(book_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(book_url) else {
        return String::new();
    };
    parsed
        .query_pairs()
        .find(|(key, _)| matches!(key.as_ref(), "book_id" | "bookId"))
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

/// 书源响应顶层的 `isSuccess=false`：HTTP 200 但接口自报失败。
fn source_reports_failure(body: &str) -> bool {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("isSuccess").and_then(Value::as_bool))
        == Some(false)
}

/// 缓存检索的游标是有效版本清单的下标（十进制字符串）；空表示首页。
fn parse_cache_cursor(cursor: Option<&str>) -> Result<usize, AppError> {
    match cursor {
        None => Ok(0),
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .map_err(|_| AppError::BadRequest("分页游标无效".to_string())),
    }
}

impl BookService {
    /// 全书内容搜索：书源支持时优先请求书源，失败退避重试后回退缓存。
    ///
    /// `cursor` 是上一页返回的 `nextCursor`（首页为空）。书源模式的游标原样
    /// 传给 `{{nextOffset}}`；缓存模式的游标是扫描下标。回退到缓存时游标
    /// 重置到 0（结果集整体换成缓存结果，前端的 `fallback` 分支会替换列表）。
    #[allow(clippy::too_many_arguments)]
    pub async fn search_content(
        &self,
        user_ns: &str,
        book_id: &str,
        book_url: &str,
        toc_url: Option<&str>,
        source: &BookSource,
        query: &str,
        limit: usize,
        cursor: Option<&str>,
        title_overrides: &HashMap<String, String>,
    ) -> Result<ContentSearchOutcome, AppError> {
        let cursor = cursor.map(str::trim).filter(|value| !value.is_empty());
        if !self.parser.has_search_content_rule(source) {
            let start_offset = parse_cache_cursor(cursor)?;
            return self
                .cached_content_search(
                    user_ns,
                    book_id,
                    query,
                    limit,
                    start_offset,
                    title_overrides,
                    None,
                )
                .await;
        }

        let page = match self
            .source_content_search_with_retry(
                user_ns,
                book_url,
                source,
                query,
                limit,
                cursor.unwrap_or("0"),
            )
            .await
        {
            Ok(page) => page,
            Err(err) => {
                let message = err.client_message();
                tracing::warn!(
                    "书源全文搜索失败，回退缓存检索（book_id={book_id}, source={}）: {message}",
                    source.book_source_name
                );
                let notice =
                    format!("书源全文搜索失败：{message}；已回退到本地缓存检索，结果可能不完整");
                return self
                    .cached_content_search(
                        user_ns,
                        book_id,
                        query,
                        limit,
                        0,
                        title_overrides,
                        Some(notice),
                    )
                    .await;
            }
        };

        let (chapters, results, unmatched) = match self
            .map_source_search_page(
                user_ns,
                book_id,
                book_url,
                toc_url,
                source,
                &page,
                title_overrides,
            )
            .await
        {
            Ok(mapped) => mapped,
            Err(err) => return Err(err),
        };
        if results.is_empty() && !page.hits.is_empty() {
            // 有命中却一章都定位不到：多半是目录还没加载/抓取失败。继续返回
            // 空结果会让人以为全书没有这个词，改走缓存并明确提示。
            tracing::warn!(
                "书源全文搜索命中 {} 章但无法映射到目录（book_id={book_id}，未匹配 {unmatched} 条）",
                page.hits.len()
            );
            let notice = format!(
                "书源全文搜索命中 {} 条，但无法定位到目录章节（目录可能未加载），已回退到本地缓存检索",
                page.hits.len()
            );
            return self
                .cached_content_search(
                    user_ns,
                    book_id,
                    query,
                    limit,
                    0,
                    title_overrides,
                    Some(notice),
                )
                .await;
        }
        // 有 nextOffsetRule 时还要求书源说「还有更多」；没配 hasMoreRule 时
        // 只能以游标存在为准。声明还有更多但没给游标就只能停在当前页。
        let declares_has_more = source
            .rule_search_content
            .as_ref()
            .and_then(|rule| rule.has_more_rule.as_deref())
            .map(|rule| !rule.trim().is_empty())
            .unwrap_or(false);
        // 游标没前进（书源忽略了分页参数或规则写错参数名）就停止，
        // 否则前端会一直「加载更多」拿到同一页。
        let repeated_cursor = page
            .next_offset
            .as_deref()
            .map(|next| next == cursor.unwrap_or("0"))
            .unwrap_or(false);
        if repeated_cursor {
            tracing::warn!(
                "书源全文搜索返回了未前进的游标 {cursor:?}，停止翻页（{}）",
                source.book_source_name
            );
        }
        let has_more =
            !repeated_cursor && page.next_offset.is_some() && (!declares_has_more || page.has_more);
        if page.has_more && page.next_offset.is_none() {
            tracing::warn!(
                "书源全文搜索声明还有更多命中，但没有 nextOffsetRule，无法继续翻页（{}）",
                source.book_source_name
            );
        }
        let next_cursor = if has_more { page.next_offset } else { None };
        Ok(ContentSearchOutcome {
            source: ContentSearchSource::BookSource,
            results,
            total_matches: page.total,
            has_more: next_cursor.is_some(),
            next_cursor,
            fallback: false,
            notice: None,
            cached_chapters: 0,
            total_chapters: chapters,
        })
    }

    /// 书源检索 + 退避重试。只有「请求/解析」失败会重试；映射回目录的
    /// DB 错误不在重试范围（重试解决不了）。
    async fn source_content_search_with_retry(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        query: &str,
        limit: usize,
        cursor: &str,
    ) -> Result<SourceSearchPage, AppError> {
        let mut last_error: Option<AppError> = None;
        for attempt in 0..=MAX_SOURCE_RETRIES {
            if attempt > 0 {
                tokio::time::sleep(retry_delay(attempt)).await;
            }
            match self
                .try_source_content_search(user_ns, book_url, source, query, limit, cursor)
                .await
            {
                Ok(page) => return Ok(page),
                Err(err) => {
                    tracing::warn!(
                        "书源全文搜索第 {}/{} 次失败（{}）: {}",
                        attempt + 1,
                        MAX_SOURCE_RETRIES + 1,
                        source.book_source_name,
                        err.client_message()
                    );
                    last_error = Some(err);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| AppError::Internal(anyhow::anyhow!("书源全文搜索未执行"))))
    }

    async fn try_source_content_search(
        &self,
        user_ns: &str,
        book_url: &str,
        source: &BookSource,
        query: &str,
        limit: usize,
        cursor: &str,
    ) -> Result<SourceSearchPage, AppError> {
        let source_book_id = extract_source_book_id(book_url);
        let book_ctx = json!({
            "bookUrl": book_url,
            "bookId": &source_book_id,
            "bookSourceUrl": source.book_source_url,
        });
        let mut ctx = HashMap::new();
        ctx.insert("key".to_string(), query.to_string());
        ctx.insert("page".to_string(), "1".to_string());
        // 书源一般按「片段数」限制返回量；章数与片段数不是 1:1
        let count = limit
            .saturating_mul(SNIPPETS_PER_CHAPTER_HINT)
            .clamp(1, MAX_SOURCE_SNIPPETS);
        ctx.insert("count".to_string(), count.to_string());
        ctx.insert("nextOffset".to_string(), cursor.to_string());
        ctx.insert("bookUrl".to_string(), book_url.to_string());
        ctx.insert("bookId".to_string(), source_book_id);
        ctx.insert("bookSourceUrl".to_string(), source.book_source_url.clone());
        let book_ctx_text = serde_json::to_string(&book_ctx).unwrap_or_default();
        let url = self
            .parse_body_blocking(
                user_ns,
                source,
                &book_ctx_text,
                &source.book_source_url,
                &ctx,
                |p, s, body, base, ctx| {
                    let value: Value = serde_json::from_str(body).unwrap_or_default();
                    p.search_content_url(s, &value, base, ctx)
                },
            )
            .await?
            .ok_or_else(|| AppError::BadRequest("书源的全文搜索地址解析失败".to_string()))?;
        let res = self
            .fetch_source_url_with_key(user_ns, source, &url, &source.book_source_url, query, 1)
            .await?;
        if source_reports_failure(&res.body) {
            return Err(AppError::Upstream {
                status: res.status,
                message: "书源全文搜索接口返回失败".to_string(),
            });
        }
        let page = self
            .parse_response_blocking(user_ns, source, &res, |p, s, body, _url| {
                p.search_content_results(s, body, &s.book_source_url)
            })
            .await?;
        Ok(page)
    }

    /// 把书源命中映射回目录：优先按章节地址，地址缺失时按章节标题精确匹配。
    /// 返回（目录章节总数, 命中列表, 无法定位的条数）。
    ///
    /// 不按 `limit` 截断：书源一页的命中已由它的 `count` 参数限定，本页能
    /// 映射多少章就返回多少；真正的分页由书源 `nextOffset` 负责。
    #[allow(clippy::too_many_arguments)]
    async fn map_source_search_page(
        &self,
        user_ns: &str,
        book_id: &str,
        book_url: &str,
        toc_url: Option<&str>,
        source: &BookSource,
        page: &SourceSearchPage,
        title_overrides: &HashMap<String, String>,
    ) -> Result<(usize, Vec<ContentSearchHit>, usize), AppError> {
        let chapters = self
            .load_chapters_for_mapping(user_ns, book_id, book_url, toc_url, source)
            .await?;
        let total_chapters = chapters
            .iter()
            .filter(|chapter| !chapter.is_volume && !chapter.url.is_empty())
            .count();
        let by_url: HashMap<&str, &BookChapter> = chapters
            .iter()
            .filter(|chapter| !chapter.is_volume && !chapter.url.is_empty())
            .map(|chapter| (chapter.url.as_str(), chapter))
            .collect();
        let by_title: HashMap<&str, &BookChapter> = chapters
            .iter()
            .filter(|chapter| !chapter.is_volume && !chapter.title.trim().is_empty())
            .map(|chapter| (chapter.title.trim(), chapter))
            .collect();
        // 命中内容来自编辑版/导入版：与缓存检索同口径，前端标「已编辑」
        let edited_urls: HashSet<String> = self
            .content
            .list_effective_versions(user_ns, book_id)
            .await
            .map(|versions| {
                versions
                    .into_iter()
                    .filter(|version| version.kind != "upstream")
                    .map(|version| version.chapter_url)
                    .collect()
            })
            .unwrap_or_default();

        let mut results: Vec<ContentSearchHit> = Vec::new();
        let mut positions: HashMap<i32, usize> = HashMap::new();
        let mut unmatched = 0usize;
        for hit in &page.hits {
            let chapter = match self.resolve_source_hit(hit, &by_url, &by_title) {
                Some(chapter) => chapter,
                None => {
                    unmatched += 1;
                    continue;
                }
            };
            let chapter_title = title_overrides
                .get(&chapter.url)
                .cloned()
                .unwrap_or_else(|| chapter.title.clone());
            let edited = edited_urls.contains(&chapter.url);
            if let Some(&position) = positions.get(&chapter.index) {
                results[position]
                    .snippets
                    .extend(hit.snippets.iter().cloned());
            } else {
                positions.insert(chapter.index, results.len());
                results.push(ContentSearchHit {
                    chapter_index: chapter.index,
                    chapter_title,
                    snippets: hit.snippets.clone(),
                    edited,
                });
            }
        }
        results.sort_by_key(|hit| hit.chapter_index);
        Ok((total_chapters, results, unmatched))
    }

    fn resolve_source_hit<'a>(
        &self,
        hit: &SourceSearchHit,
        by_url: &HashMap<&str, &'a BookChapter>,
        by_title: &HashMap<&str, &'a BookChapter>,
    ) -> Option<&'a BookChapter> {
        if !hit.chapter_url.is_empty() {
            if let Some(chapter) = by_url.get(hit.chapter_url.as_str()) {
                return Some(chapter);
            }
        }
        let title = hit.chapter_title.trim();
        if !title.is_empty() {
            if let Some(chapter) = by_title.get(title) {
                return Some(chapter);
            }
        }
        None
    }

    /// 映射用的目录：登记表优先；为空时尝试抓一次目录（不阻塞搜索的
    /// 主链路——抓取失败退回空目录，由调用方转缓存回退）。
    async fn load_chapters_for_mapping(
        &self,
        user_ns: &str,
        book_id: &str,
        book_url: &str,
        toc_url: Option<&str>,
        source: &BookSource,
    ) -> Result<Vec<BookChapter>, AppError> {
        let chapters = self
            .load_chapter_list_cache(user_ns, book_id)
            .await?
            .unwrap_or_default();
        if !chapters.is_empty() {
            return Ok(chapters);
        }
        let toc_url = match toc_url.map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) => url.to_string(),
            None => self
                .get_book_info(user_ns, book_id, source, book_url, false)
                .await
                .ok()
                .and_then(|book| book.toc_url)
                .unwrap_or_default(),
        };
        if toc_url.is_empty() {
            return Ok(chapters);
        }
        Ok(self
            .get_chapter_list(user_ns, book_id, source, &toc_url)
            .await
            .unwrap_or_default())
    }

    /// 缓存检索回退/首选：`notice` 非空时标记 `fallback=true` 并原样透传提示。
    /// `start_offset` 是缓存分页游标（首页 0）。
    #[allow(clippy::too_many_arguments)]
    async fn cached_content_search(
        &self,
        user_ns: &str,
        book_id: &str,
        query: &str,
        limit: usize,
        start_offset: usize,
        title_overrides: &HashMap<String, String>,
        notice: Option<String>,
    ) -> Result<ContentSearchOutcome, AppError> {
        let outcome = self
            .search_cached_content_page(
                user_ns,
                book_id,
                query,
                limit,
                title_overrides,
                start_offset,
            )
            .await?;
        let next_cursor = outcome.next_offset.map(|offset| offset.to_string());
        Ok(ContentSearchOutcome {
            source: ContentSearchSource::Cache,
            results: outcome
                .results
                .into_iter()
                .map(|hit| ContentSearchHit {
                    chapter_index: hit.chapter_index,
                    chapter_title: hit.chapter_title,
                    snippets: hit.snippets,
                    edited: hit.edited,
                })
                .collect(),
            total_matches: None,
            has_more: next_cursor.is_some(),
            next_cursor,
            fallback: notice.is_some(),
            notice,
            cached_chapters: outcome.cached_chapters,
            total_chapters: outcome.total_chapters,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_source_book_id, retry_delay, source_reports_failure};

    #[test]
    fn extracts_source_book_id_from_query_params() {
        assert_eq!(
            extract_source_book_id("http://host/info?book_id=7406592861791063064"),
            "7406592861791063064"
        );
        assert_eq!(
            extract_source_book_id("http://host/info?bookId=42&x=1"),
            "42"
        );
        assert_eq!(extract_source_book_id("http://host/info?id=42"), "");
    }

    #[test]
    fn detects_envelope_failure() {
        assert!(source_reports_failure(
            r#"{"isSuccess":false,"errorMsg":"x"}"#
        ));
        assert!(!source_reports_failure(r#"{"isSuccess":true}"#));
        assert!(!source_reports_failure("not json"));
    }

    #[test]
    fn retry_backoff_grows_and_caps() {
        assert_eq!(retry_delay(1).as_millis(), 100);
        assert_eq!(retry_delay(2).as_millis(), 200);
        assert_eq!(retry_delay(3).as_millis(), 400);
        assert_eq!(retry_delay(4).as_millis(), 800);
        assert_eq!(retry_delay(5).as_millis(), 1600);
        assert_eq!(retry_delay(6).as_millis(), 2000);
    }
}
