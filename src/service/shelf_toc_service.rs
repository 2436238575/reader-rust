//! 书架目录更新：主动批量刷新与后台定时刷新。
//!
//! 只处理网络书（本地 TXT/EPUB 的目录来自文件，跳过）。刷新走
//! [`BookService::refresh_chapter_list`]：上游异常、空目录或目录未抓全时保留
//! 旧目录；成功后更新 `chapters` 登记表与书架快照（最新章节 / 章节数 /
//! 检查时间）。手动批量与自动定时共用同一把进程内更新锁，避免两轮更新叠加。

use crate::error::error::AppError;
use crate::model::book::Book;
use crate::model::book_chapter::BookChapter;
use crate::service::book_service::BookService;
use crate::service::book_source_service::BookSourceService;
use crate::service::local_epub_book::is_local_epub_url;
use crate::service::local_txt_book::is_local_txt_url;
use crate::util::time::now_ts;
use futures::stream::StreamExt;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Arc;

/// 同时打上游的目录请求数：书源可能有并发限制，4 路足够覆盖常见书架。
const SHELF_TOC_CONCURRENCY: usize = 4;
/// 单次任务最多保留的失败原因条数（前端 toast 只展示摘要）。
const MAX_SUMMARY_ERRORS: usize = 5;

#[derive(Debug, Clone, Serialize, Default, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShelfTocSummary {
    /// 本轮选中的书数
    pub requested: u32,
    /// 有新章节
    pub updated: u32,
    /// 目录正常但没有新增章节
    pub unchanged: u32,
    pub failed: u32,
    /// 本地书/已移出书架/未绑定书源等
    pub skipped: u32,
    /// 失败原因（最多 5 条）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum ShelfTocOutcome {
    Updated {
        added: i32,
        total: i32,
        latest_chapter: Option<String>,
    },
    Unchanged {
        total: i32,
        latest_chapter: Option<String>,
    },
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct ShelfTocItem {
    pub book_id: String,
    pub name: String,
    pub outcome: ShelfTocOutcome,
}

impl ShelfTocItem {
    /// 任务进度文案：每本书完成时更新一次。
    pub fn progress_message(&self) -> String {
        match &self.outcome {
            ShelfTocOutcome::Updated { added, total, .. } => {
                format!("{}：新增 {added} 章（共 {total} 章）", self.name)
            }
            ShelfTocOutcome::Unchanged { total, .. } => {
                format!("{}：无新章节（共 {total} 章）", self.name)
            }
            ShelfTocOutcome::Skipped(reason) => format!("{}：跳过（{reason}）", self.name),
            ShelfTocOutcome::Failed(error) => format!("{}：失败（{error}）", self.name),
        }
    }
}

fn visible_chapters(chapters: &[BookChapter]) -> Vec<&BookChapter> {
    chapters
        .iter()
        .filter(|chapter| !chapter.is_volume && !chapter.url.is_empty())
        .collect()
}

fn apply_outcome(summary: &mut ShelfTocSummary, item: &ShelfTocItem) {
    match &item.outcome {
        ShelfTocOutcome::Updated { .. } => summary.updated += 1,
        ShelfTocOutcome::Unchanged { .. } => summary.unchanged += 1,
        ShelfTocOutcome::Skipped(_) => summary.skipped += 1,
        ShelfTocOutcome::Failed(error) => {
            summary.failed += 1;
            if summary.errors.len() < MAX_SUMMARY_ERRORS {
                summary.errors.push(format!("{}：{error}", item.name));
            }
        }
    }
}

#[derive(Clone)]
pub struct ShelfTocService {
    book_service: Arc<BookService>,
    source_service: Arc<BookSourceService>,
    /// 手动批量与自动定时串行化：两轮同时跑只会重复请求同一批书源。
    update_lock: Arc<tokio::sync::Mutex<()>>,
}

impl ShelfTocService {
    pub fn new(book_service: Arc<BookService>, source_service: Arc<BookSourceService>) -> Self {
        Self {
            book_service,
            source_service,
            update_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// 手动批量更新：`book_ids` 为空/None 表示全架；`stale_before` 用于自动
    /// 定时（只选上次检查时间早于该时间戳的书）。每个完成项回调一次。
    pub async fn refresh_books(
        &self,
        user_ns: &str,
        book_ids: Option<Vec<String>>,
        stale_before: Option<i64>,
        mut on_item: impl FnMut(ShelfTocItem) + Send,
    ) -> Result<ShelfTocSummary, AppError> {
        let _guard = self.update_lock.lock().await;
        self.refresh_books_locked(user_ns, book_ids, stale_before, &mut on_item)
            .await
    }

    /// 自动定时用：已有更新在跑就跳过本轮（返回 None），不排队等锁。
    pub async fn refresh_books_if_idle(
        &self,
        user_ns: &str,
        stale_before: Option<i64>,
    ) -> Option<Result<ShelfTocSummary, AppError>> {
        let _guard = match self.update_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return None,
        };
        Some(
            self.refresh_books_locked(user_ns, None, stale_before, &mut |_| {})
                .await,
        )
    }

    async fn refresh_books_locked<F>(
        &self,
        user_ns: &str,
        book_ids: Option<Vec<String>>,
        stale_before: Option<i64>,
        on_item: &mut F,
    ) -> Result<ShelfTocSummary, AppError>
    where
        F: FnMut(ShelfTocItem) + Send,
    {
        let shelf = self.book_service.get_bookshelf(user_ns).await?;
        let wanted: Option<HashSet<&str>> = book_ids
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect());
        let selected: Vec<Book> = shelf
            .into_iter()
            .filter(|book| {
                let Some(book_id) = book.book_id.as_deref() else {
                    return false;
                };
                if let Some(wanted) = &wanted {
                    if !wanted.contains(book_id) {
                        return false;
                    }
                }
                if let Some(cutoff) = stale_before {
                    if book
                        .last_check_time
                        .map(|time| time > cutoff)
                        .unwrap_or(false)
                    {
                        return false;
                    }
                }
                true
            })
            .collect();
        let mut summary = ShelfTocSummary {
            requested: selected.len() as u32,
            ..Default::default()
        };
        if selected.is_empty() {
            return Ok(summary);
        }

        let service = self.clone();
        let ns = user_ns.to_string();
        let mut stream = futures::stream::iter(selected.into_iter().map(move |book| {
            let service = service.clone();
            let ns = ns.clone();
            async move { service.refresh_one(&ns, &book).await }
        }))
        .buffer_unordered(SHELF_TOC_CONCURRENCY);
        while let Some(item) = stream.next().await {
            apply_outcome(&mut summary, &item);
            on_item(item);
        }
        Ok(summary)
    }

