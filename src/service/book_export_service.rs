//! 全书 TXT 导出：按各章「当前选择的版本」组装整本正文文本。
//!
//! 版本口径与阅读页一致（`chapter_view_state` 选择 > 最近用户版本 > 最新上游），
//! 这样导出文件就是用户当前看到的书：编辑过的章带编辑版，手动选过历史版本的
//! 章带那个历史版本，跟随最新上游的章带最新上游。
//!
//! 只读既有数据，**绝不触发上游请求**：
//! - 正文一律取正文池的当前有效版本；
//! - 本地书池未命中的章回退本地文件内容（编辑过的章在池里，天然优先）；
//! - 网络书池未命中的章写占位行——导出前可以先跑预下载任务补齐缓存。

use std::collections::HashMap;
use std::sync::Arc;

use crate::error::error::AppError;
use crate::model::book_chapter::BookChapter;
use crate::service::chapter_content_service::ChapterContentService;
use crate::service::local_epub_book::{is_local_epub_url, LocalEpubBookService};
use crate::service::local_txt_book::{is_local_txt_url, LocalTxtBookService};
use crate::storage::db::repo::BookRow;

/// 导出体量上限（与 TTS 正文导出同一量级）：异常书源不至于把内存打爆。
const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;

/// 文件名长度上限：书名超长时截断，避免 Content-Disposition 头超限。
const MAX_FILENAME_CHARS: usize = 80;

pub struct TxtExportOutcome {
    pub book_name: String,
    pub author: String,
    /// 完整 TXT 文本（UTF-8）
    pub body: String,
    /// 非卷章节数
    pub total_chapters: usize,
    /// 其中带正文的章节数
    pub cached_chapters: usize,
    /// 附件文件名（已清理非法字符，未编码）
    pub file_name: String,
}

pub struct BookExportService {
    content: Arc<ChapterContentService>,
    local_txt: Arc<LocalTxtBookService>,
    local_epub: Arc<LocalEpubBookService>,
}

impl BookExportService {
    pub fn new(
        content: Arc<ChapterContentService>,
        local_txt: Arc<LocalTxtBookService>,
        local_epub: Arc<LocalEpubBookService>,
    ) -> Self {
        Self {
            content,
            local_txt,
            local_epub,
        }
    }

    /// 导出整本 TXT。章节清单由调用方给出（网络书来自登记表，本地书来自
    /// 本地服务的确定性目录）；标题覆盖层（用户改名）在这里叠加。
    pub async fn export_txt(
        &self,
        user_ns: &str,
        book: &BookRow,
        chapters: &[BookChapter],
        title_overrides: &HashMap<String, String>,
    ) -> Result<TxtExportOutcome, AppError> {
        let is_local = is_local_txt_url(&book.book_url) || is_local_epub_url(&book.book_url);
        // 章节地址 → 当前显示版本的正文（已转纯文本）；None = 池和本地文件都没有
        let mut texts: HashMap<String, Option<String>> = self
            .content
            .effective_contents(user_ns, &book.book_id)
            .await?
            .into_iter()
            .map(|(url, raw)| (url, Some(crate::util::text::html_to_plain_text(&raw))))
            .collect();
        if is_local {
            // 先收集再回填：本地文件读取是 await，不能边迭代边插表
            let missing: Vec<&BookChapter> = chapters
                .iter()
                .filter(|chapter| !texts.contains_key(&chapter.url))
                .collect();
            for chapter in missing {
                let text = self.local_chapter_text(user_ns, book, chapter).await;
                texts.insert(chapter.url.clone(), text);
            }
        }

        let (body, total, cached) = compose_txt(
            &book.name,
            &book.author,
            chapters,
            &texts,
            title_overrides,
            is_local,
        )?;

        Ok(TxtExportOutcome {
            file_name: sanitize_file_name(&book.name),
            book_name: book.name.clone(),
            author: book.author.clone(),
            body,
            total_chapters: total,
            cached_chapters: cached,
        })
    }

    /// 本地书池未命中时的文件回退：读取失败或读出空文本都按缺失处理。
    async fn local_chapter_text(
        &self,
        user_ns: &str,
        book: &BookRow,
        chapter: &BookChapter,
    ) -> Option<String> {
        // 本地服务的目录给的就是规范章节地址（book_url#index），直接读取
        let is_epub = is_local_epub_url(&book.book_url);
        let content = if is_epub {
            self.local_epub.get_content(user_ns, &chapter.url).await
        } else {
            self.local_txt.get_content(user_ns, &chapter.url).await
        }
        .ok()?;
        let text = crate::util::text::html_to_plain_text(&content);
        (!text.trim().is_empty()).then_some(text)
    }
}

