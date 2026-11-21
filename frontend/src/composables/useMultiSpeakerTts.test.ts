// @vitest-environment jsdom
import { createApp, shallowRef } from 'vue'
import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest'
import { useMultiSpeakerTts } from './useMultiSpeakerTts'
import { getTtsCast, getTtsChapter, startTtsChapter } from '../api/tts'
import { cancelTask, runTask } from '../api/tasks'
import type { ApiTask } from '../api/tasks'

vi.mock('../api/tts', () => ({
  getTtsCast: vi.fn(),
  getTtsChapter: vi.fn(),
  startTtsCast: vi.fn(),
  startTtsChapter: vi.fn(),
  ttsAudioUrl: (path: string) => path,
}))
vi.mock('../api/tasks', () => ({
  cancelTask: vi.fn(),
  getTask: vi.fn(),
  runTask: vi.fn(),
}))

const getCastMock = getTtsCast as Mock
const getChapterMock = getTtsChapter as Mock
const startChapterMock = startTtsChapter as Mock
const runTaskMock = runTask as Mock
const cancelTaskMock = cancelTask as Mock

class FakeAudio {
  static instances: FakeAudio[] = []
  paused = true
  currentTime = 0
  duration = 60
  playbackRate = 1
  preload = ''
  src = ''
  onplay: (() => void) | null = null
  onpause: (() => void) | null = null
  onended: (() => void) | null = null
  onerror: (() => void) | null = null
  ontimeupdate: (() => void) | null = null
  onloadedmetadata: (() => void) | null = null
  onwaiting: (() => void) | null = null
  onplaying: (() => void) | null = null
  oncanplay: (() => void) | null = null
  constructor() {
    FakeAudio.instances.push(this)
  }
  async play() {
    this.paused = false
    this.onplay?.()
  }
  pause() {
    this.paused = true
    this.onpause?.()
  }
}

function withSetup<T>(composable: () => T) {
  let result!: T
  const app = createApp({
    setup() {
      result = composable()
      return () => null
    },
  })
  app.mount(document.createElement('div'))
  return { result, unmount: () => app.unmount() }
}