    async fn refresh_one(&self, user_ns: &str, book: &Book) -> ShelfTocItem {
        let book_id = book.book_id.clone().unwrap_or_default();
        let name = book.name.clone();
        let item = |outcome| ShelfTocItem {
            book_id: book_id.clone(),
            name: name.clone(),
            outcome,
        };
        if book_id.is_empty() {
            return item(ShelfTocOutcome::Skipped("缺少 bookId".to_string()));
        }
        if is_local_txt_url(&book.book_url) || is_local_epub_url(&book.book_url) {
            return item(ShelfTocOutcome::Skipped("本地书".to_string()));
        }
        if book.can_update == Some(false) {
            return item(ShelfTocOutcome::Skipped("该书不更新目录".to_string()));
        }
        let Some(source_id) = book.book_source_id else {
            return item(ShelfTocOutcome::Failed("未绑定书源".to_string()));
        };
        let source = match self.source_service.get_by_id(user_ns, source_id).await {
            Ok(Some(source)) => source,
            Ok(None) => return item(ShelfTocOutcome::Failed("书源不存在".to_string())),
            Err(error) => return item(ShelfTocOutcome::Failed(error.client_message())),
        };
        let old_total = match self
            .book_service
            .load_chapter_list_cache(user_ns, &book_id)
            .await
        {
            Ok(Some(chapters)) => visible_chapters(&chapters).len() as i32,
            Ok(None) => 0,
            Err(error) => return item(ShelfTocOutcome::Failed(error.client_message())),
        };
        // 很多书源不持久化 tocUrl（目录地址由详情规则动态算出）：为空时先取详情。
        let toc_url = match book
            .toc_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            Some(url) => url.to_string(),
            None => match self
                .book_service
                .get_book_info(user_ns, &book_id, &source, &book.book_url, false)
                .await
            {
                Ok(info) => info.toc_url.unwrap_or_default(),
                Err(error) => return item(ShelfTocOutcome::Failed(error.client_message())),
            },
        };
        if toc_url.trim().is_empty() {
            return item(ShelfTocOutcome::Failed("书源未返回目录地址".to_string()));
        }
        let chapters = match self
            .book_service
            .refresh_chapter_list(user_ns, &book_id, &source, &toc_url)
            .await
        {
            Ok(chapters) => chapters,
            Err(error) => return item(ShelfTocOutcome::Failed(error.client_message())),
        };
        let visible = visible_chapters(&chapters);
        let total = visible.len() as i32;
        let latest_chapter = visible.last().map(|chapter| chapter.title.clone());
        let now = now_ts();
        match self
            .book_service
            .update_shelf_book(user_ns, &book_id, |book| {
                book.latest_chapter_title = latest_chapter.clone();
                book.total_chapter_num = Some(total);
                book.last_check_time = Some(now);
            })
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return item(ShelfTocOutcome::Skipped("已移出书架".to_string())),
            Err(error) => return item(ShelfTocOutcome::Failed(error.client_message())),
        }
        let added = (total - old_total).max(0);
        if added > 0 {
            item(ShelfTocOutcome::Updated {
                added,
                total,
                latest_chapter,
            })
        } else {
            item(ShelfTocOutcome::Unchanged {
                total,
                latest_chapter,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_outcome, ShelfTocItem, ShelfTocOutcome, ShelfTocSummary};

    #[test]
    fn summary_counts_outcomes_and_keeps_first_five_errors() {
        let mut summary = ShelfTocSummary::default();
        for index in 0..7 {
            let item = ShelfTocItem {
                book_id: format!("book_{index}"),
                name: format!("书{index}"),
                outcome: if index % 2 == 0 {
                    ShelfTocOutcome::Failed(format!("错误{index}"))
                } else {
                    ShelfTocOutcome::Updated {
                        added: 1,
                        total: 10,
                        latest_chapter: None,
                    }
                },
            };
            apply_outcome(&mut summary, &item);
        }
        assert_eq!(summary.updated, 3);
        assert_eq!(summary.failed, 4);
        assert_eq!(summary.errors.len(), 4);
        assert!(summary.errors[0].contains("书0"));
    }
}