/// 纯组装：目录 + 各章解析好的正文 → TXT 文本与覆盖度统计。
///
/// `texts` 的键是章节地址，`None` 表示该章没有可用正文（写占位行）；
/// 卷标题不是章节，只占一行、不参与统计。返回 `(文本, 章节数, 有正文章数)`。
fn compose_txt(
    book_name: &str,
    author: &str,
    chapters: &[BookChapter],
    texts: &HashMap<String, Option<String>>,
    title_overrides: &HashMap<String, String>,
    local_book: bool,
) -> Result<(String, usize, usize), AppError> {
    if chapters.is_empty() {
        return Err(AppError::BadRequest("目录为空，无法导出".to_string()));
    }
    let mut body = String::new();
    body.push_str(&format!("《{}》\n", book_name));
    if !author.trim().is_empty() {
        body.push_str(&format!("作者：{}\n", author.trim()));
    }
    body.push('\n');

    let mut cached = 0usize;
    let mut total = 0usize;
    for chapter in chapters {
        let title = title_overrides
            .get(&chapter.url)
            .cloned()
            .unwrap_or_else(|| chapter.title.clone());
        body.push_str(&title);
        body.push('\n');
        if chapter.is_volume {
            body.push('\n');
            continue;
        }
        total += 1;
        match texts.get(&chapter.url) {
            Some(Some(text)) if !text.trim().is_empty() => {
                cached += 1;
                body.push_str(text);
                body.push('\n');
            }
            Some(_) | None if local_book => body.push_str("（本章正文读取失败）\n"),
            _ => body.push_str("（本章正文未缓存，预下载后再导出可包含全部章节）\n"),
        }
        body.push('\n');
        if body.len() > MAX_EXPORT_BYTES {
            return Err(AppError::BadRequest(format!(
                "导出内容超过 {}MB 上限",
                MAX_EXPORT_BYTES / 1024 / 1024
            )));
        }
    }
    if cached == 0 {
        return Err(AppError::BadRequest(
            "本书还没有可用正文：网络书请先阅读或预下载，本地书请确认文件可读".to_string(),
        ));
    }
    Ok((body, total, cached))
}

/// 清理文件名：替换路径分隔与 Windows 保留字符，截断到安全长度。
fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed: String = cleaned.trim().chars().take(MAX_FILENAME_CHARS).collect();
    let trimmed = trimmed.trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() {
        "book-export".to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(index: usize, title: &str, url: &str, is_volume: bool) -> BookChapter {
        BookChapter {
            title: title.to_string(),
            url: url.to_string(),
            index: index as i32,
            tag: None,
            is_vip: false,
            is_pay: false,
            is_volume,
            volume: None,
            word_count: None,
        }
    }

    #[test]
    fn compose_writes_header_titles_and_content() {
        let chapters = vec![
            chapter(0, "第一章", "u1", false),
            chapter(1, "第二章", "u2", false),
        ];
        let mut texts = HashMap::new();
        texts.insert("u1".to_string(), Some("第一行。\n第二行。".to_string()));
        texts.insert("u2".to_string(), Some("".to_string())); // 解析后为空按缺失算

        let (body, total, cached) =
            compose_txt("测试书", "作者", &chapters, &texts, &HashMap::new(), false).unwrap();
        assert!(body.starts_with("《测试书》\n作者：作者\n\n"));
        assert!(body.contains("第一章\n第一行。\n第二行。\n"));
        // 空正文走占位
        assert!(body.contains("第二章\n（本章正文未缓存，预下载后再导出可包含全部章节）"));
        assert_eq!((total, cached), (2, 1));
    }

    #[test]
    fn compose_skips_volume_lines_and_applies_overrides() {
        let chapters = vec![
            chapter(0, "卷一", "v1", true),
            chapter(1, "第二章", "u2", false),
        ];
        let mut texts = HashMap::new();
        texts.insert("u2".to_string(), Some("第二章正文".to_string()));
        let mut overrides = HashMap::new();
        overrides.insert("v1".to_string(), "第一卷 改名".to_string());

        let (body, total, cached) =
            compose_txt("书", "", &chapters, &texts, &overrides, false).unwrap();
        assert!(body.contains("第一卷 改名\n"));
        assert!(body.contains("第二章\n第二章正文"));
        // 空作者不写作者行
        assert!(body.starts_with("《书》\n\n"));
        // 卷不计入章节数
        assert_eq!((total, cached), (1, 1));
    }

    #[test]
    fn compose_uses_local_wording_for_local_books() {
        // 全缺正文的本地书直接报错；有可用正文时缺章才用本地文案
        let chapters = vec![
            chapter(0, "第一章", "u1", false),
            chapter(1, "第二章", "u2", false),
        ];
        let mut texts = HashMap::new();
        texts.insert("u1".to_string(), Some("第一章正文".to_string()));
        let error =
            compose_txt("书", "", &chapters, &HashMap::new(), &HashMap::new(), true).unwrap_err();
        assert!(error.to_string().contains("没有可用正文"));

        let (body, _, _) = compose_txt("书", "", &chapters, &texts, &HashMap::new(), true).unwrap();
        assert!(body.contains("第二章\n（本章正文读取失败）"));
    }

    #[test]
    fn compose_rejects_empty_toc_and_all_missing() {
        let error =
            compose_txt("书", "", &[], &HashMap::new(), &HashMap::new(), false).unwrap_err();
        assert!(error.to_string().contains("目录为空"));
        let chapters = vec![chapter(0, "第一章", "u1", false)];
        let error =
            compose_txt("书", "", &chapters, &HashMap::new(), &HashMap::new(), false).unwrap_err();
        assert!(error.to_string().contains("没有可用正文"));
    }

    #[test]
    fn sanitize_file_name_replaces_invalid_chars() {
        assert_eq!(sanitize_file_name("书名:卷一/二章"), "书名_卷一_二章");
        assert_eq!(sanitize_file_name("  尾部点.  "), "尾部点");
        // 全部字符被替换后仍保留结果（可用文件名）；空名才走兜底
        assert_eq!(sanitize_file_name("///"), "___");
        assert_eq!(sanitize_file_name("   "), "book-export");
        let long = "长".repeat(200);
        assert_eq!(
            sanitize_file_name(&long).chars().count(),
            MAX_FILENAME_CHARS
        );
    }
}
