//! 书内全文搜索：接口 URL 求值与命中解析。
//!
//! 与远程搜书（`search` 簇）不同，这里搜的是**一本书的正文**。规则由
//! [`SearchContentRule`] 描述：`searchUrl` 对书籍上下文求值出检索接口，
//! `listRule` 取按章聚合的命中列表，字段规则取章节标题 / 章节地址 / 片段。
//!
//! 章节地址只用于服务层把命中映射回目录（`chapters` 登记表），相对地址按
//! 书源地址解析；解析不到地址时服务层退回按章节标题匹配。

use super::image::select_child_elements;
use super::kernel::{
    eval_field_html_doc_with_ctx, eval_field_html_with_ctx, eval_field_json_with_ctx,
    interpolate_json_templates, is_truthy, normalize_list_rule, resolve_url, strip_mode_prefix,
    DocView,
};
use super::review::has_rule;
use super::RuleEngine;
use crate::model::book_source::BookSource;
use crate::model::content_search::{SourceSearchHit, SourceSearchPage};
use crate::model::rule::SearchContentRule;
use crate::parser::{
    html,
    js::{begin_parse_budget, with_book_source},
    jsonpath,
};
use serde_json::Value;
use std::collections::HashMap;

/// 解析一条片段规则。
///
/// 纯 JSONPath 直接取数组/多值（每个值一条片段）；其余规则（JS、组合规则、
/// 单字段）走字段求值后按换行切分——字段求值内核会把多值用 `\n` 连接。
fn eval_snippets_json(
    rule: &str,
    node: &Value,
    base_url: &str,
    ctx: &mut HashMap<String, String>,
) -> Vec<String> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Vec::new();
    }
    let pure = strip_mode_prefix(rule).trim();
    if pure.starts_with('$') && jsonpath::jsonpath_parses(pure) {
        return jsonpath::jsonpath_query(node, pure)
            .iter()
            .filter_map(jsonpath::value_to_string)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect();
    }
    eval_field_json_with_ctx(rule, node, base_url, ctx)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// 未声明 `nextOffsetRule` 时的兼容识别：老书源（升级前导入）不会带这个
/// 字段，但常见接口把游标放在 `nextOffset` / `next_offset`。只在规则缺失时
/// 生效，显式规则永远优先。
fn auto_next_offset(v: &Value) -> Option<String> {
    const PATHS: &[&str] = &[
        "$.data.data.nextOffset",
        "$.data.data.next_offset",
        "$.data.nextOffset",
        "$.data.next_offset",
        "$.nextOffset",
        "$.next_offset",
    ];
    PATHS.iter().find_map(|path| {
        jsonpath::jsonpath_first_string(v, path)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    })
}

fn parse_search_content_json(
    rule: &SearchContentRule,
    v: &Value,
    base_url: &str,
) -> SourceSearchPage {
    let list_rule = rule.list_rule.as_deref().unwrap_or("");
    let nodes = jsonpath::jsonpath_query_combined(v, strip_mode_prefix(list_rule.trim()));
    let mut ctx = HashMap::new();
    let mut hits = Vec::with_capacity(nodes.len());
    for node in &nodes {
        let chapter_title = eval_field_json_with_ctx(
            rule.chapter_name_rule.as_deref().unwrap_or(""),
            node,
            base_url,
            &mut ctx,
        )
        .unwrap_or_default();
        let chapter_url = eval_field_json_with_ctx(
            rule.chapter_url_rule.as_deref().unwrap_or(""),
            node,
            base_url,
            &mut ctx,
        )
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .map(|url| resolve_url(base_url, &url))
        .unwrap_or_default();
        let snippets = eval_snippets_json(
            rule.snippet_rule.as_deref().unwrap_or(""),
            node,
            base_url,
            &mut ctx,
        );
        if chapter_title.trim().is_empty() && chapter_url.is_empty() && snippets.is_empty() {
            continue;
        }
        hits.push(SourceSearchHit {
            chapter_title: chapter_title.trim().to_string(),
            chapter_url,
            snippets,
        });
    }
    let total = eval_field_json_with_ctx(
        rule.total_rule.as_deref().unwrap_or(""),
        v,
        base_url,
        &mut ctx,
    )
    .and_then(|text| text.trim().parse::<i64>().ok());
    let has_more = eval_field_json_with_ctx(
        rule.has_more_rule.as_deref().unwrap_or(""),
        v,
        base_url,
        &mut ctx,
    )
    .map(is_truthy)
    .unwrap_or(false);
    let next_offset = match rule
        .next_offset_rule
        .as_deref()
        .map(str::trim)
        .filter(|rule| !rule.is_empty())
    {
        Some(next_offset_rule) => eval_field_json_with_ctx(next_offset_rule, v, base_url, &mut ctx)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty()),
        None => auto_next_offset(v),
    };
    SourceSearchPage {
        hits,
        total,
        has_more,
        next_offset,
    }
}

