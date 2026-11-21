import { computed, onUnmounted, ref, shallowRef, watch, type Ref } from 'vue'
import {
  getTtsCast,
  getTtsChapter,
  startTtsCast,
  startTtsChapter,
  ttsAudioUrl,
  type TtsCast,
  type TtsCastOptions,
  type TtsChapter,
} from '../api/tts'
import { cancelTask, getTask, runTask, type ApiTask, type TaskRunHandle } from '../api/tasks'
import { safeLocalSet } from '../utils/storage'

interface MultiSpeakerTtsOptions {
  bookId: Readonly<Ref<string>>
  chapterIndex: Readonly<Ref<number>>
  enabled: Readonly<Ref<boolean>>
  playbackRate: Readonly<Ref<number>>
}

type TtsTaskKind = 'cast' | 'chapter'
type TaskStorage = { kind: TtsTaskKind; bookId: string; chapterIndex: number }

const ACTIVE_STATES = new Set(['queued', 'running', 'cancelling'])

function errorMessage(error: unknown, fallback: string) {
  return error instanceof Error && error.message.trim() ? error.message : fallback
}

function readStoredTask(key: string) {
  try {
    return localStorage.getItem(key) || ''
  } catch {
    return ''
  }
}

function removeStoredTask(key: string) {
  try {
    localStorage.removeItem(key)
  } catch {
    // 存储不可用时仅失去刷新后的进度恢复，不影响后台任务。
  }
}

