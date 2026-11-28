import { createAuthedEventSource } from '../utils/authedEventSource'
import { API_V1_BASE } from '../utils/appBase'
import http from './http'
import type { components } from './generated'

/** 缓存内全文检索的单章命中（生成类型，对应 GET /v1/books/{id}/cache-search） */
export type CachedSearchHit = components['schemas']['CachedSearchHitItem']
export type CachedSearchOutcome = components['schemas']['CachedSearchResponse']

/** 全书内容搜索的单章命中（书源检索或缓存回退共用） */
export type ContentSearchHit = components['schemas']['ContentSearchHitItem']
export type ContentSearchOutcome = components['schemas']['ContentSearchResponse']

/**
 * 缓存内全文检索：只扫已缓存章节（可再生数据），不触发任何上游请求；
 * 本地书不在检索范围。
 */
export function searchCachedContent(bookId: string, query: string, maxResults?: number) {
  return http
    .get<CachedSearchOutcome>(
      `/books/${encodeURIComponent(bookId)}/cache-search`,
      {
        baseURL: API_V1_BASE,
        params: { q: query, limit: maxResults },
      }
    )
    .then((r) => r.data)
}

/**
 * 全书内容搜索：书源声明了全文检索规则时优先请求书源（覆盖全书，不要求
 * 已缓存），失败退避重试后由后端回退到缓存检索，响应里 `fallback` /
 * `notice` 标明回退与原因。
 *
 * 分页：把上一页的 `nextCursor` 传给 `cursor` 继续加载，`hasMore=false`
 * 表示到底。
 */
export function searchBookContent(
  bookId: string,
  query: string,
  cursor?: string | null,
  maxResults?: number
) {
  return http
    .get<ContentSearchOutcome>(
      `/books/${encodeURIComponent(bookId)}/content-search`,
      {
        baseURL: API_V1_BASE,
        params: { q: query, limit: maxResults, cursor: cursor || undefined },
      }
    )
    .then((r) => r.data)
}

/**
 * SSE 换源候选搜索（v1）。Caller is responsible for closing the connection.
 */
export function getAvailableBookSourceSSE(params: {
  bookId: string
  refresh?: boolean
  lastIndex?: number
  concurrentCount?: number
}) {
  return createAuthedEventSource(
    `/books/${encodeURIComponent(params.bookId)}/source-candidates/events`,
    {
      refresh: params.refresh,
      lastIndex: params.lastIndex ?? -1,
      concurrentCount: params.concurrentCount ?? 8,
    },
    API_V1_BASE
  )
}
