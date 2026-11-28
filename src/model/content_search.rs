//! 书源提供的「书内全文搜索」解析结果。
//!
//! 规则引擎只负责把书源响应解析成「章节标题 / 章节地址 / 命中片段」，
//! 章节与目录的映射（index、标题覆盖、编辑版标记）由服务层完成。

/// 一条按章聚合的命中。片段为空时该章仍保留（前端只展示标题）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceSearchHit {
    pub chapter_title: String,
    /// 规则求值出的章节地址（相对地址已按书源地址解析）；可能为空。
    pub chapter_url: String,
    pub snippets: Vec<String>,
}

/// 书源全文搜索的一页结果。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceSearchPage {
    pub hits: Vec<SourceSearchHit>,
    /// 书源报告的命中总数（通常是片段数，不是章数）。
    pub total: Option<i64>,
    /// 书源是否声明还有更多命中。
    pub has_more: bool,
    /// 下一批游标（`nextOffsetRule` 的求值结果）；为空表示没有下一页。
    pub next_offset: Option<String>,
}
