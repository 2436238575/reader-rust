import { computed, nextTick, onScopeDispose, ref } from 'vue'
import type { useReaderStore } from '../stores/reader'
import type { useReaderContentStore } from '../stores/readerContent'
import type { useReaderConfigStore } from '../stores/readerConfig'
import { searchBookContent } from '../api/search'
import type { ContentSearchOutcome } from '../api/search'

type ReaderStore = ReturnType<typeof useReaderStore>
type ReaderContentStore = ReturnType<typeof useReaderContentStore>
type ReaderConfigStore = ReturnType<typeof useReaderConfigStore>

export interface SearchResultItem {
  chapterIndex: number
  chapterTitle: string
  snippet: string
  /** 全书搜索里命中的是编辑版章节（后端 edited 标记透传） */
  edited?: boolean
}

export type ReaderSearchScope = 'chapter' | 'book'

export interface BookSearchCoverage {
  cachedChapters: number
  totalChapters: number
}

interface ReaderSearchOptions {
  /**
   * 命中项定位钩子。横翻分页模式容器 overflow:hidden + transform 翻页，
   * scrollIntoView 不生效，由调用方按页跳转；不传则维持 scrollIntoView。
   */
  locateMatch?: (el: HTMLElement) => void
}

export function useReaderSearch(
  store: ReaderStore,
  contentStore: ReaderContentStore,
  configStore: ReaderConfigStore,
  options: ReaderSearchOptions = {}
) {
  const showSearch = ref(false)
  const searchQuery = ref('')
  const searchResults = ref<SearchResultItem[]>([])
  const searchIndex = ref(0)
  const bookSearchStatus = ref('')
  const pendingSearchResult = ref<SearchResultItem | null>(null)
  const searchCount = computed(() => searchResults.value.length)
  /** 搜索范围：当前章（纯客户端正则）/ 全书（书源检索，失败回退缓存） */
  const searchScope = ref<ReaderSearchScope>('chapter')
  const bookSearchLoading = ref(false)
  const bookSearchCoverage = ref<BookSearchCoverage | null>(null)
  /** 全书搜索回退缓存（书源检索失败）：状态文案用警示色提示结果可能不完整 */
  const bookSearchWarning = ref(false)
  /** 全书搜索结果还有下一页 */
  const bookSearchHasMore = ref(false)
  /** 下一页游标（书源 nextOffset / 缓存扫描下标） */
  const bookSearchNextCursor = ref<string | null>(null)
  /** 正在加载下一页（与首次搜索的 loading 区分：不要禁用整个面板） */
  const bookSearchLoadingMore = ref(false)
  /** 当前结果集对应的检索词：翻页时必须用它，不能用输入框里可能已改过的值 */
  const bookSearchActiveQuery = ref('')
  /** 缓存模式跨页累计的已扫描章节数 */
  const bookSearchScannedChapters = ref(0)
  const bookSearchTotalChapters = ref(0)
  /** 书源报告的命中总数（片段数），用于「已加载 N / M」 */
  const bookSearchTotalMatches = ref(0)

  // 输入框的 focus 由 ReaderSearchPanel 自己负责
  function toggleSearch() {
    showSearch.value = !showSearch.value
    if (!showSearch.value) {
      closeSearch()
    }
  }

  function openSearch() {
    showSearch.value = true
  }

  /** 清空全书搜索的分页状态（新搜索/切范围/关面板时调用） */
  function resetBookSearchPaging() {
    bookSearchHasMore.value = false
    bookSearchNextCursor.value = null
    bookSearchLoadingMore.value = false
    bookSearchActiveQuery.value = ''
    bookSearchScannedChapters.value = 0
    bookSearchTotalChapters.value = 0
    bookSearchTotalMatches.value = 0
    bookSearchCoverage.value = null
    bookSearchWarning.value = false
  }

  function closeSearch() {
    showSearch.value = false
    searchQuery.value = ''
    searchIndex.value = 0
    searchResults.value = []
    bookSearchStatus.value = ''
    pendingSearchResult.value = null
    searchScope.value = 'chapter'
    bookSearchLoading.value = false
    resetBookSearchPaging()
    clearScrollRetryTimer()
  }

  function buildSearchSnippet(text: string, keyword: string, startIndex: number) {
    const radius = 18
    const start = Math.max(0, startIndex - radius)
    const end = Math.min(text.length, startIndex + keyword.length + radius)
    return `${start > 0 ? '...' : ''}${text.slice(start, end).trim()}${end < text.length ? '...' : ''}`
  }

  function extractSearchResults(
    text: string,
    chapterIndex: number,
    chapterTitle: string,
    keyword: string,
    limit = Infinity
  ) {
    if (!keyword) return [] as SearchResultItem[]
    const normalizedText = text.replace(/\s+/g, ' ').trim()
    if (!normalizedText) return [] as SearchResultItem[]
    const escaped = keyword.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    const regex = new RegExp(escaped, 'gi')
    const list: SearchResultItem[] = []
    let match: RegExpExecArray | null
    while ((match = regex.exec(normalizedText)) && list.length < limit) {
      list.push({
        chapterIndex,
        chapterTitle,
        snippet: buildSearchSnippet(normalizedText, match[0], match.index),
      })
    }
    return list
  }

  function runChapterSearch() {
    searchIndex.value = 0
    bookSearchWarning.value = false
    if (!searchQuery.value) {
      searchResults.value = []
      bookSearchStatus.value = ''
      return
    }
    const plainText = (configStore.displayContent || '').replace(/<[^>]+>/g, '')
    searchResults.value = extractSearchResults(
      plainText,
      store.currentIndex,
      store.currentChapter?.title || '当前章节',
      searchQuery.value
    )
    nextTick(() => {
      if (searchResults.value.length) scrollToMatch()
    })
    bookSearchStatus.value = searchResults.value.length
      ? `共 ${searchResults.value.length} 条结果`
      : '当前章节没有匹配内容'
  }

  /**
   * 应用一页全书搜索结果。`append=false` 用于新搜索；回退到缓存时即使
   * `append=true` 也整体替换（缓存结果集与书源结果不是同一批数据）。
   */
  function applyBookSearchPage(outcome: ContentSearchOutcome, append: boolean) {
    // 后端按章聚合 snippets，这里展平成与章内搜索同形态的逐条结果
    // （跳转定位靠 snippet 前缀匹配，同章多条各自可点）
    const incoming = outcome.results.flatMap((hit) =>
      hit.snippets.map((snippet) => ({
        chapterIndex: hit.chapterIndex,
        chapterTitle: hit.chapterTitle,
        snippet,
        edited: hit.edited,
      }))
    )
    const replace = !append || outcome.fallback
    searchResults.value = replace
      ? incoming
      : [...searchResults.value, ...incoming]

    const fromBookSource = outcome.source === 'bookSource'
    if (fromBookSource) {
      bookSearchTotalMatches.value = outcome.totalMatches ?? 0
      bookSearchCoverage.value = null
      bookSearchScannedChapters.value = 0
      bookSearchTotalChapters.value = 0
    } else {
      if (replace) bookSearchScannedChapters.value = 0
      bookSearchScannedChapters.value += outcome.cachedChapters
      bookSearchTotalChapters.value = outcome.totalChapters
      bookSearchCoverage.value = {
        cachedChapters: bookSearchScannedChapters.value,
        totalChapters: bookSearchTotalChapters.value,
      }
    }
    bookSearchHasMore.value = outcome.hasMore && !!outcome.nextCursor
    bookSearchNextCursor.value = bookSearchHasMore.value ? (outcome.nextCursor ?? null) : null
    bookSearchWarning.value = outcome.fallback

    const base = searchResults.value.length
      ? `已加载 ${searchResults.value.length} 条结果`
      : '没有匹配内容'
    let detail: string
    if (fromBookSource) {
      const totalMatches = bookSearchTotalMatches.value
      const parts: string[] = []
      if (totalMatches > 0) parts.push(`书源共 ${totalMatches} 处匹配`)
      parts.push(bookSearchHasMore.value ? '可继续加载' : '已全部加载')
      detail = `（${parts.join('，')}）`
    } else if (bookSearchTotalChapters.value) {
      detail = `（已检索 ${bookSearchScannedChapters.value}/${bookSearchTotalChapters.value} 个已缓存章节${
        bookSearchHasMore.value ? '，可继续加载' : ''
      }）`
    } else {
      detail = '（本书还没有已缓存的章节可供检索）'
    }
    const prefix = outcome.fallback
      ? `${outcome.notice || '书源全文搜索失败，已回退到本地缓存检索，结果可能不完整'}；`
      : ''
    bookSearchStatus.value = prefix + base + detail
  }

  /**
   * 全书搜索（第一页）：书源声明了全文检索规则时优先请求书源（覆盖全书，
   * 不要求已缓存）；书源失败时后端退避重试后回退缓存检索，`fallback` /
   * `notice` 标明回退与原因。后续页走 `loadMoreBookSearch`。
   */
  async function runBookSearch() {
    searchIndex.value = 0
    const query = searchQuery.value.trim()
    const bookId = store.book?.bookId
    if (!query || !bookId) {
      searchResults.value = []
      bookSearchStatus.value = ''
      resetBookSearchPaging()
      return
    }
    bookSearchLoading.value = true
    resetBookSearchPaging()
    bookSearchActiveQuery.value = query
    try {
      const outcome = await searchBookContent(bookId, query)
      applyBookSearchPage(outcome, false)
      if (searchResults.value.length) {
        const first = searchResults.value[0]
        await jumpToSearchResult(first, 0)
      }
    } catch (error) {
      searchResults.value = []
      bookSearchWarning.value = true
      bookSearchStatus.value = (error as Error)?.message || '全书搜索失败'
    } finally {
      bookSearchLoading.value = false
    }
  }

  /** 加载下一页全书结果：追加（回退时替换）并更新游标。 */
  async function loadMoreBookSearch() {
    if (
      !bookSearchHasMore.value ||
      bookSearchLoading.value ||
      bookSearchLoadingMore.value
    ) {
      return
    }
    const cursor = bookSearchNextCursor.value
    const query = bookSearchActiveQuery.value
    const bookId = store.book?.bookId
    if (!cursor || !query || !bookId) return
    bookSearchLoadingMore.value = true
    try {
      const outcome = await searchBookContent(bookId, query, cursor)
      applyBookSearchPage(outcome, true)
      // 回退把结果集整体换了，回到第一条；正常追加不打断当前阅读位置
      if (outcome.fallback && searchResults.value.length) {
        await jumpToSearchResult(searchResults.value[0], 0)
      }
    } catch (error) {
      bookSearchWarning.value = true
      bookSearchStatus.value = `加载更多失败：${
        (error as Error)?.message || '未知错误'
      }`
    } finally {
      bookSearchLoadingMore.value = false
    }
  }

  function runSearch() {
    if (!searchQuery.value.trim()) {
      searchResults.value = []
      bookSearchStatus.value = ''
      resetBookSearchPaging()
      return
    }
    if (searchScope.value === 'book') {
      void runBookSearch()
      return
    }
    runChapterSearch()
  }

  /** 切换范围：已加载的结果集与另一套不兼容，清掉重来 */
  function setSearchScope(scope: ReaderSearchScope) {
    if (searchScope.value === scope) return
    searchScope.value = scope
    searchResults.value = []
    searchIndex.value = 0
    resetBookSearchPaging()
    bookSearchStatus.value = ''
  }

  /** 横翻分页异步重建时的 150ms 重试定时器：关面板/卸载时清掉 */
  let scrollRetryTimer: number | null = null

  function clearScrollRetryTimer() {
    if (scrollRetryTimer) {
      clearTimeout(scrollRetryTimer)
      scrollRetryTimer = null
    }
  }

  // 路由离开/组件卸载时也清：定时器在组件销毁后触发会拿着死引用操作 DOM
  onScopeDispose(clearScrollRetryTimer)

  function scrollToMatch(allowRetry = true) {
    nextTick(() => {
      const matches = document.querySelectorAll('.search-highlight')
      if (!matches.length) {
        // 横翻模式的分页是异步重建的，跨章跳转后高亮可能还没落进页里
        if (allowRetry) {
          clearScrollRetryTimer()
          scrollRetryTimer = window.setTimeout(() => {
            scrollRetryTimer = null
            scrollToMatch(false)
          }, 150)
        }
        return
      }
      let targetIndex = searchIndex.value
      if (pendingSearchResult.value) {
        // 章内搜索摘要用英文三点、后端全书摘要用中文省略号，都剥掉再取前缀匹配
        const snippet = pendingSearchResult.value.snippet.replace(/\.\.\.|…/g, '').trim()
        const foundIndex = Array.from(matches).findIndex((match) => {
          // 命中可能嵌套在划线 span / 关键词 mark 里：取所在段落整段文本做摘要前缀匹配，
          // 直接 parentElement 只会拿到 span/mark 内的截断文本，前缀匹配必失配
          const host = match.closest('p') ?? match.parentElement
          const line = (host?.innerText || '').replace(/\s+/g, ' ').trim()
          return !!snippet && line.includes(snippet.slice(0, Math.min(12, snippet.length)))
        })
        if (foundIndex >= 0) targetIndex = foundIndex
        pendingSearchResult.value = null
      }
      const target = matches[targetIndex] as HTMLElement | undefined
      if (!target) return
      if (options.locateMatch) options.locateMatch(target)
      else target.scrollIntoView({ block: 'center', behavior: 'smooth' })
      matches.forEach((item) => item.classList.remove('current-match'))
      target.classList.add('current-match')
    })
  }

  function nextSearchResult() {
    if (!searchCount.value) return
    searchIndex.value = (searchIndex.value + 1) % searchCount.value
    scrollToMatch()
  }

  function prevSearchResult() {
    if (!searchCount.value) return
    searchIndex.value = (searchIndex.value - 1 + searchCount.value) % searchCount.value
    scrollToMatch()
  }

  async function jumpToSearchResult(result: SearchResultItem, idx: number) {
    searchIndex.value = idx
    pendingSearchResult.value = result
    if (result.chapterIndex !== store.currentIndex) {
      await contentStore.loadChapter(result.chapterIndex)
    }
    nextTick(() => {
      scrollToMatch()
    })
  }

  function handleContentUpdated() {
    // 内容更新只重跑当前章的纯客户端匹配；全书结果集来自后端缓存检索，不随翻章失效
    if (showSearch.value && searchQuery.value && searchScope.value === 'chapter') {
      runChapterSearch()
    }
  }

  // 版式/字号切换与内容更新对搜索的重跑要求相同
  const handlePresentationUpdated = handleContentUpdated

  return {
    showSearch,
    searchQuery,
    searchResults,
    searchIndex,
    searchCount,
    bookSearchStatus,
    searchScope,
    bookSearchLoading,
    bookSearchCoverage,
    bookSearchWarning,
    bookSearchHasMore,
    bookSearchLoadingMore,
    toggleSearch,
    openSearch,
    closeSearch,
    runSearch,
    loadMoreBookSearch,
    setSearchScope,
    nextSearchResult,
    prevSearchResult,
    jumpToSearchResult,
    handleContentUpdated,
    handlePresentationUpdated,
  }
}
