//! 闲时自动预取书架正文：低频、顺序、最近阅读优先。
//!
//! 目标不是「一次缓存全本」，而是利用用户不活跃的时段，按最近阅读排序慢慢
//! 补齐书架书的正文，并在 `SHELF_PREFETCH_REVALIDATE_TTL_SECS` 到期后回源
//! 检查上游修改（正文池按 hash 去重，只有内容真的变了才追加版本）。
//!
//! 限速策略：
//! - 每轮最多处理 `chapters_per_round` 章，章与章之间强制 `request_interval`；
//! - 每轮最多 `books_per_round` 本，最近读的书固定优先，其余书轮转；
//! - 每次上游请求前检查入站活动，用户一回来立刻停；
//! - 连续失败 3 次中止本轮，失败章 6 小时内不重试，避免书源风控时反复打。

use crate::error::error::AppError;
use crate::model::book::Book;
use crate::model::book_chapter::BookChapter;
use crate::model::book_source::BookSource;
use crate::service::book_service::BookService;
use crate::service::book_source_service::BookSourceService;
use crate::service::local_epub_book::is_local_epub_url;
use crate::service::local_txt_book::is_local_txt_url;
use crate::storage::db::content_repo::ChapterLatestRow;
use crate::util::activity::ActivityTracker;
use crate::util::time::now_millis;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 预取失败后的冷却时间：同一章在窗口内不再重试，避免书源异常时刷请求。
const FAILURE_BACKOFF: Duration = Duration::from_secs(6 * 60 * 60);
/// 连续失败达到该次数就中止本轮（通常是书源挂了/被风控）。
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub struct ShelfPrefetchSettings {
    /// 每轮最多处理多少本书
    pub books_per_round: usize,
    /// 每轮最多请求多少章
    pub chapters_per_round: usize,
    /// 章与章之间的强制间隔
    pub request_interval: Duration,
    /// 已缓存正文超过该时长才回源检查上游修改
    pub revalidate_ttl: Duration,
    /// 入站请求空闲达到该时长才开始本轮
    pub idle_threshold: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct ShelfPrefetchSummary {
    /// 本轮实际有预取任务的书数
    pub books: u32,
    /// 新缓存的章节数
    pub fetched: u32,
    /// 回源检查过的已缓存章节数
    pub refreshed: u32,
    /// 回源后发现上游正文变化的章节数
    pub changed: u32,
    pub failed: u32,
}

impl ShelfPrefetchSummary {
    pub fn is_empty(&self) -> bool {
        self.fetched == 0 && self.refreshed == 0 && self.failed == 0
    }
}

#[derive(Debug, Clone, Copy)]
enum CandidateKind {
    /// 完全没有上游正文
    Missing,
    /// 有缓存但超过回源 TTL
    Stale,
}

struct Candidate {
    chapter_url: String,
    kind: CandidateKind,
}

struct BookWork {
    book: Book,
    source: BookSource,
    queue: VecDeque<Candidate>,
}

enum FetchOutcome {
    Fetched,
    Refreshed { changed: bool },
}

#[derive(Clone)]
pub struct ShelfPrefetchService {
    book_service: Arc<BookService>,
    source_service: Arc<BookSourceService>,
    activity: ActivityTracker,
    /// 轮转窗口起点：最近读的书固定优先，其余书按窗口轮转，避免低顺位饿死
    rotation: Arc<AtomicUsize>,
}

impl ShelfPrefetchService {
    pub fn new(
        book_service: Arc<BookService>,
        source_service: Arc<BookSourceService>,
        activity: ActivityTracker,
    ) -> Self {
        Self {
            book_service,
            source_service,
            activity,
            rotation: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// 跑一轮预取。用户在前一轮之后又活跃时直接返回空摘要。
    pub async fn run_round(
        &self,
        user_ns: &str,
        settings: ShelfPrefetchSettings,
    ) -> Result<ShelfPrefetchSummary, AppError> {
        let mut summary = ShelfPrefetchSummary::default();
        if settings.books_per_round == 0 || settings.chapters_per_round == 0 {
            return Ok(summary);
        }
        if !self.activity.idle_for(settings.idle_threshold) {
            return Ok(summary);
        }

        let mut books = self.book_service.get_bookshelf(user_ns).await?;
        books.retain(|book| {
            book.book_source_id.is_some()
                && book.can_update != Some(false)
                && !is_local_txt_url(&book.book_url)
                && !is_local_epub_url(&book.book_url)
        });
        // 最近阅读的书排前面；读完时间相同/从未阅读时保持书架顺序。
        books.sort_by(|a, b| {
            b.dur_chapter_time
                .unwrap_or(0)
                .cmp(&a.dur_chapter_time.unwrap_or(0))
        });
        if books.is_empty() {
            return Ok(summary);
        }
        let selected = select_books(&books, settings.books_per_round, &self.rotation);

        let now = now_millis();
        let mut work: Vec<BookWork> = Vec::new();
        for book in selected {
            if !self.activity.idle_for(settings.idle_threshold) {
                return Ok(summary);
            }
            let Some(book_id) = book.book_id.clone() else {
                continue;
            };
            let Some(source_id) = book.book_source_id else {
                continue;
            };
            let source = match self.source_service.get_by_id(user_ns, source_id).await {
                Ok(Some(source)) => source,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(%error, book_id, "闲时预取：读取书源失败");
                    continue;
                }
            };
            let Some(chapters) = self
                .book_service
                .load_chapter_list_cache(user_ns, &book_id)
                .await?
            else {
                continue;
            };
            if chapters.is_empty() {
                continue;
            }
            let latest = self.book_service.latest_chapter_rows(&book_id).await?;
            let candidates = build_candidates(book, &chapters, &latest, settings, now);
            if candidates.is_empty() {
                continue;
            }
            summary.books += 1;
            work.push(BookWork {
                book: book.clone(),
                source,
                queue: candidates.into(),
            });
        }
        if work.is_empty() {
            return Ok(summary);
        }

        let mut budget = settings.chapters_per_round;
        let mut consecutive_failures = 0u32;
        'round: while budget > 0 && !work.is_empty() {
            let mut did_any = false;
            for item in work.iter_mut() {
                if budget == 0 {
                    break;
                }
                let Some(candidate) = item.queue.pop_front() else {
                    continue;
                };
                did_any = true;
                budget -= 1;
                // 每一章请求前都复核一次：用户回来就停，不把本轮做完。
                if !self.activity.idle_for(settings.idle_threshold) {
                    break 'round;
                }
                let Some(book_id) = item.book.book_id.as_deref() else {
                    continue;
                };
                match self
                    .fetch_one(user_ns, &item.book, &item.source, &candidate)
                    .await
                {
                    Ok(FetchOutcome::Fetched) => {
                        summary.fetched += 1;
                        consecutive_failures = 0;
                    }
                    Ok(FetchOutcome::Refreshed { changed }) => {
                        summary.refreshed += 1;
                        if changed {
                            summary.changed += 1;
                        }
                        consecutive_failures = 0;
                    }
                    Err(error) => {
                        summary.failed += 1;
                        consecutive_failures += 1;
                        tracing::warn!(
                            %error,
                            book_id,
                            chapter_url = %candidate.chapter_url,
                            "闲时预取章节失败"
                        );
                        if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                            tracing::warn!(
                                book_id,
                                "闲时预取连续失败，中止本轮（优先避免书源风控）"
                            );
                            break 'round;
                        }
                    }
                }
                if !settings.request_interval.is_zero() {
                    tokio::time::sleep(settings.request_interval).await;
                }
            }
            work.retain(|item| !item.queue.is_empty());
            if !did_any {
                break;
            }
        }
        Ok(summary)
    }

    async fn fetch_one(
        &self,
        user_ns: &str,
        book: &Book,
        source: &BookSource,
        candidate: &Candidate,
    ) -> Result<FetchOutcome, AppError> {
        let book_id = book.book_id.as_deref().unwrap_or_default();
        match candidate.kind {
            CandidateKind::Missing => {
                if let Err(error) = self
                    .book_service
                    .get_content(user_ns, book_id, source, &candidate.chapter_url)
                    .await
                {
                    // 缺正文失败时 get_content 不写指针；显式记一次，下一轮
                    // 按失败退避跳过，不再反复撞同一个坏章。
                    let _ = self
                        .book_service
                        .mark_chapter_failure(
                            book_id,
                            &candidate.chapter_url,
                            &error.client_message(),
                        )
                        .await;
                    return Err(error);
                }
                Ok(FetchOutcome::Fetched)
            }
            CandidateKind::Stale => {
                let before = self
                    .book_service
                    .latest_chapter_row(book_id, &candidate.chapter_url)
                    .await?
                    .and_then(|row| row.latest_upstream_version_id);
                self.book_service
                    .refresh_chapter_content(user_ns, book_id, source, &candidate.chapter_url)
                    .await?;
                let after = self
                    .book_service
                    .latest_chapter_row(book_id, &candidate.chapter_url)
                    .await?;
                match after {
                    // refresh_chapter_content 失败时可能回退旧缓存并返回 Ok，
                    // 用 last_error 区分真正的成功。
                    Some(row) if row.last_error.is_empty() => Ok(FetchOutcome::Refreshed {
                        changed: before != row.latest_upstream_version_id,
                    }),
                    _ => Err(AppError::Upstream {
                        status: 0,
                        message: "回源失败，保留旧正文".to_string(),
                    }),
                }
            }
        }
    }
}

