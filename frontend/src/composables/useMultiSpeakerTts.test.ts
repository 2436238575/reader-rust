// @vitest-environment jsdom
import { createApp, shallowRef } from 'vue'
import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest'
import { useMultiSpeakerTts } from './useMultiSpeakerTts'
import { getTtsCast, getTtsChapter, startTtsChapter } from '../api/tts'
import { cancelTask, runTask } from '../api/tasks'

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

beforeEach(() => {
  vi.clearAllMocks()
  localStorage.clear()
  FakeAudio.instances = []
  vi.stubGlobal('Audio', FakeAudio)
  getCastMock.mockResolvedValue(null)
  getChapterMock.mockResolvedValue(null)
  runTaskMock.mockReturnValue({ close: vi.fn() })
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
      queueMicrotask(() =>
        handlers.onDone('succeeded', {
          operation: 'chapter',
          chapterIndex: 0,
          castVersion: 'v1',
          audioUrl: '/v1/books/book_1/tts/chapters/0/audio',
          audioBytes: 100,
          audioDurationSecs: 60,
          audioCacheHits: 0,
          spans: 2,
          createdAt: 1,
        })
      )
      return { close: vi.fn() }
    })
    const { result, unmount } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex: shallowRef(0),
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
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
      Promise.resolve({
        chapterIndex: index,
        audioUrl: `/v1/audio/${index}`,
        audioDurationSecs: 30,
      })
    )
    const { result } = withSetup(() =>
      useMultiSpeakerTts({
        bookId: shallowRef('book_1'),
        chapterIndex,
        enabled: shallowRef(true),
        playbackRate: shallowRef(1),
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
})
