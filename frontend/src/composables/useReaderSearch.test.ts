// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useReaderSearch } from './useReaderSearch'
import { searchBookContent } from '../api/search'

vi.mock('../api/search', () => ({
  searchBookContent: vi.fn(),
}))

/** useReaderSearch 只读各 store 的这几个字段/方法，给最小桩即可 */
function makeStore() {
  return {
    currentIndex: 0,
    currentChapter: { title: '第一章' },
    book: { bookId: 'book_1' },
  } as never
}

function makeContentStore() {
  return { loadChapter: vi.fn(async () => undefined) } as never
}

function makeConfigStore() {
  return { displayContent: '第一章正文里有锚这个词。' } as never
}

describe('useReaderSearch 全书搜索', () => {
  beforeEach(() => {
    vi.mocked(searchBookContent).mockReset()
  })

  it('书源全文检索：展平 snippets 并把 nextCursor 保存为翻页游标', async () => {
    vi.mocked(searchBookContent).mockResolvedValue({
      source: 'bookSource',
      results: [
        {
          chapterIndex: 2,
          chapterTitle: '第三章',
          snippets: ['…甲锚乙…', '…丙锚丁…'],
          edited: false,
        },
        { chapterIndex: 5, chapterTitle: '第六章', snippets: ['…戊锚己…'], edited: false },
      ],
      totalMatches: 7,
      hasMore: true,
      nextCursor: '2',
      fallback: false,
      cachedChapters: 0,
      totalChapters: 3,
    })
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.setSearchScope('book')
    search.searchQuery.value = '锚'
    search.runSearch()
    await vi.waitFor(() => {
      expect(search.bookSearchLoading.value).toBe(false)
    })

    expect(searchBookContent).toHaveBeenCalledWith('book_1', '锚')
    expect(search.searchResults.value).toHaveLength(3)
    expect(search.searchResults.value[0].chapterIndex).toBe(2)
    expect(search.bookSearchCoverage.value).toBeNull()
    expect(search.bookSearchWarning.value).toBe(false)
    expect(search.bookSearchHasMore.value).toBe(true)
    expect(search.bookSearchStatus.value).toContain('已加载 3 条结果')
    expect(search.bookSearchStatus.value).toContain('书源共 7 处匹配')
    expect(search.bookSearchStatus.value).toContain('可继续加载')
  })

  it('加载更多：带上游标追加结果，到底后清掉游标', async () => {
    vi.mocked(searchBookContent)
      .mockResolvedValueOnce({
        source: 'bookSource',
        results: [
          { chapterIndex: 0, chapterTitle: '第一章', snippets: ['…锚一…'], edited: false },
        ],
        totalMatches: 2,
        hasMore: true,
        nextCursor: '1',
        fallback: false,
        cachedChapters: 0,
        totalChapters: 2,
      })
      .mockResolvedValueOnce({
        source: 'bookSource',
        results: [
          { chapterIndex: 1, chapterTitle: '第二章', snippets: ['…锚二…'], edited: false },
        ],
        totalMatches: 2,
        hasMore: false,
        fallback: false,
        cachedChapters: 0,
        totalChapters: 2,
      })
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.setSearchScope('book')
    search.searchQuery.value = '锚'
    search.runSearch()
    await vi.waitFor(() => expect(search.bookSearchLoading.value).toBe(false))

    search.loadMoreBookSearch()
    await vi.waitFor(() => expect(search.bookSearchLoadingMore.value).toBe(false))

    expect(searchBookContent).toHaveBeenLastCalledWith('book_1', '锚', '1')
    expect(search.searchResults.value).toHaveLength(2)
    expect(search.searchResults.value[1].chapterIndex).toBe(1)
    expect(search.bookSearchHasMore.value).toBe(false)
    expect(search.bookSearchStatus.value).toContain('已全部加载')
  })

  it('书源失败回退缓存：状态带提示并进入警示态', async () => {
    const notice = '书源全文搜索失败（上游站点连接超时），已回退到本地缓存检索，结果可能不完整'
    vi.mocked(searchBookContent).mockResolvedValue({
      source: 'cache',
      results: [
        { chapterIndex: 1, chapterTitle: '第二章', snippets: ['…锚…'], edited: false },
      ],
      hasMore: false,
      fallback: true,
      notice,
      cachedChapters: 2,
      totalChapters: 10,
    })
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.setSearchScope('book')
    search.searchQuery.value = '锚'
    search.runSearch()
    await vi.waitFor(() => expect(search.bookSearchLoading.value).toBe(false))

    expect(search.bookSearchWarning.value).toBe(true)
    expect(search.bookSearchStatus.value).toContain(notice)
    expect(search.bookSearchStatus.value).toContain('2/10')
    expect(search.bookSearchCoverage.value).toEqual({
      cachedChapters: 2,
      totalChapters: 10,
    })
  })

  it('缓存检索（书源未声明规则）保持原有覆盖度文案', async () => {
    vi.mocked(searchBookContent).mockResolvedValue({
      source: 'cache',
      results: [],
      hasMore: false,
      fallback: false,
      cachedChapters: 0,
      totalChapters: 0,
    })
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.setSearchScope('book')
    search.searchQuery.value = '词'
    search.runSearch()
    await vi.waitFor(() => expect(search.bookSearchLoading.value).toBe(false))
    expect(search.bookSearchWarning.value).toBe(false)
    expect(search.bookSearchStatus.value).toContain('没有已缓存的章节可供检索')
  })

  it('切范围清空结果；后端报错进状态文案', async () => {
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.searchResults.value = [{ chapterIndex: 0, chapterTitle: 't', snippet: 's' }]
    search.setSearchScope('book')
    expect(search.searchResults.value).toEqual([])

    vi.mocked(searchBookContent).mockRejectedValue(new Error('需要登录'))
    search.searchQuery.value = '锚'
    search.runSearch()
    await vi.waitFor(() => expect(search.bookSearchLoading.value).toBe(false))
    expect(search.bookSearchStatus.value).toBe('需要登录')
    expect(search.bookSearchWarning.value).toBe(true)
  })

  it('handleContentUpdated 只在当前章范围重跑', () => {
    const search = useReaderSearch(makeStore(), makeContentStore(), makeConfigStore())
    search.showSearch.value = true
    search.searchQuery.value = '锚'
    search.setSearchScope('book')
    search.handleContentUpdated()
    // 全书范围不随翻章重跑（结果来自书源/缓存，与当前章无关）
    expect(searchBookContent).not.toHaveBeenCalled()
  })
})
