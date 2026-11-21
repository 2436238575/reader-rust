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
  /** 是否还有下一章（读侧与预取调度的越界判断） */
  hasNext: Readonly<Ref<boolean>>
  /** 整章播完且开了连续播放时请求切到下一章（阅读器负责推进正文） */
  onAdvanceChapter?: () => void
}

type TtsTaskKind = 'cast' | 'chapter'
type TaskStorage = { kind: TtsTaskKind; bookId: string; chapterIndex: number }

const ACTIVE_STATES = new Set(['queued', 'running', 'cancelling'])
const CONTINUOUS_KEY = 'reader-tts-continuous'
/** 连续播放时向前预生成的章数（当前章之后最多保持这么多章就绪） */
const PREFETCH_WINDOW = 2
/** 创建预取任务撞上互斥时最多重试几次（可能是在途预取或另一端的手动任务） */
const PREFETCH_CONFLICT_ATTEMPTS = 6
const PREFETCH_CONFLICT_DELAY_MS = 5000
/** 手动任务让位预取：取消后等待后端释放互斥的兜底上限 */
const RETIRE_TIMEOUT_MS = 10_000

function errorMessage(error: unknown, fallback: string) {
  return error instanceof Error && error.message.trim() ? error.message : fallback
}

function statusOf(error: unknown): number | undefined {
  const value = error as { status?: unknown } | null
  return typeof value?.status === 'number' ? value.status : undefined
}

function codeOf(error: unknown): string | undefined {
  const value = error as { code?: unknown } | null
  return typeof value?.code === 'string' ? value.code : undefined
}

function delay(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms))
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