/** 逐轮排空 microtask/宏任务，让 loadResources 与预取循环走完 */
async function flush(times = 12) {
  for (let i = 0; i < times; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
}

function makeTask(id: string): ApiTask {
  return {
    id,
    kind: 'tts-chapter',
    state: 'queued',
    progress: {
      done: 0,
      total: 1,
      unit: 'chapter',
      message: null,
      phase: null,
      subjectId: 'book_1',
    },
    createdAt: '2026-01-01T00:00:00Z',
    startedAt: null,
    finishedAt: null,
    resultHref: null,
    error: null,
  }
}

function manifestOf(index: number) {
  return {
    chapterIndex: index,
    audioUrl: `/v1/audio/${index}`,
    audioDurationSecs: 30,
    spans: 2,
    audioCacheHits: 0,
    createdAt: 1,
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  localStorage.clear()
  FakeAudio.instances = []
  vi.stubGlobal('Audio', FakeAudio)
  getCastMock.mockResolvedValue(null)
  getChapterMock.mockResolvedValue(null)
  runTaskMock.mockReturnValue({ close: vi.fn() })
  cancelTaskMock.mockResolvedValue(undefined)
})

describe('useMultiSpeakerTts', () => {
  it('章节任务完成后安装 manifest，并接管整章播放', async () => {
    const task = {
      id: 'tsk_chapter',
      kind: 'tts-chapter',
      state: 'queued',
      progress: { done: 0, total: 1, unit: 'chapter', subjectId: 'book_1' },
      error: null,
    }
    startChapterMock.mockResolvedValue(task)
    runTaskMock.mockImplementation((_task, handlers) => {
      queueMicrotask(() => handlers.onDone('succeeded', manifestOf(0)))
      return { close: vi.fn() }
    })
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(false),
      })
    )
    await result.startChapter()
    await new Promise((resolve) => setTimeout(resolve, 0))

    expect(runTaskMock).toHaveBeenCalledWith(
      task,
      expect.objectContaining({ cancelOnClose: false })
    )
    expect(result.chapter.value?.spans).toBe(2)
    expect(localStorage.getItem('reader-tts-task:book_1:chapter:0')).toBeNull()

    await result.togglePlayback()
    expect(result.isPlaying.value).toBe(true)
    result.seek(12)
    expect(result.currentTime.value).toBe(12)
    await result.togglePlayback()
    expect(result.isPaused.value).toBe(true)
    unmount()
    expect(cancelTaskMock).not.toHaveBeenCalled()
    expect(FakeAudio.instances[0].src).toBe('')
  })

  it('切章停止旧音频并读取新章，不播放旧地址', async () => {
    const chapterIndex = shallowRef(0)
    getChapterMock.mockImplementation((_bookId, index) =>
      Promise.resolve(manifestOf(index))
    )
    const { result } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex,
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(false),
      })
    )
    await new Promise((resolve) => setTimeout(resolve, 0))
    await result.togglePlayback()
    expect(FakeAudio.instances[0].src).toBe('/v1/audio/0')
    chapterIndex.value = 1
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(FakeAudio.instances[0].src).toBe('')
    expect(result.audioUrl.value).toBe('/v1/audio/1')
  })

  it('连续播放开启时预生成后两章，已有音频的章不重复生成', async () => {
    getCastMock.mockResolvedValue({ castVersion: 'v1', characters: [] })
    // 当前章 0 与章 2 已有音频，章 1 需要预生成
    getChapterMock.mockImplementation((_bookId, index) =>
      Promise.resolve(index === 1 ? null : manifestOf(index))
    )
    startChapterMock.mockImplementation((_bookId, index) => {
      if (index === 1) return Promise.resolve(makeTask('tsk_p1'))
      throw new Error(`不应为章 ${index} 创建预取任务`)
    })
    const prefetchDone = vi.fn<(state: string, result: unknown) => void>()
    runTaskMock.mockImplementation((task, handlers) => {
      if ((task as ApiTask).id === 'tsk_p1') {
        prefetchDone.mockImplementation(handlers.onDone)
      }
      return { close: vi.fn() }
    })
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(true),
      })
    )
    await flush()

    expect(startChapterMock).toHaveBeenCalledWith('book_1', 1, false)
    expect(result.prefetchIndex.value).toBe(1)
    prefetchDone('succeeded', manifestOf(1))
    await flush()

    // 章 1 就绪提示 + 窗口滚动到章 2：GET 命中，不创建任务
    expect(result.upcomingReadyIndex.value).toBe(1)
    expect(getChapterMock).toHaveBeenCalledWith('book_1', 2)
    expect(startChapterMock).toHaveBeenCalledTimes(1)
    expect(result.prefetchIndex.value).toBeNull()
    unmount()
  })

  it('连续播放关闭或没有下一章时不预生成', async () => {
    localStorage.setItem('reader-tts-continuous', '0')
    getCastMock.mockResolvedValue({ castVersion: 'v1', characters: [] })
    getChapterMock.mockResolvedValue(manifestOf(0))
    const { unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(true),
      })
    )
    await flush()
    // 只有当前章的 manifest 读取
    expect(getChapterMock).toHaveBeenCalledTimes(1)
    expect(startChapterMock).not.toHaveBeenCalled()
    unmount()
    localStorage.clear()

    getChapterMock.mockClear()
    const { unmount: unmount2 } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(false),
      })
    )
    await flush()
    expect(startChapterMock).not.toHaveBeenCalled()
    unmount2()
  })

  it('手动生成当前章前先取消在途预取任务并等其收敛', async () => {
    getCastMock.mockResolvedValue({ castVersion: 'v1', characters: [] })
    getChapterMock.mockResolvedValue(null)
    startChapterMock.mockImplementation((_bookId, index) =>
      Promise.resolve(index === 1 ? makeTask('tsk_p1') : makeTask('tsk_manual'))
    )
    const prefetchDone = vi.fn<(state: string, result: unknown) => void>()
    runTaskMock.mockImplementation((task, handlers) => {
      if ((task as ApiTask).id === 'tsk_p1') {
        prefetchDone.mockImplementation(handlers.onDone)
      }
      return { close: vi.fn() }
    })
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(true),
      })
    )
    await flush()
    expect(startChapterMock).toHaveBeenCalledWith('book_1', 1, false)
    // 预取在途时取消：cancelTask 触发预取流收敛，手动任务随后创建
    cancelTaskMock.mockImplementation(async (id: string) => {
      if (id === 'tsk_p1') prefetchDone('cancelled', undefined)
    })
    await result.startChapter(true)
    expect(cancelTaskMock).toHaveBeenCalledWith('tsk_p1')
    expect(startChapterMock).toHaveBeenCalledWith('book_1', 0, true)
    unmount()
  })

  it('整章播完自动请求切章，新章就绪后自动续播', async () => {
    const chapterIndex = shallowRef(0)
    getCastMock.mockResolvedValue({ castVersion: 'v1', characters: [] })
    getChapterMock.mockImplementation((_bookId, index) =>
      Promise.resolve(manifestOf(index))
    )
    const onAdvanceChapter = vi.fn()
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex,
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(true),
        onAdvanceChapter,
      })
    )
    await flush()
    await result.togglePlayback()
    // 模拟整章播完：请求切章而不是停在「本章播放完成」
    FakeAudio.instances[0].onended?.()
    expect(onAdvanceChapter).toHaveBeenCalledTimes(1)
    expect(result.isPlaying.value).toBe(false)

    chapterIndex.value = 1
    await flush()
    const nextAudio = FakeAudio.instances[FakeAudio.instances.length - 1]
    expect(nextAudio.src).toBe('/v1/audio/1')
    expect(result.isPlaying.value).toBe(true)
    unmount()
  })

  it('连续播放切到预取中的章节：任务完成后装上 manifest 并自动续播', async () => {
    const chapterIndex = shallowRef(0)
    getCastMock.mockResolvedValue({ castVersion: 'v1', characters: [] })
    // 章 0 有音频；章 1 预取完成前 GET 一直为空
    let chapterOneReady = false
    getChapterMock.mockImplementation((_bookId, index) =>
      Promise.resolve(
        index === 1 && !chapterOneReady ? null : manifestOf(index)
      )
    )
    startChapterMock.mockImplementation((_bookId, index) => {
      if (index === 1) return Promise.resolve(makeTask('tsk_p1'))
      throw new Error(`不应为章 ${index} 创建任务`)
    })
    const prefetchDone = vi.fn<(state: string, result: unknown) => void>()
    runTaskMock.mockImplementation((task, handlers) => {
      if ((task as ApiTask).id === 'tsk_p1') {
        prefetchDone.mockImplementation(handlers.onDone)
      }
      return { close: vi.fn() }
    })
    const onAdvanceChapter = vi.fn()
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex,
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
        hasNext: shallowRef(true),
        onAdvanceChapter,
      })
    )
    await flush()
    await result.togglePlayback()
    expect(startChapterMock).toHaveBeenCalledWith('book_1', 1, false)

    // 整章播完自动切章：新章音频尚未落地，续播保持挂起
    FakeAudio.instances[0].onended?.()
    chapterIndex.value = 1
    await flush()
    expect(result.isPlaying.value).toBe(false)
    expect(result.chapter.value).toBeNull()

    // 预取任务完成：manifest 装到当前章并续播
    chapterOneReady = true
    prefetchDone('succeeded', manifestOf(1))
    await flush()
    expect(result.chapter.value?.audioUrl).toBe('/v1/audio/1')
    expect(result.isPlaying.value).toBe(true)
    unmount()
  })
})
