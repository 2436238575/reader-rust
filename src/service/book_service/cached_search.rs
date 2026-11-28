//! 缓存内全文检索：只扫已缓存章节的正文（可再生数据），不触发任何上游请求。
//!
//! `search_cached_content_page` 逐批推进：async 侧做预算检查与正文加载（DB 读），
//! 剥标签 + 正则命中 + 摘要构建的 CPU 段整批移交 blocking 线程
//! （`scan_content_batch`）。资源预算：单页最多扫 5000 章 / 50MB / 10 秒；
//! 还有未扫章节时返回 `next_offset`，调用方可以继续翻页。全书检索并发由
//! `CACHED_SEARCH_PERMITS` 闸门限到 2 个。

use super::BookService;
use crate::error::error::AppError;
use crate::storage::db::content_repo::EffectiveVersionRow;
use std::collections::HashMap;
use std::sync::Arc;

/// 单章的命中摘要数上限：一章命中太多时前三条足够判断要不要跳过去。
const MAX_SNIPPETS_PER_CHAPTER: usize = 3;

/// 一批已加载正文的 CPU 检索段（剥标签 + 正则命中 + 摘要构建），
/// 由 `search_cached_content_page` 整批移交 blocking 线程执行。
///
/// 命中按章顺序追加；`limit_global_position` 是命中限额停下的章节在**整个
/// 有效版本清单**里的位置（未达限额为 None），`examined` 是本批实际过了
/// 一遍的章节数（供调用方把「加载了但没来得及检索」的章节从 cached_chapters
/// 里扣掉）。
struct BatchScanOutcome {
    hits: Vec<CachedSearchHit>,
    limit_global_position: Option<usize>,
    examined: usize,
}