/** 多发音人任务与整章播放器；所有权跟随阅读器的多发音人面板。 */
export function useMultiSpeakerTts(options: MultiSpeakerTtsOptions) {
  const cast = ref<TtsCast | null>(null)
  const chapter = ref<TtsChapter | null>(null)
  const activeTask = ref<ApiTask | null>(null)
  const creatingTask = shallowRef(false)
  const castLoading = shallowRef(false)
  const chapterLoading = shallowRef(false)
  const error = shallowRef<string | null>(null)
  const notice = shallowRef<string | null>(null)
  const isPlaying = shallowRef(false)
  const isPaused = shallowRef(false)
  const isBuffering = shallowRef(false)
  const currentTime = shallowRef(0)
  const duration = shallowRef(0)

  let generation = 0
  let runHandle: TaskRunHandle | null = null
  let taskStorage: TaskStorage | null = null
  let taskError = ''
  let audio: HTMLAudioElement | null = null
  let audioKey = ''

  const audioUrl = computed(() =>
    chapter.value?.audioUrl ? ttsAudioUrl(chapter.value.audioUrl) : ''
  )
  const taskRunning = computed(
    () => creatingTask.value || (!!activeTask.value && ACTIVE_STATES.has(activeTask.value.state))
  )
  const taskKind = computed(() =>
    activeTask.value?.kind === 'tts-cast'
      ? ('cast' as const)
      : activeTask.value?.kind === 'tts-chapter'
        ? ('chapter' as const)
        : null
  )
  const progressPercent = computed(() => {
    const progress = activeTask.value?.progress
    return progress && progress.total > 0
      ? Math.min(100, Math.round((progress.done / progress.total) * 100))
      : 0
  })

  function storageKey(storage: TaskStorage) {
    return `reader-tts-task:${storage.bookId}:${storage.kind}:${storage.kind === 'chapter' ? storage.chapterIndex : 'book'}`
  }

  function closeTaskStream() {
    runHandle?.close()
    runHandle = null
  }

  function resetPlaybackState() {
    isPlaying.value = false
    isPaused.value = false
    isBuffering.value = false
    currentTime.value = 0
    duration.value = chapter.value?.audioDurationSecs || 0
  }

  function disposeAudio() {
    if (audio) {
      audio.pause()
      audio.onplay = null
      audio.onpause = null
      audio.onended = null
      audio.onerror = null
      audio.ontimeupdate = null
      audio.onloadedmetadata = null
      audio.onwaiting = null
      audio.onplaying = null
      audio.oncanplay = null
      audio.src = ''
      audio = null
    }
    audioKey = ''
    resetPlaybackState()
  }

  function ensureAudio() {
    const url = audioUrl.value
    if (!url) return null
    if (audio && audioKey === url) return audio
    disposeAudio()
    const element = new Audio()
    audio = element
    audioKey = url
    element.preload = 'auto'
    element.playbackRate = options.playbackRate.value
    element.src = url
    element.onplay = () => {
      isPlaying.value = true
      isPaused.value = false
      isBuffering.value = false
    }
    element.onpause = () => {
      isPlaying.value = false
      isPaused.value = !element.ended
      isBuffering.value = false
    }
    element.onended = () => {
      isPlaying.value = false
      isPaused.value = false
      isBuffering.value = false
      currentTime.value = duration.value
      notice.value = '本章播放完成'
    }
    element.onerror = () => {
      resetPlaybackState()
      error.value = '音频加载或播放失败，请检查网络后重试'
    }
    element.ontimeupdate = () => {
      currentTime.value = element.currentTime
    }
    element.onloadedmetadata = () => {
      if (Number.isFinite(element.duration)) duration.value = element.duration
    }
    element.onwaiting = () => {
      isBuffering.value = true
    }
    element.onplaying = () => {
      isBuffering.value = false
    }
    element.oncanplay = () => {
      isBuffering.value = false
    }
    resetPlaybackState()
    return element
  }

  async function togglePlayback() {
    const element = ensureAudio()
    if (!element) return
    error.value = null
    notice.value = null
    if (!element.paused) {
      element.pause()
      return
    }
    isBuffering.value = true
    try {
      await element.play()
    } catch (cause) {
      isBuffering.value = false
      isPlaying.value = false
      isPaused.value = true
      error.value = errorMessage(cause, '浏览器暂时无法播放，请再次点击播放')
    }
  }

  function stopPlayback() {
    if (!audio) return
    audio.pause()
    audio.currentTime = 0
    resetPlaybackState()
  }

  function seek(seconds: number) {
    const element = ensureAudio()
    if (!element) return
    const upper = Number.isFinite(element.duration) ? element.duration : duration.value
    const next = Math.max(0, Math.min(seconds, upper || seconds))
    element.currentTime = next
    currentTime.value = next
  }

  async function loadResources(bookId: string, chapterIndex: number, currentGeneration: number) {
    castLoading.value = true
    chapterLoading.value = true
    try {
      const [castResult, chapterResult] = await Promise.allSettled([
        getTtsCast(bookId),
        getTtsChapter(bookId, chapterIndex),
      ])
      if (currentGeneration !== generation) return
      if (castResult.status === 'fulfilled') cast.value = castResult.value
      else error.value = errorMessage(castResult.reason, '角色表加载失败')
      if (chapterResult.status === 'fulfilled') {
        const next = chapterResult.value
        if (next?.audioUrl !== chapter.value?.audioUrl) disposeAudio()
        chapter.value = next
        duration.value = next?.audioDurationSecs || 0
      } else {
        error.value = errorMessage(chapterResult.reason, '章节音频加载失败')
      }
    } finally {
      if (currentGeneration === generation) {
        castLoading.value = false
        chapterLoading.value = false
      }
    }
  }

  function finishTask(task: ApiTask, state: ApiTask['state'], result: unknown) {
    closeTaskStream()
    activeTask.value = {
      ...task,
      state,
      error: taskError
        ? { type: 'about:blank', title: 'TTS', status: 500, code: 'INTERNAL', detail: taskError }
        : task.error,
    }
    if (taskStorage) removeStoredTask(storageKey(taskStorage))
    if (state === 'succeeded') {
      if (task.kind === 'tts-cast') {
        if (result && typeof result === 'object') cast.value = result as TtsCast
        notice.value = '角色表已更新'
      } else if (task.kind === 'tts-chapter') {
        if (result && typeof result === 'object') {
          const next = result as TtsChapter
          if (next.audioUrl !== chapter.value?.audioUrl) disposeAudio()
          chapter.value = next
          duration.value = next.audioDurationSecs || 0
        }
        notice.value = '章节音频已生成，可以播放'
      }
      if (!result || typeof result !== 'object') {
        const bookId = options.bookId.value
        const index = options.chapterIndex.value
        if (bookId) void loadResources(bookId, index, generation)
      }
    } else if (state === 'failed') {
      error.value = taskError || task.error?.detail || '生成失败，请检查服务端模型配置与任务日志'
    } else {
      notice.value = '任务已取消，已有音频不受影响'
    }
  }

  function attachTask(task: ApiTask, storage: TaskStorage) {
    closeTaskStream()
    activeTask.value = task
    taskStorage = storage
    taskError = ''
    if (!ACTIVE_STATES.has(task.state)) {
      finishTask(task, task.state, undefined)
      return
    }
    runHandle = runTask(task, {
      cancelOnClose: false,
      onProgress: (progress) => {
        activeTask.value = {
          ...task,
          state: 'running',
          progress: { ...task.progress, ...progress },
        }
      },
      onError: (problem) => {
        taskError = problem.detail || '任务事件流中断'
      },
      onTransportError: (reconnecting) => {
        if (reconnecting) notice.value = '任务连接中断，正在重连'
      },
      onDone: (state, result) => finishTask(task, state, result),
    })
  }

  async function restoreTasks(bookId: string, chapterIndex: number, currentGeneration: number) {
    const storages: TaskStorage[] = [
      { kind: 'cast', bookId, chapterIndex },
      { kind: 'chapter', bookId, chapterIndex },
    ]
    const stored = storages
      .map((storage) => ({ storage, id: readStoredTask(storageKey(storage)) }))
      .filter((entry) => entry.id)
    const restored = await Promise.all(
      stored.map(async (entry) => {
        try {
          const task = await getTask(entry.id)
          const expectedKind = entry.storage.kind === 'cast' ? 'tts-cast' : 'tts-chapter'
          const subjectMatches = !task.progress.subjectId || task.progress.subjectId === bookId
          return task.kind === expectedKind && subjectMatches ? { ...entry, task } : null
        } catch {
          removeStoredTask(storageKey(entry.storage))
          return null
        }
      })
    )
    if (currentGeneration !== generation) return
    for (const entry of restored) {
      if (entry && !ACTIVE_STATES.has(entry.task.state)) removeStoredTask(storageKey(entry.storage))
    }
    const running = restored.find((entry) => entry && ACTIVE_STATES.has(entry.task.state))
    if (running) attachTask(running.task, running.storage)
  }

  async function startCast(castOptions: TtsCastOptions) {
    const bookId = options.bookId.value
    if (!bookId || taskRunning.value) return
    creatingTask.value = true
    error.value = null
    notice.value = null
    try {
      const task = await startTtsCast(bookId, castOptions)
      const storage = { kind: 'cast' as const, bookId, chapterIndex: options.chapterIndex.value }
      safeLocalSet(storageKey(storage), task.id)
      attachTask(task, storage)
    } catch (cause) {
      error.value = errorMessage(cause, '角色表任务创建失败')
    } finally {
      creatingTask.value = false
    }
  }

  async function startChapter(refresh = false) {
    const bookId = options.bookId.value
    const chapterIndex = options.chapterIndex.value
    if (!bookId || chapterIndex < 0 || taskRunning.value) return
    creatingTask.value = true
    error.value = null
    notice.value = null
    disposeAudio()
    try {
      const task = await startTtsChapter(bookId, chapterIndex, refresh)
      const storage = { kind: 'chapter' as const, bookId, chapterIndex }
      safeLocalSet(storageKey(storage), task.id)
      attachTask(task, storage)
    } catch (cause) {
      error.value = errorMessage(cause, '章节任务创建失败')
    } finally {
      creatingTask.value = false
    }
  }

  async function cancelActiveTask() {
    const task = activeTask.value
    if (!task || !ACTIVE_STATES.has(task.state)) return
    try {
      await cancelTask(task.id)
      activeTask.value = { ...task, state: 'cancelling' }
    } catch (cause) {
      error.value = errorMessage(cause, '取消任务失败')
    }
  }

  watch(
    [options.enabled, options.bookId, options.chapterIndex],
    ([enabled, bookId, chapterIndex]) => {
      generation += 1
      closeTaskStream()
      activeTask.value = null
      taskStorage = null
      error.value = null
      notice.value = null
      disposeAudio()
      cast.value = null
      chapter.value = null
      if (!enabled || !bookId || chapterIndex < 0) return
      const currentGeneration = generation
      void loadResources(bookId, chapterIndex, currentGeneration)
      void restoreTasks(bookId, chapterIndex, currentGeneration)
    },
    { immediate: true }
  )

  watch(options.playbackRate, (rate) => {
    if (audio) audio.playbackRate = rate
  })

  onUnmounted(() => {
    generation += 1
    closeTaskStream()
    disposeAudio()
  })

  return {
    cast,
    chapter,
    activeTask,
    castLoading,
    chapterLoading,
    taskRunning,
    taskKind,
    progressPercent,
    error,
    notice,
    audioUrl,
    isPlaying,
    isPaused,
    isBuffering,
    currentTime,
    duration,
    startCast,
    startChapter,
    cancelActiveTask,
    togglePlayback,
    stopPlayback,
    seek,
    clearMessages: () => {
      error.value = null
      notice.value = null
    },
  }
}