function readContinuousPref(): boolean {
  try {
    return (localStorage.getItem(CONTINUOUS_KEY) ?? '1') !== '0'
  } catch {
    return true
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
  /** 连续播放：整章播完自动切下一章续播，同时后台预生成后两章音频 */
  const continuous = ref(readContinuousPref())
  /** 正在预生成的章（面板提示用），无在途任务时为 null */
  const prefetchIndex = shallowRef<number | null>(null)
  /** 已确认就绪的下一章（面板提示用）；切章后由预取循环重新确认 */
  const upcomingReadyIndex = shallowRef<number | null>(null)

  let generation = 0
  let disposed = false
  let runHandle: TaskRunHandle | null = null
  let taskStorage: TaskStorage | null = null
  let taskError = ''
  let audio: HTMLAudioElement | null = null
  let audioKey = ''
  /** 播完自动切章后挂起，等新章 manifest 装载就绪再续播 */
  let advancing = false
  /** 续播目标章：切章 watch 只在「切到目标章」时保留挂起，手动跳离则清除 */
  let advanceTarget: number | null = null
  /** 在途预取任务（每本书后端互斥，预取串行，最多一个在途） */
  let prefetch: {
    task: ApiTask
    index: number
    handle: TaskRunHandle
    done: Promise<void>
  } | null = null
  let upcomingActive = false
  /** 已确认「有音频」或「不可预生成」的章（bookId:index），避免重复探测 */
  const upcomingConfirmed = new Set<string>()
  /** 创建预取任务撞互斥的重试计数 */
  const upcomingAttempts = new Map<string, number>()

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

  function knownKey(bookId: string, index: number) {
    return `${bookId}:${index}`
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

  function installChapter(next: TtsChapter | null) {
    if (next?.audioUrl !== chapter.value?.audioUrl) disposeAudio()
    chapter.value = next
    duration.value = next?.audioDurationSecs || 0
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
    element.src = url
    // src 之后设置：Chromium 在新媒体加载时会把早于 src 的速率赋值重置回 1
    element.playbackRate = options.playbackRate.value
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
      if (continuous.value && options.hasNext.value) {
        // 连续播放：挂起续播并请求阅读器切章；新章 manifest 就绪后 resumeAdvance
        advancing = true
        advanceTarget = options.chapterIndex.value + 1
        options.onAdvanceChapter?.()
      } else {
        notice.value = '本章播放完成'
      }
    }
    element.onerror = () => {
      resetPlaybackState()
      error.value = '音频加载或播放失败，请检查网络后重试'
    }
    element.ontimeupdate = () => {
      currentTime.value = element.currentTime
    }
    // 媒体就绪/恢复播放时重应用倍速：切章换 src 后部分浏览器会把速率归 1
    element.onloadedmetadata = () => {
      element.playbackRate = options.playbackRate.value
      if (Number.isFinite(element.duration)) duration.value = element.duration
    }
    element.onwaiting = () => {
      isBuffering.value = true
    }
    element.onplaying = () => {
      element.playbackRate = options.playbackRate.value
      isBuffering.value = false
    }
    element.oncanplay = () => {
      isBuffering.value = false
    }
    resetPlaybackState()
    return element
  }

  /** 自动续播（advance 切章后新章音频就绪时调用） */
  async function resumeAdvance() {
    if (!advancing) return
    advancing = false
    advanceTarget = null
    const element = ensureAudio()
    if (!element) return
    isBuffering.value = true
    try {
      await element.play()
    } catch (cause) {
      isBuffering.value = false
      isPlaying.value = false
      isPaused.value = true
      error.value = errorMessage(cause, '自动续播被浏览器拦截，请点击继续播放')
    }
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
    advancing = false
    advanceTarget = null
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
        installChapter(chapterResult.value)
        if (advancing) {
          if (chapterResult.value) void resumeAdvance()
          // 新章音频尚不存在且没有在途预取：续播终止并提示；
          // 预取在途时保持挂起，等任务完成装上后续播
          else if (!prefetch) {
            advancing = false
            advanceTarget = null
            notice.value = '下一章音频尚未生成'
          }
        }
      } else {
        error.value = errorMessage(chapterResult.reason, '章节音频加载失败')
      }
    } finally {
      if (currentGeneration === generation) {
        castLoading.value = false
        chapterLoading.value = false
        if (continuous.value && cast.value) scheduleUpcoming()
      }
    }
  }

  /** 预取调度入口：无活循环时启动一轮；循环自身串行且可重入 */
  function scheduleUpcoming() {
    if (upcomingActive || disposed) return
    upcomingActive = true
    void runUpcomingLoop().finally(() => {
      upcomingActive = false
    })
  }

  /**
   * 连续播放的预生成循环：确保当前章之后 PREFETCH_WINDOW 章内有音频可播。
   * 循环直接读响应式状态（不快照代际），每个 await 之后重新校验；
   * 后端每书互斥，预取任务一次一章串行进行。
   */
  async function runUpcomingLoop() {
    while (!disposed) {
      const bookId = options.bookId.value
      const base = options.chapterIndex.value
      if (!bookId || base < 0 || !continuous.value || !cast.value || !options.hasNext.value) {
        return
      }
      if (prefetch) {
        // 在途预取仍在窗口内：等它落地（成功与否都由 onDone 记账）；
        // 窗口外（用户大幅跳章）：取消让位新窗口
        if (prefetch.index > base && prefetch.index <= base + PREFETCH_WINDOW) {
          await prefetch.done
          continue
        }
        await retirePrefetch()
        continue
      }
      const targets = Array.from({ length: PREFETCH_WINDOW }, (_, offset) => base + 1 + offset)
      const target = targets.find((index) => !upcomingConfirmed.has(knownKey(bookId, index)))
      if (target == null) return
      const existing = await getTtsChapter(bookId, target).catch(() => null)
      if (disposed || bookId !== options.bookId.value) return
      if (existing) {
        markUpcoming(bookId, target)
        continue
      }
      try {
        const task = await startTtsChapter(bookId, target, false)
        await trackPrefetch(bookId, task, target)
      } catch (cause) {
        // 越界（最后一章附近）与配置类错误都静默：听书主流程不该被打扰
        if (statusOf(cause) === 404 || codeOf(cause) === 'CHAPTER_NOT_FOUND') {
          upcomingConfirmed.add(knownKey(bookId, target))
          continue
        }
        const conflicts =
          (statusOf(cause) === 409 && codeOf(cause) === 'TASK_ALREADY_RUNNING') ||
          statusOf(cause) === 429
        if (conflicts) {
          const attempts = (upcomingAttempts.get(knownKey(bookId, target)) ?? 0) + 1
          upcomingAttempts.set(knownKey(bookId, target), attempts)
          if (attempts >= PREFETCH_CONFLICT_ATTEMPTS) {
            upcomingConfirmed.add(knownKey(bookId, target))
            continue
          }
          await delay(PREFETCH_CONFLICT_DELAY_MS)
          continue
        }
        return
      }
    }
  }

  function markUpcoming(bookId: string, index: number) {
    upcomingConfirmed.add(knownKey(bookId, index))
    if (bookId === options.bookId.value && index === options.chapterIndex.value + 1) {
      upcomingReadyIndex.value = index
    }
  }

  /** 跟踪一个预取任务到终态；成功时按需把 manifest 装到当前章并续播 */
  function trackPrefetch(bookId: string, task: ApiTask, index: number) {
    prefetchIndex.value = index
    let settle!: (state: ApiTask['state'], result: unknown) => void
    const done = new Promise<void>((resolve) => {
      settle = (state, result) => {
        if (prefetch && prefetch.task.id === task.id) {
          prefetch.handle.close()
          prefetch = null
          prefetchIndex.value = null
        }
        handlePrefetchDone(bookId, index, state, result)
        resolve()
      }
    })
    prefetch = {
      task,
      index,
      handle: runTask(task, { cancelOnClose: false, onDone: settle }),
      done,
    }
    // 创建响应可能已是终态（幂等重放）：runTask 靠轮询发现终态，最多 2 秒收敛
    return done
  }

  function handlePrefetchDone(
    bookId: string,
    index: number,
    state: ApiTask['state'],
    result: unknown
  ) {
    if (state === 'succeeded') {
      markUpcoming(bookId, index)
      if (bookId === options.bookId.value && index === options.chapterIndex.value) {
        // 预取期间用户已切到目标章（连续播放自动切章的常见情形）：
        // 把结果直接装上并续播；result 缺失时走 GET 兜底
        if (result && typeof result === 'object') {
          installChapter(result as TtsChapter)
          void resumeAdvance()
        } else {
          void loadResources(bookId, index, generation).then(() => resumeAdvance())
        }
      }
      return
    }
    if (
      bookId === options.bookId.value &&
      index === options.chapterIndex.value &&
      advancing
    ) {
      advancing = false
      advanceTarget = null
      notice.value = state === 'failed' ? '下一章音频生成失败' : '已停止生成下一章音频'
    }
  }

  /** 取消在途预取并等后端释放书籍互斥（手动任务让位前调用） */
  async function retirePrefetch() {
    const entry = prefetch
    if (!entry) return
    prefetch = null
    prefetchIndex.value = null
    try {
      await cancelTask(entry.task.id)
    } catch {
      // 任务可能已到终态；等待流收敛即可
    }
    await Promise.race([entry.done, delay(RETIRE_TIMEOUT_MS)])
    entry.handle.close()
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
        if (result && typeof result === 'object') installChapter(result as TtsChapter)
        notice.value = '章节音频已生成，可以播放'
        scheduleUpcoming()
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
    await retirePrefetch()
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
    advancing = false
    advanceTarget = null
    disposeAudio()
    // 预取任务占用着每书互斥：先取消并等后端释放，避免手动任务撞 409
    await retirePrefetch()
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

  function setContinuous(value: boolean) {
    continuous.value = value
    safeLocalSet(CONTINUOUS_KEY, value ? '1' : '0')
    if (value) scheduleUpcoming()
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
      // 挂起的续播只在「切到 advance 目标章」时保留；用户手动跳离则取消
      if (!(advancing && advanceTarget === chapterIndex)) {
        advancing = false
        advanceTarget = null
      }
      upcomingReadyIndex.value = null
      disposeAudio()
      cast.value = null
      chapter.value = null
      // 在途预取任务的去留交给下一轮循环按新窗口裁决（窗口内等待、窗口外取消）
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
    disposed = true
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
    continuous,
    prefetchIndex,
    upcomingReadyIndex,
    setContinuous,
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