fn parse_search_content_html(
    rule: &SearchContentRule,
    body: &str,
    base_url: &str,
) -> SourceSearchPage {
    let doc = html::parse_document(body);
    let doc_view = DocView::new(&doc);
    let (list_rule, reverse) = normalize_list_rule(rule.list_rule.as_deref().unwrap_or(""));
    let nodes = html::select_list(&doc, strip_mode_prefix(list_rule));
    let mut ctx = HashMap::new();
    let mut hits = Vec::with_capacity(nodes.len());
    for node in nodes.iter() {
        let chapter_title = eval_field_html_with_ctx(
            rule.chapter_name_rule.as_deref().unwrap_or(""),
            node,
            base_url,
            &mut ctx,
        )
        .unwrap_or_default();
        let chapter_url = eval_field_html_with_ctx(
            rule.chapter_url_rule.as_deref().unwrap_or("a@href"),
            node,
            base_url,
            &mut ctx,
        )
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .map(|url| resolve_url(base_url, &url))
        .unwrap_or_default();
        let snippets = rule
            .snippet_rule
            .as_deref()
            .map(|snippet_rule| {
                select_child_elements(node, strip_mode_prefix(snippet_rule.trim()))
                    .iter()
                    .map(|el| el.text().collect::<String>().trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if chapter_title.trim().is_empty() && chapter_url.is_empty() && snippets.is_empty() {
            continue;
        }
        hits.push(SourceSearchHit {
            chapter_title: chapter_title.trim().to_string(),
            chapter_url,
            snippets,
        });
    }
    if reverse {
        hits.reverse();
    }
    let total = eval_field_html_doc_with_ctx(
        rule.total_rule.as_deref().unwrap_or(""),
        &doc_view,
        base_url,
        &mut ctx,
    )
    .and_then(|text| text.trim().parse::<i64>().ok());
    let has_more = eval_field_html_doc_with_ctx(
        rule.has_more_rule.as_deref().unwrap_or(""),
        &doc_view,
        base_url,
        &mut ctx,
    )
    .map(is_truthy)
    .unwrap_or(false);
    let next_offset = eval_field_html_doc_with_ctx(
        rule.next_offset_rule.as_deref().unwrap_or(""),
        &doc_view,
        base_url,
        &mut ctx,
    )
    .map(|text| text.trim().to_string())
    .filter(|text| !text.is_empty());
    SourceSearchPage {
        hits,
        total,
        has_more,
        next_offset,
    }
}

impl RuleEngine {
    /// 书源是否声明了可用的书内全文搜索规则。
    pub fn has_search_content_rule(&self, source: &BookSource) -> bool {
        let Some(rule) = source.rule_search_content.as_ref() else {
            return false;
        };
        has_rule(rule.search_url.as_deref())
            && has_rule(rule.list_rule.as_deref())
            && has_rule(rule.snippet_rule.as_deref())
    }

    /// 求值全文搜索接口地址。
    ///
    /// 与评论 URL 不同，这里没有「章节正文响应」可对：模板对**书籍上下文**
    /// （`bookUrl` 等字段的 JSON）求值，`ctx` 里的 `key` / `page` / `count` /
    /// `bookUrl` / `bookId` / `bookSourceUrl` 可直接以 `{{名字}}` 引用。
    /// 返回值保持规则原样（可能还是相对地址），由调用方交给 URL 分析器
    /// 处理相对路径、URL 选项与查询编码。
    pub fn search_content_url(
        &self,
        source: &BookSource,
        book_ctx: &Value,
        base_url: &str,
        ctx: &HashMap<String, String>,
    ) -> Option<String> {
        let _budget = begin_parse_budget();
        let rule = source.rule_search_content.as_ref()?.search_url.clone()?;
        with_book_source(source, || {
            let text = interpolate_json_templates(rule.trim(), book_ctx, base_url, ctx);
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        })
    }

    /// 解析书源全文搜索响应。
    ///
    /// `base_url` 用于解析命中的章节地址（相对地址按书源地址解析，调用方
    /// 传 `source.book_source_url`）。JSON 与 HTML 响应都支持：JSON 走
    /// JSONPath 列表，HTML 走 CSS 列表。
    pub fn search_content_results(
        &self,
        source: &BookSource,
        body: &str,
        base_url: &str,
    ) -> SourceSearchPage {
        let _budget = begin_parse_budget();
        let Some(rule) = source.rule_search_content.as_ref() else {
            return SourceSearchPage::default();
        };
        if !has_rule(rule.list_rule.as_deref()) {
            return SourceSearchPage::default();
        }
        with_book_source(source, || {
            if let Ok(v) = serde_json::from_str::<Value>(body) {
                parse_search_content_json(rule, &v, base_url)
            } else {
                parse_search_content_html(rule, body, base_url)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::rule::SearchContentRule;
    use serde_json::json;

    fn source_with_rule() -> BookSource {
        BookSource {
            book_source_name: "全文搜索站点".to_string(),
            book_source_url: "http://192.168.100.99:9999/".to_string(),
            rule_search_content: Some(SearchContentRule {
                search_url: Some(
                    "search/content?book_id={{bookId}}&query={{key}}&count={{count}}&next_offset={{nextOffset}}"
                        .to_string(),
                ),
                list_rule: Some("$.data.data.search_result[*]".to_string()),
                chapter_name_rule: Some("$.chapter_title".to_string()),
                chapter_url_rule: Some("content?item_id={{$.item_id}}".to_string()),
                snippet_rule: Some("$.search_high_light[*].text".to_string()),
                total_rule: Some("$.data.data.total".to_string()),
                has_more_rule: Some("$.data.data.has_more".to_string()),
                next_offset_rule: Some("$.data.data.nextOffset".to_string()),
            }),
            ..Default::default()
        }
    }

    fn body() -> &'static str {
        r#"{
          "isSuccess": true,
          "data": { "data": {
            "total": 7,
            "has_more": 4,
            "nextOffset": 3,
            "search_result": [
              {
                "chapter_title": "第1章 起点",
                "item_id": "111",
                "search_high_light": [
                  { "text": "池小橙抬起了头。" },
                  { "text": "小橙没有说话。" }
                ]
              },
              {
                "chapter_title": "第2章 终点",
                "item_id": "222",
                "search_high_light": [{ "text": "最后小橙笑了。" }]
              }
            ]
          }}
        }"#
    }

    #[test]
    fn parses_chapter_hits_and_snippets() {
        let source = source_with_rule();
        let engine = RuleEngine::new().unwrap();
        assert!(engine.has_search_content_rule(&source));

        let page = engine.search_content_results(&source, body(), &source.book_source_url);
        assert_eq!(page.total, Some(7));
        assert!(page.has_more);
        assert_eq!(page.next_offset.as_deref(), Some("3"));
        assert_eq!(page.hits.len(), 2);
        assert_eq!(page.hits[0].chapter_title, "第1章 起点");
        assert_eq!(
            page.hits[0].chapter_url,
            "http://192.168.100.99:9999/content?item_id=111"
        );
        assert_eq!(
            page.hits[0].snippets,
            vec!["池小橙抬起了头。", "小橙没有说话。"]
        );
        assert_eq!(page.hits[1].snippets, vec!["最后小橙笑了。"]);
    }

    #[test]
    fn keeps_all_snippets_per_chapter() {
        // 分页由书源的 nextOffset 负责，单章命中不再压成 3 条
        let source = source_with_rule();
        let engine = RuleEngine::new().unwrap();
        let body = r#"{"data":{"data":{"search_result":[{
            "chapter_title":"第1章","item_id":"1",
            "search_high_light":[{"text":"a"},{"text":"b"},{"text":"c"},{"text":"d"}]
        }]}}}"#;
        let page = engine.search_content_results(&source, body, &source.book_source_url);
        assert_eq!(page.hits[0].snippets, vec!["a", "b", "c", "d"]);
    }

    #[test]
    fn old_sources_without_next_offset_rule_still_paginate() {
        // 升级前导入的书源没有 nextOffsetRule：靠常见字段名识别游标
        let mut source = source_with_rule();
        source
            .rule_search_content
            .as_mut()
            .unwrap()
            .next_offset_rule = None;
        let engine = RuleEngine::new().unwrap();
        let page = engine.search_content_results(&source, body(), &source.book_source_url);
        assert_eq!(page.next_offset.as_deref(), Some("3"));
    }

    #[test]
    fn evaluates_url_template_with_book_context() {
        let source = source_with_rule();
        let engine = RuleEngine::new().unwrap();
        let book_ctx = json!({
            "bookUrl": "http://192.168.100.99:9999/info?book_id=7406592861791063064"
        });
        let mut ctx = HashMap::new();
        ctx.insert("key".to_string(), "小橙".to_string());
        ctx.insert("page".to_string(), "1".to_string());
        ctx.insert("count".to_string(), "30".to_string());
        ctx.insert("nextOffset".to_string(), "0".to_string());
        ctx.insert("bookId".to_string(), "7406592861791063064".to_string());
        let url = engine
            .search_content_url(&source, &book_ctx, &source.book_source_url, &ctx)
            .unwrap();
        assert_eq!(
            url,
            "search/content?book_id=7406592861791063064&query=小橙&count=30&next_offset=0"
        );
    }

    #[test]
    fn rule_requires_url_list_and_snippet() {
        let engine = RuleEngine::new().unwrap();
        let mut source = source_with_rule();
        assert!(engine.has_search_content_rule(&source));

        source.rule_search_content.as_mut().unwrap().search_url = None;
        assert!(!engine.has_search_content_rule(&source));

        let mut source = source_with_rule();
        source.rule_search_content.as_mut().unwrap().list_rule = None;
        assert!(!engine.has_search_content_rule(&source));

        let mut source = source_with_rule();
        source.rule_search_content.as_mut().unwrap().snippet_rule = None;
        assert!(!engine.has_search_content_rule(&source));
    }

    #[test]
    fn empty_page_is_a_successful_empty_result() {
        let source = source_with_rule();
        let engine = RuleEngine::new().unwrap();
        let page = engine.search_content_results(
            &source,
            r#"{"data":{"data":{"total":0,"search_result":[]}}}"#,
            &source.book_source_url,
        );
        assert!(page.hits.is_empty());
        assert_eq!(page.total, Some(0));
        assert!(!page.has_more);
    }

    #[test]
    fn parses_html_search_results() {
        let engine = RuleEngine::new().unwrap();
        let mut source = source_with_rule();
        source.rule_search_content = Some(SearchContentRule {
            search_url: Some("search?q={key}".to_string()),
            list_rule: Some(".result".to_string()),
            chapter_name_rule: Some(".title@text".to_string()),
            chapter_url_rule: Some(".title@href".to_string()),
            snippet_rule: Some(".snippet".to_string()),
            total_rule: Some(".total@text".to_string()),
            has_more_rule: Some(".more@data-more".to_string()),
            next_offset_rule: Some(".more@data-next".to_string()),
        });
        let body = r#"<html><body>
            <div class="result"><a class="title" href="/book/1/ch/1">第1章</a><p class="snippet">他看见了雪。</p><p class="snippet">风很大。</p></div>
            <div class="result"><a class="title" href="/book/1/ch/2">第2章</a><p class="snippet">雪停了。</p></div>
            <span class="total">2</span><span class="more" data-more="1" data-next="2"></span>
        </body></html>"#;
        let page = engine.search_content_results(&source, body, "http://site/");
        assert_eq!(page.hits.len(), 2);
        assert_eq!(page.hits[0].chapter_title, "第1章");
        assert_eq!(page.hits[0].chapter_url, "http://site/book/1/ch/1");
        assert_eq!(page.hits[0].snippets, vec!["他看见了雪。", "风很大。"]);
        assert_eq!(page.total, Some(2));
        assert!(page.has_more);
        assert_eq!(page.next_offset.as_deref(), Some("2"));
    }
}