fn scan_content_batch(
    batch: Vec<(usize, EffectiveVersionRow, String)>,
    re: Arc<regex::Regex>,
    chapter_meta: Arc<HashMap<String, (i32, String)>>,
    hit_budget: usize,
) -> BatchScanOutcome {
    let mut hits = Vec::new();
    let total = batch.len();
    for (i, (position, version, body)) in batch.into_iter().enumerate() {
        // 正文可能是 HTML：剥掉标签再匹配，摘要才不带尖括号
        let text = crate::util::text::strip_html_tags(&body);
        let mut snippets = Vec::new();
        for m in re.find_iter(&text) {
            snippets.push(build_search_snippet(&text, m.start(), m.end()));
            if snippets.len() >= MAX_SNIPPETS_PER_CHAPTER {
                break;
            }
        }
        if snippets.is_empty() {
            continue;
        }
        // 目录是章节标题/序号的最新快照；版本里的快照可能停在抓取那一刻。
        let (chapter_index, chapter_title) = chapter_meta
            .get(version.chapter_url.as_str())
            .cloned()
            .unwrap_or_else(|| (version.chapter_index, version.chapter_title.clone()));
        hits.push(CachedSearchHit {
            chapter_index,
            chapter_title,
            chapter_url: version.chapter_url.clone(),
            snippets,
            edited: version.kind != "upstream",
        });
        if hits.len() >= hit_budget {
            return BatchScanOutcome {
                hits,
                limit_global_position: Some(position),
                examined: i + 1,
            };
        }
    }
    BatchScanOutcome {
        hits,
        limit_global_position: None,
        examined: total,
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedSearchHit {
    pub chapter_index: i32,
    pub chapter_title: String,
    pub chapter_url: String,
    pub snippets: Vec<String>,
    /// 命中内容来自编辑版（而非上游缓存）：前端在条目上标「已编辑」
    pub edited: bool,
}

/// 全书缓存检索的并发闸门：一次检索读入上限 50MB，无闸门时并发请求
/// 线性放大内存占用。单用户场景 2 个并发足够（阅读器搜索 + 重试）。
static CACHED_SEARCH_PERMITS: once_cell::sync::Lazy<tokio::sync::Semaphore> =
    once_cell::sync::Lazy::new(|| tokio::sync::Semaphore::new(2));

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedSearchOutcome {
    pub results: Vec<CachedSearchHit>,
    /// 实际参与检索（有正文缓存文件）的章节数
    pub cached_chapters: usize,
    /// 目录里的可检索章节总数（不含分卷行与无 URL 章）
    pub total_chapters: usize,
    /// 命中达到上限被截断：后面可能还有结果
    pub truncated: bool,
}

/// 分页形态的缓存检索结果：`next_offset` 是继续扫描的游标（有效版本清单
/// 里的下标），为空表示已经扫到全书末尾。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedSearchPageOutcome {
    pub results: Vec<CachedSearchHit>,
    /// 本页实际参与检索（有正文缓存文件）的章节数
    pub cached_chapters: usize,
    /// 目录里的可检索章节总数（不含分卷行与无 URL 章）
    pub total_chapters: usize,
    pub next_offset: Option<usize>,
}

impl CachedSearchPageOutcome {
    pub fn has_more(&self) -> bool {
        self.next_offset.is_some()
    }
}

/// 命中处前后各取约 40 字符做摘要（按 char 边界切，不劈开多字节字符）。
fn build_search_snippet(text: &str, match_start: usize, match_end: usize) -> String {
    const CTX_CHARS: usize = 40;
    let start = text[..match_start]
        .char_indices()
        .rev()
        .take(CTX_CHARS)
        .last()
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end = text[match_end..]
        .char_indices()
        .take(CTX_CHARS)
        .last()
        .map(|(i, c)| match_end + i + c.len_utf8())
        .unwrap_or(text.len());
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.push_str(text[start..end].trim());
    if end < text.len() {
        snippet.push('…');
    }
    snippet
}

impl BookService {
    /// 缓存内全文检索：只扫已缓存章节的正文文件（可再生数据），不触发任何
    /// 上游请求。本地书不走这套缓存，自然不在检索范围。`query` 是纯文本
    /// 子串匹配（大小写不敏感），不做正则语法——用户输错正则不该炸掉搜索。
    ///
    /// 这是「第一页」入口（旧 `/reader3` 与 `/v1 .../cache-search` 用）：
    /// 命中达到上限或扫描预算用尽时 `truncated = true`。需要继续翻页时走
    /// [`Self::search_cached_content_page`]。
    pub async fn search_cached_content(
        &self,
        user_ns: &str,
        book_id: &str,
        query: &str,
        max_results: usize,
        title_overrides: &HashMap<String, String>,
    ) -> Result<CachedSearchOutcome, AppError> {
        let page = self
            .search_cached_content_page(user_ns, book_id, query, max_results, title_overrides, 0)
            .await?;
        let truncated = page.has_more();
        Ok(CachedSearchOutcome {
            results: page.results,
            cached_chapters: page.cached_chapters,
            total_chapters: page.total_chapters,
            truncated,
        })
    }

    /// 缓存内全文检索（分页）：`start_offset` 是上一页返回的 `next_offset`，
    /// 从有效版本清单的该下标继续扫。
    ///
    /// 资源预算：单页最多扫 5000 章 / 50MB / 10 秒；没扫完时返回
    /// `next_offset`（下一页从这个下标继续），页面之间不会漏章或重复。
    /// 章节文件按剩余预算限量读入（单章几十 MB 不会先把内存翻倍再判超限）。
    /// 已编辑章节读编辑版（与阅读器显示一致），命中带 `edited` 标记。
    /// 同时最多 2 个检索在跑（每个的读入上限都是 50MB）。
    pub async fn search_cached_content_page(
        &self,
        user_ns: &str,
        book_id: &str,
        query: &str,
        max_results: usize,
        title_overrides: &HashMap<String, String>,
        start_offset: usize,
    ) -> Result<CachedSearchPageOutcome, AppError> {
        const MAX_SCAN_CHAPTERS: usize = 5000;
        const MAX_SCAN_BYTES: u64 = 50 * 1024 * 1024;
        const MAX_SCAN_DURATION: std::time::Duration = std::time::Duration::from_secs(10);
        /// 单批送进 blocking 线程的章节数：剥标签 + 正则是纯 CPU，
        /// 逐章在 async worker 上跑会饿死同 worker 上的其他任务。
        const SCAN_BLOCKING_BATCH: usize = 100;

        let _permit = CACHED_SEARCH_PERMITS
            .acquire()
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("检索并发闸门已关闭: {e}")))?;

        // 目录用来报「全书可检索章节总数」；正文全部来自正文池里当前有效的版本。
        let chapters = self
            .load_chapter_list_cache(user_ns, book_id)
            .await?
            .unwrap_or_default();
        let total_in_book = chapters
            .iter()
            .filter(|chapter| !chapter.is_volume && !chapter.url.is_empty())
            .count();
        let versions = self
            .content
            .list_effective_versions(user_ns, book_id)
            .await?;
        let total_cached = versions.len();
        let total_for_coverage = if total_in_book > 0 {
            total_in_book
        } else {
            total_cached
        };
        // 游标按有效版本清单的下标推进：清单本身按 chapter_index 排序，
        // 页码不需要依赖章节 index（目录刷新后版本快照的 index 可能过期）。
        let start_offset = start_offset.min(total_cached);
        let page_list: Vec<EffectiveVersionRow> = versions
            .into_iter()
            .skip(start_offset)
            .take(MAX_SCAN_CHAPTERS)
            .collect();
        // 默认扫完本页后从下一页继续（若清单里还有）
        let mut next_offset = start_offset + page_list.len();
        let re = Arc::new(
            regex::Regex::new(&format!("(?i){}", regex::escape(query)))
                .map_err(|e| AppError::BadRequest(format!("搜索词不可用: {e}")))?,
        );
        // 目录元数据改 owned：blocking 任务闭包要求 'static。
        // 标题覆盖层（用户改名）在这里叠加：命中条目显示与目录一致的标题。
        let chapter_meta: HashMap<String, (i32, String)> = chapters
            .iter()
            .map(|chapter| {
                let title = title_overrides
                    .get(&chapter.url)
                    .cloned()
                    .unwrap_or_else(|| chapter.title.clone());
                (chapter.url.clone(), (chapter.index, title))
            })
            .collect();
        let chapter_meta = Arc::new(chapter_meta);

        let mut outcome = CachedSearchPageOutcome {
            results: Vec::new(),
            cached_chapters: 0,
            total_chapters: total_for_coverage,
            next_offset: None,
        };
        let started = std::time::Instant::now();
        let mut scanned_bytes = 0u64;
        // 逐批推进：async 侧做预算检查与正文加载，CPU 段（剥标签 + 正则 +
        // 摘要）整批移交 blocking 线程，结果按章顺序原样接回。
        for (batch_index, batch) in page_list.chunks(SCAN_BLOCKING_BATCH).enumerate() {
            let batch_base = start_offset + batch_index * SCAN_BLOCKING_BATCH;
            // 耗时预算：超时按已扫部分返回，下一页从当前批起点继续
            // （批间检查，批粒度足够——预算本身是 10s 量级的软上限）
            if started.elapsed() > MAX_SCAN_DURATION {
                next_offset = batch_base;
                break;
            }
            // 预算淘汰与正文加载留在 async 侧（DB 读是异步的）
            let mut loaded: Vec<(usize, EffectiveVersionRow, String)> =
                Vec::with_capacity(batch.len());
            let mut budget_exhausted = false;
            for (position, version) in batch.iter().enumerate() {
                // 字节预算：剩余为 0 时当前章还没读，下一页从它继续
                let remaining = MAX_SCAN_BYTES.saturating_sub(scanned_bytes);
                if remaining == 0 {
                    next_offset = batch_base + position;
                    budget_exhausted = true;
                    break;
                }
                // 半截内容不搜：超预算的章留给下一页，不丢命中
                if version.raw_size as u64 > remaining {
                    next_offset = batch_base + position;
                    budget_exhausted = true;
                    break;
                }
                let Ok(body) = self.content.load_content(version.content_id).await else {
                    continue;
                };
                outcome.cached_chapters += 1;
                scanned_bytes += body.len() as u64;
                // 记录章在整个有效版本清单里的位置：命中限额的续页游标要用
                let global_position = batch_base + position;
                loaded.push((global_position, version.clone(), body));
            }
            if budget_exhausted {
                break;
            }
            if loaded.is_empty() {
                continue;
            }
            let hit_budget = max_results.saturating_sub(outcome.results.len());
            let loaded_count = loaded.len();
            let re = Arc::clone(&re);
            let meta = Arc::clone(&chapter_meta);
            let batch_outcome = tokio::task::spawn_blocking(move || {
                scan_content_batch(loaded, re, meta, hit_budget)
            })
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("缓存检索任务失败: {e}")))?;
            outcome.results.extend(batch_outcome.hits);
            if let Some(position) = batch_outcome.limit_global_position {
                // 当前章已扫描并计入结果，下一页从它的下一章继续
                next_offset = position + 1;
                // 批内加载了但没来得及检索的章节不计入 cached_chapters，
                // 保持逐章实现「实际参与检索」的口径
                outcome.cached_chapters -= loaded_count - batch_outcome.examined;
                break;
            }
        }
        outcome.next_offset = (next_offset < total_cached).then_some(next_offset);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::CachedSearchPageOutcome;

    /// 只有游标存在时才表示还有下一页：扫到全书末尾（next_offset=None）
    /// 时即使本页命中数达到上限也不能让客户端继续翻页。
    #[test]
    fn has_more_only_when_next_offset_exists() {
        let mut page = CachedSearchPageOutcome {
            results: Vec::new(),
            cached_chapters: 0,
            total_chapters: 0,
            next_offset: None,
        };
        assert!(!page.has_more());
        page.next_offset = Some(7);
        assert!(page.has_more());
    }
}