/// 最近读的书固定优先；其余书从轮转窗口取，窗口起点每轮前进 1。
/// 步长固定 1（而不是按窗口长度跳）保证每个起点都会轮到；窗口按书数取模
/// 回绕，任意起点都能覆盖到全书。
fn select_books<'a>(books: &'a [Book], limit: usize, rotation: &AtomicUsize) -> Vec<&'a Book> {
    let mut selected = Vec::with_capacity(limit.min(books.len()));
    let Some(primary) = books.first() else {
        return selected;
    };
    selected.push(primary);
    let rotating = limit.saturating_sub(1).min(books.len().saturating_sub(1));
    if rotating == 0 {
        return selected;
    }
    let start = rotation.fetch_add(1, Ordering::Relaxed) % books.len();
    let mut offset = 0;
    while selected.len() < limit && offset < books.len() {
        let book = &books[(start + offset) % books.len()];
        if book.book_id != primary.book_id {
            selected.push(book);
        }
        offset += 1;
    }
    selected
}

fn build_candidates(
    book: &Book,
    chapters: &[BookChapter],
    latest: &HashMap<String, ChapterLatestRow>,
    settings: ShelfPrefetchSettings,
    now_ms: i64,
) -> Vec<Candidate> {
    let mut visible: Vec<&BookChapter> = chapters
        .iter()
        .filter(|chapter| !chapter.is_volume && !chapter.url.is_empty())
        .collect();
    visible.sort_by_key(|chapter| chapter.index);
    // 从当前阅读位置往后优先，读完再回头补前面的章节。
    let current = book.dur_chapter_index.unwrap_or(0);
    let ordered = visible
        .iter()
        .filter(|chapter| chapter.index > current)
        .chain(visible.iter().filter(|chapter| chapter.index <= current));

    let mut candidates = Vec::new();
    let revalidate_ms = settings.revalidate_ttl.as_millis() as i64;
    let failure_backoff_ms = FAILURE_BACKOFF.as_millis() as i64;
    for chapter in ordered {
        let Some(row) = latest.get(&chapter.url) else {
            candidates.push(Candidate {
                chapter_url: chapter.url.clone(),
                kind: CandidateKind::Missing,
            });
            continue;
        };
        // 失败退避对「缺正文」与「已缓存回源失败」都生效：缺正文失败会落
        // 一条 last_error 指针，避免每轮都先撞同一个坏章。
        let recently_failed = !row.last_error.is_empty()
            && row
                .last_attempt_at
                .map(|attempt| now_ms.saturating_sub(attempt) < failure_backoff_ms)
                .unwrap_or(false);
        if recently_failed {
            continue;
        }
        if row.latest_upstream_version_id.is_none() {
            candidates.push(Candidate {
                chapter_url: chapter.url.clone(),
                kind: CandidateKind::Missing,
            });
            continue;
        }
        let due = row
            .last_success_at
            .map(|success| now_ms.saturating_sub(success) >= revalidate_ms)
            .unwrap_or(true);
        if due {
            candidates.push(Candidate {
                chapter_url: chapter.url.clone(),
                kind: CandidateKind::Stale,
            });
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::{build_candidates, select_books, CandidateKind, ShelfPrefetchSettings};
    use crate::model::book::Book;
    use crate::model::book_chapter::BookChapter;
    use crate::storage::db::content_repo::ChapterLatestRow;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn chapter(index: i32, url: &str) -> BookChapter {
        BookChapter {
            index,
            url: url.to_string(),
            title: format!("第{index}章"),
            ..Default::default()
        }
    }

    fn settings() -> ShelfPrefetchSettings {
        ShelfPrefetchSettings {
            books_per_round: 1,
            chapters_per_round: 10,
            request_interval: Duration::ZERO,
            revalidate_ttl: Duration::from_secs(7 * 24 * 3600),
            idle_threshold: Duration::ZERO,
        }
    }

    #[test]
    fn candidates_start_after_current_and_only_include_missing_or_due() {
        let chapters = vec![chapter(0, "u0"), chapter(1, "u1"), chapter(2, "u2")];
        let mut latest = HashMap::new();
        latest.insert(
            "u0".to_string(),
            ChapterLatestRow {
                latest_upstream_version_id: Some(1),
                last_success_at: Some(10_000),
                ..Default::default()
            },
        );
        let book = Book {
            dur_chapter_index: Some(0),
            ..Default::default()
        };
        let candidates = build_candidates(&book, &chapters, &latest, settings(), 20_000);
        // u1 在当前位置之后且缺正文；u2 缺正文；u0 已新鲜跳过。顺序 1 → 2 → 0(跳过)
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].chapter_url, "u1");
        assert!(matches!(candidates[0].kind, CandidateKind::Missing));
        assert_eq!(candidates[1].chapter_url, "u2");
    }

    #[test]
    fn stale_chapters_are_due_and_recent_failures_back_off() {
        let chapters = vec![chapter(0, "u0"), chapter(1, "u1")];
        let mut latest = HashMap::new();
        latest.insert(
            "u0".to_string(),
            ChapterLatestRow {
                latest_upstream_version_id: Some(1),
                last_success_at: Some(0),
                ..Default::default()
            },
        );
        latest.insert(
            "u1".to_string(),
            ChapterLatestRow {
                latest_upstream_version_id: Some(1),
                last_success_at: Some(0),
                last_attempt_at: Some(19_000),
                last_error: "超时".to_string(),
                ..Default::default()
            },
        );
        let book = Book::default();
        let stale_settings = ShelfPrefetchSettings {
            revalidate_ttl: Duration::ZERO,
            ..settings()
        };
        let candidates = build_candidates(&book, &chapters, &latest, stale_settings, 20_000);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].chapter_url, "u0");
        assert!(matches!(candidates[0].kind, CandidateKind::Stale));
    }

    /// 最近读的书每轮固定，其余书通过步长 1 的窗口在有限轮次内全部轮到。
    #[test]
    fn selection_keeps_primary_and_rotates_through_every_book() {
        let books: Vec<Book> = (0..6)
            .map(|index| Book {
                book_id: Some(format!("book_{index}")),
                ..Default::default()
            })
            .collect();
        let rotation = AtomicUsize::new(0);
        let mut seen = HashSet::new();
        for _ in 0..books.len() {
            let selected = select_books(&books, 3, &rotation);
            assert_eq!(selected[0].book_id.as_deref(), Some("book_0"));
            for book in selected {
                seen.insert(book.book_id.clone().unwrap());
            }
        }
        assert_eq!(seen.len(), books.len());
    }
}
